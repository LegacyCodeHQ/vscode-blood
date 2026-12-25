use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::{self, BufReader};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use lsp_server::{Message, Notification, Request, RequestId};
use lsp_types::notification::{Notification as _, PublishDiagnostics};
use lsp_types::{InitializeParams, PublishDiagnosticsParams, Uri};
use serde_json::{Value, json};

/// A separate, optional Blood compiler process serving the same workspace.
pub struct Compiler {
    child: Child,
    outgoing: Sender<Message>,
    incoming: Receiver<Message>,
    diagnostic_uris: HashSet<Uri>,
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

        let compiler = Self { child, outgoing, incoming, diagnostic_uris: HashSet::new() };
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
        Some(Notification::new(PublishDiagnostics::METHOD.into(), params))
    }

    pub fn clear_diagnostics(&mut self) -> impl Iterator<Item = Notification> + '_ {
        self.diagnostic_uris.drain().map(|uri| {
            Notification::new(PublishDiagnostics::METHOD.into(), PublishDiagnosticsParams::new(uri, vec![], None))
        })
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
