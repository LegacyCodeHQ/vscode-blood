use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{self, BufReader};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use lsp_server::{Message, Notification, Request, RequestId, Response};
use lsp_types::notification::{Notification as _, PublishDiagnostics};
use lsp_types::{GotoDefinitionResponse, InitializeParams, Location, PublishDiagnosticsParams, Range, Uri};
use serde_json::{Value, json};

/// A separate, optional Blood compiler process serving the same workspace.
pub struct Compiler {
    child: Child,
    outgoing: Sender<Message>,
    incoming: Receiver<Message>,
    diagnostic_uris: HashSet<Uri>,
    effect_diagnostics: HashMap<Uri, PublishDiagnosticsParams>,
    navigation: HashMap<RequestId, PendingNavigation>,
    next_request: u64,
}

struct PendingNavigation {
    fallback: Response,
    deadline: Instant,
    trait_origins: Vec<Location>,
}

impl Compiler {
    pub fn start(executable: &OsStr, params: &InitializeParams) -> io::Result<Self> {
        let mut child = Command::new(executable).arg("lsp")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let mut stdin = child.stdin.take().expect("compiler stdin is piped");
        let mut stdout = BufReader::new(child.stdout.take().expect("compiler stdout is piped"));
        let (outgoing, commands) = unbounded::<Message>();
        let (responses, incoming) = unbounded();
        thread::spawn(move || {
            for message in commands {
                if message.write(&mut stdin).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            while let Ok(Some(message)) = Message::read(&mut stdout) {
                if responses.send(message).is_err() {
                    break;
                }
            }
        });

        let compiler = Self {
            child, outgoing, incoming, diagnostic_uris: HashSet::new(), effect_diagnostics: HashMap::new(),
            navigation: HashMap::new(), next_request: 0,
        };
        // Ask for UTF-16 to match the positions our standalone server sends to the editor.
        let mut initialize = serde_json::to_value(params)?;
        initialize["capabilities"] = json!({ "general": { "positionEncodings": ["utf-16"] } });
        initialize["processId"] = json!(std::process::id());
        let id = RequestId::from(String::from("compiler-initialize"));
        compiler.send(Request::new(id.clone(), "initialize".into(), initialize))?;
        match compiler.incoming.recv_timeout(Duration::from_secs(3)) {
            Ok(Message::Response(reply)) if reply.id == id && reply.response_result.is_ok() => {}
            _ => return Err(io::Error::other("Blood did not initialize its language server")),
        }
        compiler.send(Notification::new("initialized".into(), json!({})))?;
        Ok(compiler)
    }

    pub fn receiver(&self) -> Receiver<Message> {
        self.incoming.clone()
    }

    pub fn send(&self, message: impl Into<Message>) -> io::Result<()> {
        self.outgoing.send(message.into())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Blood language server stopped"))
    }

    pub fn navigate(&mut self, mut request: Request, fallback: Response, trait_origins: Vec<Location>) -> Result<(), Response> {
        self.next_request += 1;
        let id = RequestId::from(format!("navigation-{}", self.next_request));
        request.id = id.clone();
        if self.send(request).is_err() {
            return Err(fallback);
        }
        self.navigation.insert(id, PendingNavigation {
            fallback,
            deadline: Instant::now() + Duration::from_secs(2),
            trait_origins,
        });
        Ok(())
    }

    pub fn navigation_response(&mut self, response: Response) -> Option<Response> {
        let pending = self.navigation.remove(&response.id)?;
        let fallback = pending.fallback;
        match response.response_result {
            Ok(result) if !result.is_null() && !result.as_array().is_some_and(Vec::is_empty) => {
                if !pending.trait_origins.is_empty() && points_only_at_trait_origin(&result, &pending.trait_origins)
                {
                    return Some(fallback);
                }
                Some(Response::new_ok(fallback.id, result))
            }
            _ => Some(fallback),
        }
    }

    pub fn expired_navigation(&mut self) -> impl Iterator<Item = Response> + '_ {
        let now = Instant::now();
        self.navigation.extract_if(move |_, pending| pending.deadline <= now)
            .map(|(_, pending)| pending.fallback)
    }

    pub fn remaining_navigation(&mut self) -> impl Iterator<Item = Response> + '_ {
        self.navigation.drain().map(|(_, pending)| pending.fallback)
    }

    pub fn diagnostics(&mut self, notification: Notification) -> Option<Notification> {
        if notification.method != PublishDiagnostics::METHOD {
            return None;
        }
        let params: PublishDiagnosticsParams = serde_json::from_value(notification.params).ok()?;
        if params.diagnostics.is_empty() {
            self.diagnostic_uris.remove(&params.uri);
        } else {
            self.diagnostic_uris.insert(params.uri.clone());
        }
        let effects: Vec<_> = params.diagnostics.iter()
            .filter(|diagnostic| crate::effect_fix::effect_diagnostic(diagnostic).is_some())
            .cloned().collect();
        if params.version.is_some() && !effects.is_empty() {
            self.effect_diagnostics.insert(params.uri.clone(), PublishDiagnosticsParams::new(
                params.uri.clone(), effects, params.version,
            ));
        } else {
            self.effect_diagnostics.remove(&params.uri);
        }
        Some(Notification::new(PublishDiagnostics::METHOD.into(), params))
    }

    pub fn effect_diagnostics(&self, uri: &Uri) -> Option<&PublishDiagnosticsParams> {
        self.effect_diagnostics.get(uri)
    }

    pub fn close_document(&mut self, uri: &Uri) {
        self.effect_diagnostics.remove(uri);
    }

    pub fn clear_diagnostics(&mut self) -> impl Iterator<Item = Notification> + '_ {
        self.diagnostic_uris.drain().map(|uri| {
            Notification::new(PublishDiagnostics::METHOD.into(), PublishDiagnosticsParams::new(uri, vec![], None))
        })
    }
}

fn points_only_at_trait_origin(result: &Value, origins: &[Location]) -> bool {
    let matches = |uri: &Uri, range: Range| {
        origins.iter().any(|origin| uri == &origin.uri && (range.start == origin.range.start
            || range.start < origin.range.end && origin.range.start < range.end))
    };
    match serde_json::from_value::<GotoDefinitionResponse>(result.clone()) {
        Ok(GotoDefinitionResponse::Scalar(location)) => matches(&location.uri, location.range),
        Ok(GotoDefinitionResponse::Array(locations)) => {
            matches!(locations.as_slice(), [location] if matches(&location.uri, location.range))
        }
        Ok(GotoDefinitionResponse::Link(links)) => matches!(links.as_slice(), [link]
            if matches(&link.target_uri, link.target_selection_range)),
        Err(_) => false,
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_millis(250);
        let id = RequestId::from(String::from("compiler-shutdown"));
        if self.send(Request::new(id.clone(), "shutdown".into(), Value::Null)).is_ok() {
            while let Ok(message) = self.incoming.recv_deadline(deadline) {
                if matches!(message, Message::Response(reply) if reply.id == id) {
                    let _ = self.send(Notification::new("exit".into(), Value::Null));
                    break;
                }
            }
        }
        while Instant::now() < deadline {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
