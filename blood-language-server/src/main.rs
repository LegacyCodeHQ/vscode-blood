//! A language server for Blood, built on the Tree-sitter grammar.

mod analysis;
mod compiler;
mod effect_fix;
mod folding;
mod grammar;
mod semantic;
mod type_probe;

use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use lsp_server::{Connection, Message, Notification, Request, Response};
use lsp_types::notification::{Cancel, DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument, Notification as _};
use lsp_types::request::{
    CodeActionRequest, Completion, DocumentHighlightRequest, DocumentSymbolRequest, FoldingRangeRequest, GotoDefinition, GotoImplementation, GotoTypeDefinition, HoverRequest, InlayHintRequest, PrepareRenameRequest, References, Rename, Request as _,
    SemanticTokensFullRequest, SignatureHelpRequest, WorkspaceSymbolRequest,
};
use lsp_types::{
    CodeActionKind, CodeActionOptions, CodeActionParams, CodeActionProviderCapability, CodeActionTriggerKind, DidCloseTextDocumentParams,
    CompletionItem, CompletionItemKind, CompletionItemLabelDetails, CompletionOptions, CompletionOptionsCompletionItem, CompletionParams, CompletionResponse, DocumentHighlight, Documentation, ImplementationProviderCapability,
    DocumentHighlightKind, Hover, HoverContents, HoverParams, HoverProviderCapability, MarkupContent, MarkupKind, DocumentHighlightParams, GotoDefinitionParams, GotoDefinitionResponse, InitializeParams, Location, NumberOrString, OneOf, Position, Range, ReferenceParams, ServerCapabilities,
    ParameterInformation, ParameterLabel, SemanticTokens, SemanticTokensFullOptions, SemanticTokensOptions, SemanticTokensParams, SemanticTokensResult,
    SemanticTokensServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind, TypeDefinitionProviderCapability, Uri,
    DocumentSymbolParams, FoldingRangeParams, FoldingRangeProviderCapability, InlayHint, InlayHintKind, InlayHintLabel, InlayHintParams, SignatureHelp, SignatureHelpOptions, SignatureHelpParams, SignatureInformation, SymbolInformation, SymbolKind, WorkspaceSymbolParams,
    DocumentChanges, OptionalVersionedTextDocumentIdentifier, RenameOptions, RenameParams, SaveOptions,
    TextDocumentEdit, TextDocumentPositionParams, TextDocumentSyncOptions, TextEdit, WorkspaceEdit,
};

use analysis::{Workspace, WorkspaceIndex};
use compiler::Compiler;
use semantic::Highlights;

struct PendingTypeProbe {
    revision: u64,
    bindings: Vec<(String, analysis::Target)>,
    request: Request,
    fallback: Response,
}

struct InlayRange {
    path: PathBuf,
    document: Arc<analysis::Document>,
    start: usize,
    end: usize,
}

const HELP: &str = "\
A language server for Blood.

Editors start it and talk to it over standard input and output, using the
Language Server Protocol; it is not meant to be run by hand.

Usage: blood-language-server [--version | --help]

Options:
  -V, --version  Print the version and exit
  -h, --help     Print this help and exit
";

fn main() -> Result<(), Box<dyn Error + Sync + Send>> {
    // Any other argument, such as `--stdio` from some clients, still starts the server.
    match std::env::args().nth(1).as_deref() {
        Some("--version" | "-V") => {
            println!("blood-language-server {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--help" | "-h") => {
            print!("{HELP}");
            return Ok(());
        }
        _ => {}
    }
    let (connection, io_threads) = Connection::stdio();
    let executable = std::env::var_os("BLOOD_COMPILER").unwrap_or_else(|| OsString::from("blood"));
    serve(connection, (!executable.is_empty()).then_some(executable.as_os_str()))?;
    io_threads.join()?;
    Ok(())
}

pub fn capabilities() -> ServerCapabilities {
    ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(TextDocumentSyncOptions {
            open_close: Some(true),
            change: Some(TextDocumentSyncKind::FULL),
            save: Some(SaveOptions::default().into()),
            ..TextDocumentSyncOptions::default()
        })),
        definition_provider: Some(OneOf::Left(true)),
        type_definition_provider: Some(TypeDefinitionProviderCapability::Simple(true)),
        implementation_provider: Some(ImplementationProviderCapability::Simple(true)),
        references_provider: Some(OneOf::Left(true)),
        rename_provider: Some(OneOf::Right(RenameOptions { prepare_provider: Some(true), work_done_progress_options: Default::default() })),
        document_highlight_provider: Some(OneOf::Left(true)),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        code_action_provider: Some(CodeActionProviderCapability::Options(CodeActionOptions {
            code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
            ..CodeActionOptions::default()
        })),
        completion_provider: Some(CompletionOptions {
            trigger_characters: Some(vec![".".to_string()]),
            completion_item: Some(CompletionOptionsCompletionItem { label_details_support: Some(true) }),
            ..CompletionOptions::default()
        }),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".to_string(), ",".to_string()]),
            retrigger_characters: Some(vec![",".to_string()]),
            ..SignatureHelpOptions::default()
        }),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(SemanticTokensOptions {
            legend: semantic::legend(),
            full: Some(SemanticTokensFullOptions::Bool(true)),
            ..SemanticTokensOptions::default()
        })),
        ..ServerCapabilities::default()
    }
}

/// Runs the server on `connection` until the client asks it to shut down.
fn serve(connection: Connection, executable: Option<&OsStr>) -> Result<(), Box<dyn Error + Sync + Send>> {
    serve_with_indexer(connection, executable, WorkspaceIndex::scan)
}

fn serve_with_indexer(
    connection: Connection,
    executable: Option<&OsStr>,
    indexer: impl FnOnce(Vec<PathBuf>, &AtomicBool) -> WorkspaceIndex + Send + 'static,
) -> Result<(), Box<dyn Error + Sync + Send>> {
    let capabilities = serde_json::to_value(capabilities())?;
    let params: InitializeParams = serde_json::from_value(connection.initialize(capabilities)?)?;
    let mut workspace = Workspace::new();
    let mut indexing = workspace.start_scan(workspace_roots(&params), indexer);
    let mut index_results = indexing.as_ref().map_or_else(crossbeam_channel::never, |scan| scan.result.clone());
    let mut touched = HashSet::new();
    let mut deferred = VecDeque::<(Request, u64)>::new();
    let compiler_executable = executable.map(OsStr::to_os_string);
    let mut compiler = compiler_executable.as_deref().and_then(|executable| match Compiler::start(executable, &params) {
        Ok(compiler) => Some(compiler),
        Err(error) => {
            if error.kind() != std::io::ErrorKind::NotFound {
                eprintln!("compiler diagnostics unavailable: {error}");
            }
            None
        }
    });
    let mut compiler_messages = compiler.as_ref().map_or_else(crossbeam_channel::never, Compiler::receiver);
    let mut navigation_clock = if compiler.is_some() {
        crossbeam_channel::tick(std::time::Duration::from_millis(250))
    } else {
        crossbeam_channel::never()
    };

    let workspace_edit = params.capabilities.workspace.as_ref()
        .and_then(|workspace| workspace.workspace_edit.as_ref());
    let versioned_edits = workspace_edit.and_then(|edit| edit.document_changes).unwrap_or(false);
    let confirm_edits = workspace_edit.is_some_and(|edit| edit.change_annotation_support.is_some())
        && params.capabilities.text_document.as_ref().and_then(|doc| doc.code_action.as_ref())
            .and_then(|action| action.honors_change_annotations).unwrap_or(false);
    let (probe_output, probes) = crossbeam_channel::unbounded::<Option<HashMap<String, String>>>();
    let mut pending_probe: Option<PendingTypeProbe> = None;
    let mut inferred_types = HashMap::new();
    let mut workspace_revision = 0;
    let colors = Highlights::new();

    loop {
        // Process waiting document changes and cancellations before replaying startup requests.
        let ready = if indexing.is_none() && connection.receiver.is_empty() {
            deferred.iter().position(|(request, _)| {
                pending_probe.is_none() || !matches!(request.method.as_str(),
                    InlayHintRequest::METHOD | HoverRequest::METHOD | Completion::METHOD)
            })
        } else {
            None
        };
        let message = if let Some(position) = ready {
            let (request, revision) = deferred.remove(position).expect("a deferred request is ready");
            if revision != workspace_revision && request.method != WorkspaceSymbolRequest::METHOD {
                connection.sender.send(Response::new_err(request.id, lsp_server::ErrorCode::ContentModified as i32,
                    "The workspace changed while indexing. Retry the request.".into()).into())?;
                continue;
            }
            Message::Request(request)
        } else {
            crossbeam_channel::select! {
                recv(connection.receiver) -> message => match message {
                    Ok(message) => message,
                    Err(_) => break,
                },
                recv(index_results) -> result => {
                    workspace.finish_scan(result?, &touched);
                    touched.clear();
                    indexing = None;
                    index_results = crossbeam_channel::never();
                    continue;
                }
                recv(compiler_messages) -> message => {
                    match message {
                        Ok(Message::Notification(notification)) => {
                            if let Some(diagnostics) = compiler.as_mut().and_then(|compiler| compiler.diagnostics(notification)) {
                                connection.sender.send(diagnostics.into())?;
                            }
                        }
                        Ok(Message::Response(response)) => {
                            if let Some(response) = compiler.as_mut().and_then(|compiler| compiler.navigation_response(response)) {
                                connection.sender.send(response.into())?;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            if let Some(mut stopped) = compiler.take() {
                                for notification in stopped.clear_diagnostics() {
                                    connection.sender.send(notification.into())?;
                                }
                                for response in stopped.remaining_navigation() {
                                    connection.sender.send(response.into())?;
                                }
                            }
                            compiler_messages = crossbeam_channel::never();
                            navigation_clock = crossbeam_channel::never();
                        }
                    }
                    continue;
                }
                recv(navigation_clock) -> _ => {
                    if let Some(compiler) = compiler.as_mut() {
                        for response in compiler.expired_navigation() {
                            connection.sender.send(response.into())?;
                        }
                    }
                    continue;
                }
                recv(probes) -> result => {
                    if let (Ok(types), Some(PendingTypeProbe { revision, bindings, request, fallback })) = (result, pending_probe.take()) {
                        let reply = if revision == workspace_revision {
                            let mut types = types.unwrap_or_default();
                            let mut resolved = None;
                            for (hole, binding) in bindings {
                                if let Some(ty) = types.remove(&hole) {
                                    inferred_types.insert(binding.clone(), ty);
                                    resolved = Some(binding);
                                }
                            }
                            if let Some(binding) = resolved {
                                if request.method == InlayHintRequest::METHOD {
                                    let range = inlay_range(&workspace, &request);
                                    inlay_response(&workspace, &request, range.as_ref(), &inferred_types)
                                } else {
                                    inferred_response(&workspace, &request, &binding, &inferred_types[&binding], fallback)
                                }
                            } else if request.method == HoverRequest::METHOD && let Some(compiler) = compiler.as_mut() {
                                match compiler.navigate(request, fallback, vec![]) {
                                    Ok(()) => continue,
                                    Err(fallback) => fallback,
                                }
                            } else {
                                fallback
                            }
                        } else {
                            Response::new_ok(fallback.id, serde_json::Value::Null)
                        };
                        connection.sender.send(reply.into())?;
                    }
                    continue;
                }
            }
        };
        match message {
            Message::Request(request) => {
                if connection.handle_shutdown(&request)? {
                    return Ok(());
                }
                if indexing.is_some() && matches!(request.method.as_str(), References::METHOD | Rename::METHOD
                    | PrepareRenameRequest::METHOD | WorkspaceSymbolRequest::METHOD | GotoImplementation::METHOD)
                {
                    deferred.push_back((request, workspace_revision));
                    continue;
                }
                if request.method == CodeActionRequest::METHOD {
                    let actions = serde_json::from_value::<CodeActionParams>(request.params).ok()
                        .filter(|_| versioned_edits)
                        .and_then(|params| {
                            let uri = &params.text_document.uri;
                            let batch = compiler.as_ref()?.effect_diagnostics(uri)?;
                            let path = path_of(uri)?;
                            let document = workspace.document(&path)?;
                            let invoked = params.context.trigger_kind == Some(CodeActionTriggerKind::INVOKED);
                            let mut actions = effect_fix::actions(&document, batch, params);
                            if let Some(executable) = compiler_executable.as_deref()
                                .filter(|_| invoked && confirm_edits && indexing.is_none())
                            {
                                let propagated: Vec<_> = actions.iter().filter_map(|action| {
                                    let diagnostic = action.diagnostics.as_ref()?.first()?;
                                    effect_fix::propagate(&workspace, &path, diagnostic, executable)
                                }).collect();
                                actions.extend(propagated);
                            }
                            Some(actions)
                        }).unwrap_or_default();
                    connection.sender.send(Response::new_ok(request.id, actions).into())?;
                    continue;
                }
                if !matches!(request.method.as_str(), GotoDefinition::METHOD | HoverRequest::METHOD | Completion::METHOD | InlayHintRequest::METHOD) {
                    let retry = (indexing.is_some()
                        && matches!(request.method.as_str(), GotoTypeDefinition::METHOD | SignatureHelpRequest::METHOD))
                        .then(|| request.clone());
                    let response = handle_request(&workspace, &colors, request, versioned_edits, compiler_executable.as_deref());
                    if let Some(request) = retry && response.response_result.as_ref().is_ok_and(serde_json::Value::is_null) {
                        deferred.push_back((request, workspace_revision));
                        continue;
                    }
                    connection.sender.send(response.into())?;
                    continue;
                }
                let inlay = (request.method == InlayHintRequest::METHOD)
                    .then(|| inlay_range(&workspace, &request)).flatten();
                let (response, trait_origins) = if request.method == GotoDefinition::METHOD {
                    let (result, trait_origins) = serde_json::from_value::<GotoDefinitionParams>(request.params.clone())
                        .ok().and_then(|params| definition(&workspace, params)).unzip();
                    (Response::new_ok(request.id.clone(), result), trait_origins.unwrap_or_default())
                } else if request.method == InlayHintRequest::METHOD {
                    (inlay_response(&workspace, &request, inlay.as_ref(), &inferred_types), vec![])
                } else {
                    (handle_request(&workspace, &colors, request.clone(), versioned_edits, compiler_executable.as_deref()), vec![])
                };
                if let Some(executable) = compiler_executable.as_ref() {
                    let probes = if let Some(range) = inlay.as_ref() {
                        workspace.inlay_type_probes(&range.path, &range.document, range.start, range.end, &inferred_types)
                    } else if let Some(probe) = expression_type_probe(&workspace, &request) {
                        if let Some(ty) = inferred_types.get(&probe.binding) {
                            connection.sender.send(inferred_response(&workspace, &request, &probe.binding, ty, response).into())?;
                            continue;
                        }
                        vec![probe]
                    } else {
                        vec![]
                    };
                    if let Some(root) = probes.first().and_then(|probe| workspace.validation_root(&probe.binding.path)) {
                        if indexing.is_some() || pending_probe.is_some() {
                            deferred.push_back((request, workspace_revision));
                            continue;
                        }
                        let root = root.to_path_buf();
                        let mut edits = Vec::new();
                        let mut bindings = Vec::new();
                        for probe in probes {
                            bindings.push((probe.hole, probe.binding));
                            edits.extend(probe.edits);
                        }
                        let snapshot = workspace.snapshot(&root, &edits);
                        pending_probe = Some(PendingTypeProbe {
                            revision: workspace_revision, bindings, request, fallback: response,
                        });
                        let executable = executable.clone();
                        let output = probe_output.clone();
                        std::thread::spawn(move || {
                            let _ = output.send(type_probe::infer(&executable, &root, snapshot));
                        });
                        continue;
                    }
                }
                if indexing.is_some() {
                    if matches!(request.method.as_str(), GotoDefinition::METHOD | HoverRequest::METHOD)
                        && response.response_result.as_ref().is_ok_and(serde_json::Value::is_null)
                    {
                        deferred.push_back((request, workspace_revision));
                    } else {
                        connection.sender.send(response.into())?;
                    }
                    continue;
                }
                let response = if matches!(request.method.as_str(), GotoDefinition::METHOD | HoverRequest::METHOD)
                    && let Some(compiler) = compiler.as_mut()
                {
                    match compiler.navigate(request, response, trait_origins) {
                        Ok(()) => continue,
                        Err(fallback) => fallback,
                    }
                } else {
                    response
                };
                connection.sender.send(Message::Response(response))?;
            }
            Message::Notification(notification) => {
                if notification.method == Cancel::METHOD
                    && let Ok(params) = serde_json::from_value::<lsp_types::CancelParams>(notification.params.clone())
                {
                    let id = match params.id {
                        NumberOrString::Number(id) => id.into(),
                        NumberOrString::String(id) => id.into(),
                    };
                    if let Some(position) = deferred.iter().position(|(request, _)| request.id == id) {
                        deferred.remove(position);
                        connection.sender.send(Response::new_err(id, lsp_server::ErrorCode::RequestCanceled as i32,
                            "Request cancelled while waiting for workspace indexing.".into()).into())?;
                    }
                    continue;
                }
                if matches!(notification.method.as_str(),
                    DidOpenTextDocument::METHOD | DidChangeTextDocument::METHOD |
                    DidSaveTextDocument::METHOD | DidCloseTextDocument::METHOD)
                {
                    workspace_revision += 1;
                    inferred_types.clear();
                    if let Some(compiler) = &mut compiler {
                        if notification.method == DidCloseTextDocument::METHOD
                            && let Ok(params) = serde_json::from_value::<DidCloseTextDocumentParams>(notification.params.clone())
                        {
                            compiler.close_document(&params.text_document.uri);
                        }
                        let _ = compiler.send(notification.clone());
                    }
                }
                if let Some(path) = handle_notification(&mut workspace, notification) && indexing.is_some() {
                    touched.insert(path);
                }
            }
            Message::Response(_) => {}
        }
    }
    Ok(())
}

fn workspace_roots(params: &InitializeParams) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = params
        .workspace_folders
        .iter()
        .flatten()
        .filter_map(|folder| path_of(&folder.uri))
        .collect();
    #[allow(deprecated)]
    if roots.is_empty() {
        roots.extend(params.root_uri.as_ref().and_then(path_of));
    }
    roots
}

fn path_of(uri: &Uri) -> Option<PathBuf> {
    let path = url::Url::parse(uri.as_str()).ok()?.to_file_path().ok()?;
    Some(path.canonicalize().unwrap_or(path))
}

fn uri_of(path: &std::path::Path) -> Option<Uri> {
    Uri::from_str(url::Url::from_file_path(path).ok()?.as_str()).ok()
}

fn handle_request(workspace: &Workspace, colors: &Highlights, request: Request, versioned_edits: bool, compiler_executable: Option<&OsStr>) -> Response {
    match request.method.as_str() {
        SemanticTokensFullRequest::METHOD => {
            let result = serde_json::from_value::<SemanticTokensParams>(request.params).ok().and_then(|params| {
                let document = workspace.document(&path_of(&params.text_document.uri)?)?;
                Some(SemanticTokensResult::Tokens(SemanticTokens { result_id: None, data: colors.tokens(&document) }))
            });
            Response::new_ok(request.id, result)
        }
        GotoTypeDefinition::METHOD => {
            let result = serde_json::from_value::<GotoDefinitionParams>(request.params)
                .ok()
                .and_then(|params| type_definition(workspace, params));
            Response::new_ok(request.id, result)
        }
        GotoImplementation::METHOD => {
            let result = serde_json::from_value::<GotoDefinitionParams>(request.params)
                .ok()
                .and_then(|params| implementation(workspace, params));
            Response::new_ok(request.id, result)
        }
        HoverRequest::METHOD => {
            let result = serde_json::from_value::<HoverParams>(request.params).ok().and_then(|params| hover(workspace, params));
            Response::new_ok(request.id, result)
        }
        SignatureHelpRequest::METHOD => {
            let result = serde_json::from_value::<SignatureHelpParams>(request.params).ok().and_then(|params| {
                let position = params.text_document_position_params;
                let path = path_of(&position.text_document.uri)?;
                let offset = workspace.document(&path)?.offset(position.position.line, position.position.character);
                let signature = workspace.signature_help(&path, offset)?;
                let active_parameter = signature.active_parameter;
                Some(SignatureHelp {
                    signatures: vec![SignatureInformation {
                        label: signature.label,
                        documentation: signature.documentation.map(Documentation::String),
                        parameters: Some(signature.parameters.into_iter().map(|label| ParameterInformation {
                            label: ParameterLabel::Simple(label),
                            documentation: None,
                        }).collect()),
                        active_parameter: Some(active_parameter),
                    }],
                    active_signature: Some(0),
                    active_parameter: Some(active_parameter),
                })
            });
            Response::new_ok(request.id, result)
        }
        Completion::METHOD => {
            let result = serde_json::from_value::<CompletionParams>(request.params)
                .ok()
                .map(|params| CompletionResponse::Array(completions(workspace, params, None)));
            Response::new_ok(request.id, result)
        }
        DocumentHighlightRequest::METHOD => {
            let result = serde_json::from_value::<DocumentHighlightParams>(request.params)
                .ok()
                .map(|params| highlights(workspace, params));
            Response::new_ok(request.id, result)
        }
        PrepareRenameRequest::METHOD => {
            let result = serde_json::from_value::<TextDocumentPositionParams>(request.params).ok()
                .and_then(|params| {
                    let path = path_of(&params.text_document.uri)?;
                    let offset = workspace.document(&path)?.offset(params.position.line, params.position.character);
                    location(&workspace.prepare_rename(&path, offset)?).map(|location| location.range)
                });
            Response::new_ok(request.id, result)
        }
        Rename::METHOD => {
            let result = serde_json::from_value::<RenameParams>(request.params)
                .map_err(|_| "Invalid rename request.")
                .and_then(|params| rename(workspace, params, versioned_edits, compiler_executable));
            match result {
                Ok(edit) => Response::new_ok(request.id, edit),
                Err(message) => Response::new_err(request.id, lsp_server::ErrorCode::InvalidRequest as i32, message.into()),
            }
        }
        References::METHOD => {
            let result = serde_json::from_value::<ReferenceParams>(request.params)
                .ok()
                .map(|params| references(workspace, params));
            Response::new_ok(request.id, result)
        }
        DocumentSymbolRequest::METHOD => {
            let result = serde_json::from_value::<DocumentSymbolParams>(request.params)
                .ok()
                .and_then(|params| path_of(&params.text_document.uri))
                .map(|path| {
                    workspace.document_declarations(&path).iter()
                        .filter_map(symbol)
                        .collect::<Vec<_>>()
                });
            Response::new_ok(request.id, result)
        }
        WorkspaceSymbolRequest::METHOD => {
            let result = serde_json::from_value::<WorkspaceSymbolParams>(request.params)
                .ok()
                .map(|params| workspace_symbols(workspace, &params.query));
            Response::new_ok(request.id, result)
        }
        FoldingRangeRequest::METHOD => {
            let result = serde_json::from_value::<FoldingRangeParams>(request.params)
                .ok()
                .and_then(|params| path_of(&params.text_document.uri))
                .and_then(|path| workspace.document(&path))
                .map(|document| folding::ranges(&document));
            Response::new_ok(request.id, result)
        }
        _ => {
            eprintln!("unsupported request {}", request.method);
            Response::new_err(request.id, lsp_server::ErrorCode::MethodNotFound as i32, format!("unsupported request {}", request.method))
        }
    }
}

fn definition(workspace: &Workspace, params: GotoDefinitionParams) -> Option<(GotoDefinitionResponse, Vec<Location>)> {
    let position = params.text_document_position_params;
    let path = path_of(&position.text_document.uri)?;
    let Some(document) = workspace.document(&path) else {
        eprintln!("definition: {} is not indexed", path.display());
        return None;
    };
    let offset = document.offset(position.position.line, position.position.character);
    let (targets, trait_origins) = workspace.definitions_with_trait_origins(&path, offset);
    let locations: Vec<Location> = targets.iter().filter_map(location).collect();
    eprintln!(
        "definition at {}:{}:{}: {} found",
        path.display(),
        position.position.line + 1,
        position.position.character + 1,
        locations.len()
    );
    (!locations.is_empty()).then(|| {
        let origins = trait_origins.into_iter().flatten().filter_map(|target| location(&target)).collect();
        (GotoDefinitionResponse::Array(locations), origins)
    })
}

fn type_definition(workspace: &Workspace, params: GotoDefinitionParams) -> Option<GotoDefinitionResponse> {
    let position = params.text_document_position_params;
    let path = path_of(&position.text_document.uri)?;
    let document = workspace.document(&path)?;
    let offset = document.offset(position.position.line, position.position.character);
    let locations: Vec<Location> = workspace.type_definition(&path, offset)
        .into_iter()
        .filter_map(|target| location(&target))
        .collect();
    (!locations.is_empty()).then_some(GotoDefinitionResponse::Array(locations))
}

fn implementation(workspace: &Workspace, params: GotoDefinitionParams) -> Option<GotoDefinitionResponse> {
    let position = params.text_document_position_params;
    let path = path_of(&position.text_document.uri)?;
    let document = workspace.document(&path)?;
    let offset = document.offset(position.position.line, position.position.character);
    let locations: Vec<Location> = workspace.implementations(&path, offset)
        .into_iter()
        .filter_map(|target| location(&target))
        .collect();
    (!locations.is_empty()).then_some(GotoDefinitionResponse::Array(locations))
}

fn location(target: &analysis::Target) -> Option<Location> {
    let (start_line, start_char) = target.start_position;
    let (end_line, end_char) = target.end_position;
    Some(Location::new(uri_of(&target.path)?, Range::new(Position::new(start_line, start_char), Position::new(end_line, end_char))))
}

fn rename(workspace: &Workspace, params: RenameParams, versioned: bool, compiler_executable: Option<&OsStr>) -> Result<WorkspaceEdit, &'static str> {
    let position = params.text_document_position;
    let path = path_of(&position.text_document.uri).ok_or("Rename requires a file.")?;
    let document = workspace.document(&path).ok_or("Open the Blood file before renaming.")?;
    let offset = document.offset(position.position.line, position.position.character);
    let rename = workspace.rename(&path, offset, &params.new_name)?;
    if rename.requires_compiler {
        let executable = compiler_executable.ok_or("This symbol kind requires the Blood compiler to validate the rename.")?;
        if rename.requires_blood_0_0_26 && !supports_uppercase_shorthand_bindings(executable) {
            return Err("Renaming an uppercase shorthand pattern binding requires Blood 0.0.26 or newer.");
        }
        validate_rename(workspace, &path, &rename.edits, executable)?;
    }
    let mut by_file: HashMap<PathBuf, Vec<analysis::SourceEdit>> = HashMap::new();
    for edit in rename.edits {
        by_file.entry(edit.target.path.clone()).or_default().push(edit);
    }

    let mut edit = WorkspaceEdit::default();
    let mut changes = HashMap::new();
    let mut versioned_changes = Vec::new();
    for (destination, planned) in by_file {
        let version = workspace.open_version(&destination);
        if !workspace.can_edit_from(&path, &destination) {
            return Err("Rename would edit a file outside this workspace folder.");
        }
        if version.is_none() && !workspace.unchanged_on_disk(&destination) {
            return Err("An affected file changed on disk. Open it and retry the rename.");
        }
        let uri = uri_of(&planned[0].target.path).ok_or("An affected file has no file URI.")?;
        let edits: Vec<_> = planned.iter().map(|edit| {
            let range = location(&edit.target).expect("verified rename location").range;
            TextEdit::new(range, edit.replacement.clone())
        }).collect();
        if versioned {
            versioned_changes.push(TextDocumentEdit {
                text_document: OptionalVersionedTextDocumentIdentifier { uri, version },
                edits: edits.into_iter().map(OneOf::Left).collect(),
            });
        } else {
            changes.insert(uri, edits);
        }
    }
    if versioned {
        edit.document_changes = Some(DocumentChanges::Edits(versioned_changes));
    } else {
        edit.changes = Some(changes);
    }
    Ok(edit)
}

fn supports_uppercase_shorthand_bindings(executable: &OsStr) -> bool {
    let Ok(output) = Command::new(executable).arg("--version").output() else { return false };
    if !output.status.success() {
        return false;
    }
    let Ok(version) = std::str::from_utf8(&output.stdout) else { return false };
    let mut words = version.split_whitespace();
    if words.next() != Some("blood") {
        return false;
    }
    let Some(version) = words.next() else { return false };
    let parts: Vec<_> = version.split('.').map(str::parse::<u32>).collect();
    matches!(parts.as_slice(), [Ok(major), Ok(minor), Ok(patch)] if (*major, *minor, *patch) >= (0, 0, 26))
}

static VALIDATION_ID: AtomicU64 = AtomicU64::new(0);

struct ValidationDirectory(PathBuf);

impl Drop for ValidationDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn validate_rename(
    workspace: &Workspace,
    from: &std::path::Path,
    edits: &[analysis::SourceEdit],
    executable: &OsStr,
) -> Result<(), &'static str> {
    let root = workspace.validation_root(from).ok_or("Compiler validation requires a workspace folder.")?;
    if edits.iter().any(|edit| !edit.target.path.starts_with(root)) {
        return Err("Cannot validate a file outside this workspace folder.");
    }
    let temporary = stage_workspace(root, workspace.snapshot(root, edits).documents())?;
    let database = temporary.0.join("compiler-db");
    let output = Command::new(executable)
        .arg("--db").arg(database)
        .arg("--no-color")
        .arg("check").arg(&temporary.0)
        .current_dir(&temporary.0)
        .output()
        .map_err(|_| "Could not start Blood to validate the rename.")?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        eprintln!("rename validation failed: {}", detail.trim());
        return Err("Blood rejected the renamed workspace; no edit was applied.");
    }
    Ok(())
}

fn stage_workspace(
    root: &std::path::Path,
    documents: impl IntoIterator<Item = Result<(PathBuf, String), &'static str>>,
) -> Result<ValidationDirectory, &'static str> {
    let id = VALIDATION_ID.fetch_add(1, Ordering::Relaxed);
    let temporary = std::env::temp_dir().join(format!("blood-language-server-check-{}-{id}", std::process::id()));
    fs::create_dir(&temporary).map_err(|_| "Could not create a temporary workspace for compiler validation.")?;
    let temporary = ValidationDirectory(temporary);
    let mut staged_locks = HashSet::new();
    for document in documents {
        let (path, text) = document?;
        let relative = path.strip_prefix(root).map_err(|_| "Cannot validate a file outside this workspace folder.")?;
        let destination = temporary.0.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|_| "Could not stage the workspace for compiler validation.")?;
        }
        fs::write(&destination, text).map_err(|_| "Could not stage the workspace for compiler validation.")?;
        if matches!(path.file_name().and_then(OsStr::to_str), Some("package.blood" | "workspace.blood")) {
            let lock_path = path.with_file_name("package.lock");
            if staged_locks.insert(lock_path.clone()) {
                match fs::symlink_metadata(&lock_path) {
                    Ok(metadata) if metadata.is_file() => {
                        fs::copy(lock_path, destination.with_file_name("package.lock"))
                            .map_err(|_| "Could not stage package.lock for compiler validation.")?;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    _ => return Err("Could not read package.lock for compiler validation."),
                }
            }
        }
    }
    Ok(temporary)
}

fn workspace_symbols(workspace: &Workspace, query: &str) -> Vec<SymbolInformation> {
    let query = query.trim().to_lowercase();
    let matches = |name: &str| name.to_lowercase().contains(&query);
    let mut symbols: Vec<_> = workspace.declarations().iter()
        .filter(|item| {
            matches(&item.name) || item.owner.as_ref().or(item.namespace.as_ref())
                .is_some_and(|container| matches(&format!("{container}.{}", item.name)))
        })
        .filter_map(symbol)
        .collect();
    symbols.sort_by(|a, b| {
        (&a.name, a.location.uri.as_str(), a.location.range.start)
            .cmp(&(&b.name, b.location.uri.as_str(), b.location.range.start))
    });
    symbols.truncate(200);
    symbols
}

#[allow(deprecated)] // SymbolInformation retains this field for older LSP clients.
fn symbol(item: &analysis::Declaration) -> Option<SymbolInformation> {
    let kind = match item.kind {
        analysis::Kind::Variable => SymbolKind::VARIABLE,
        analysis::Kind::Function => SymbolKind::FUNCTION,
        analysis::Kind::Method | analysis::Kind::ImplMethod => SymbolKind::METHOD,
        analysis::Kind::Struct => SymbolKind::STRUCT,
        analysis::Kind::Enum => SymbolKind::ENUM,
        analysis::Kind::Trait => SymbolKind::INTERFACE,
        analysis::Kind::EnumMember => SymbolKind::ENUM_MEMBER,
        analysis::Kind::Constant => SymbolKind::CONSTANT,
        analysis::Kind::Service => SymbolKind::INTERFACE,
        analysis::Kind::Layer => SymbolKind::CLASS,
        analysis::Kind::Field => SymbolKind::FIELD,
    };
    Some(SymbolInformation {
        name: item.name.clone(),
        kind,
        tags: None,
        deprecated: None,
        location: location(&item.target)?,
        container_name: item.owner.clone().or_else(|| item.namespace.clone()),
    })
}

fn references(workspace: &Workspace, params: ReferenceParams) -> Vec<Location> {
    let position = params.text_document_position;
    let Some(path) = path_of(&position.text_document.uri) else { return vec![] };
    let Some(document) = workspace.document(&path) else { return vec![] };
    let offset = document.offset(position.position.line, position.position.character);
    let found: Vec<Location> = workspace
        .references(&path, offset, params.context.include_declaration)
        .iter()
        .filter_map(location)
        .collect();
    eprintln!("references at {}:{}:{}: {} found", path.display(), position.position.line + 1, position.position.character + 1, found.len());
    found
}

fn highlights(workspace: &Workspace, params: DocumentHighlightParams) -> Vec<DocumentHighlight> {
    let position = params.text_document_position_params;
    let Some(path) = path_of(&position.text_document.uri) else { return vec![] };
    let Some(document) = workspace.document(&path) else { return vec![] };
    let offset = document.offset(position.position.line, position.position.character);
    let declarations = workspace.definition(&path, offset);
    workspace
        .highlights(&path, offset)
        .into_iter()
        .filter_map(|target| {
            let range = location(&target)?.range;
            // The declaration is where the name is written; the rest read it.
            let kind = if declarations.contains(&target) { DocumentHighlightKind::WRITE } else { DocumentHighlightKind::READ };
            Some(DocumentHighlight { range, kind: Some(kind) })
        })
        .collect()
}

fn hover(workspace: &Workspace, params: HoverParams) -> Option<Hover> {
    let position = params.text_document_position_params;
    let path = path_of(&position.text_document.uri)?;
    let document = workspace.document(&path)?;
    let offset = document.offset(position.position.line, position.position.character);
    let value = workspace.hover(&path, offset)?;
    Some(Hover { contents: HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value }), range: None })
}

fn inlay_range(workspace: &Workspace, request: &Request) -> Option<InlayRange> {
    let params: InlayHintParams = serde_json::from_value(request.params.clone()).ok()?;
    let path = path_of(&params.text_document.uri)?;
    let document = workspace.document(&path)?;
    let start = document.offset(params.range.start.line, params.range.start.character);
    let end = document.offset(params.range.end.line, params.range.end.character);
    Some(InlayRange { path, document, start, end })
}

fn inlay_response(workspace: &Workspace, request: &Request, range: Option<&InlayRange>,
    inferred: &HashMap<analysis::Target, String>) -> Response {
    let result = range.map(|range| {
        workspace.type_hints(&range.path, &range.document, range.start, range.end, inferred)
            .into_iter().map(|hint| {
                let (line, character) = range.document.position(hint.offset);
                InlayHint {
                    position: Position::new(line, character),
                    label: InlayHintLabel::String(hint.label),
                    kind: Some(InlayHintKind::TYPE),
                    text_edits: None,
                    tooltip: None,
                    padding_left: None,
                    padding_right: None,
                    data: None,
                }
            }).collect::<Vec<_>>()
    });
    Response::new_ok(request.id.clone(), result)
}

fn expression_type_probe(workspace: &Workspace, request: &Request) -> Option<analysis::TypeProbe> {
    let for_completion = match request.method.as_str() {
        Completion::METHOD => true,
        HoverRequest::METHOD => false,
        _ => return None,
    };
    let position = serde_json::from_value::<TextDocumentPositionParams>(request.params.clone()).ok()?;
    let path = path_of(&position.text_document.uri)?;
    let offset = workspace.document(&path)?.offset(position.position.line, position.position.character);
    if for_completion {
        workspace.completion_type_probe(&path, offset)
    } else {
        workspace.hover_type_probe(&path, offset)
    }
}

fn inferred_response(workspace: &Workspace, request: &Request, binding: &analysis::Target,
    ty: &str, mut fallback: Response) -> Response {
    if request.method == Completion::METHOD {
        let members = serde_json::from_value::<CompletionParams>(request.params.clone()).ok()
            .map_or_else(Vec::new, |params| completions(workspace, params, Some(ty)));
        return if members.is_empty() { fallback } else {
            Response::new_ok(fallback.id, CompletionResponse::Array(members))
        };
    }
    if let Some(document) = workspace.document(&binding.path)
        && let Ok(result) = &mut fallback.response_result
        && let Some(value) = result.pointer_mut("/contents/value")
    {
        let name = &document.text[binding.start..binding.end];
        let docs = value.as_str().and_then(|text| text.split_once("\n```")).map_or("", |(_, suffix)| suffix);
        *value = serde_json::Value::String(format!("```blood\nlet {name}: {ty}\n```{docs}"));
    }
    fallback
}

fn completions(workspace: &Workspace, params: CompletionParams, receiver: Option<&str>) -> Vec<CompletionItem> {
    let position = params.text_document_position;
    let Some(path) = path_of(&position.text_document.uri) else { return vec![] };
    let Some(document) = workspace.document(&path) else { return vec![] };
    let offset = document.offset(position.position.line, position.position.character);
    let items = match receiver {
        Some(ty) => workspace.completions_with_receiver_type(&path, offset, ty),
        None => workspace.completions(&path, offset),
    };
    items.into_iter()
        .map(|c| {
            let label_details = c.origin.map(|description| {
                let detail = c.detail.as_deref()
                    .and_then(|signature| signature.strip_prefix("r#").unwrap_or(signature).strip_prefix(&c.label))
                    .map(str::to_string);
                CompletionItemLabelDetails { description: Some(description), detail }
            });
            CompletionItem {
                kind: Some(match c.kind {
                    analysis::Kind::Variable => CompletionItemKind::VARIABLE,
                    analysis::Kind::Function => CompletionItemKind::FUNCTION,
                    analysis::Kind::Method | analysis::Kind::ImplMethod => CompletionItemKind::METHOD,
                    analysis::Kind::Struct => CompletionItemKind::STRUCT,
                    analysis::Kind::Enum => CompletionItemKind::ENUM,
                    analysis::Kind::Trait => CompletionItemKind::INTERFACE,
                    analysis::Kind::EnumMember => CompletionItemKind::ENUM_MEMBER,
                    analysis::Kind::Constant => CompletionItemKind::CONSTANT,
                    analysis::Kind::Service => CompletionItemKind::INTERFACE,
                    analysis::Kind::Layer => CompletionItemKind::CLASS,
                    analysis::Kind::Field => CompletionItemKind::FIELD,
                }),
                detail: c.detail,
                documentation: c.documentation.map(Documentation::String),
                label_details,
                label: c.label,
                ..CompletionItem::default()
            }
        })
        .collect()
}

fn handle_notification(workspace: &mut Workspace, notification: Notification) -> Option<PathBuf> {
    let path = match notification.method.as_str() {
        DidOpenTextDocument::METHOD => {
            let params: lsp_types::DidOpenTextDocumentParams = serde_json::from_value(notification.params).ok()?;
            let path = path_of(&params.text_document.uri)?;
            workspace.set_open(path.clone(), params.text_document.text, params.text_document.version);
            path
        }
        DidChangeTextDocument::METHOD => {
            let params: lsp_types::DidChangeTextDocumentParams = serde_json::from_value(notification.params).ok()?;
            let path = path_of(&params.text_document.uri)?;
            // Full sync: the last change holds the whole text.
            let change = params.content_changes.into_iter().last()?;
            workspace.set_open(path.clone(), change.text, params.text_document.version);
            path
        }
        DidCloseTextDocument::METHOD => {
            let params: DidCloseTextDocumentParams = serde_json::from_value(notification.params).ok()?;
            let path = path_of(&params.text_document.uri)?;
            // Unsaved edits are dropped; the file on disk is the source again.
            workspace.close(path.clone());
            path
        }
        _ => return None,
    };
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn request(id: i32, method: &str, params: serde_json::Value) -> Message {
        Message::Request(Request::new(id.into(), method.to_string(), params))
    }

    fn notify(method: &str, params: serde_json::Value) -> Message {
        Message::Notification(Notification::new(method.to_string(), params))
    }

    #[test]
    fn serves_open_documents_during_startup_and_keeps_newer_edits() {
        use std::time::Duration;

        let source = std::env::temp_dir().join(format!("blood-ls-startup-{}", std::process::id()));
        fs::create_dir(&source).unwrap();
        let source = ValidationDirectory(source.canonicalize().unwrap());
        let main = source.0.join("main.blood");
        let api = source.0.join("api.blood");
        let deleted = source.0.join("deleted.blood");
        let saved = "fn saved() -> u64 { let old = 1u64; old }\n";
        let edited = "fn edited() -> u64 { let current = answer(); current }\n";
        fs::write(&main, saved).unwrap();
        fs::write(&api, "fn answer() -> u64 { 42u64 }\n").unwrap();
        fs::write(&deleted, "fn deleted() {}\n").unwrap();
        let main_uri = uri_of(&main).unwrap();
        let api_uri = uri_of(&api).unwrap();
        let deleted_uri = uri_of(&deleted).unwrap();

        let (snapshot_ready, snapshot) = crossbeam_channel::bounded(1);
        let (release, wait) = crossbeam_channel::bounded(1);
        let (server, client) = Connection::memory();
        let thread = std::thread::spawn(move || {
            serve_with_indexer(server, None, move |roots, cancelled| {
                let index = WorkspaceIndex::scan(roots, cancelled);
                let _ = snapshot_ready.send(());
                let _ = wait.recv();
                index
            }).unwrap();
        });
        let reply = |id| {
            let Message::Response(response) = client.receiver.recv_timeout(Duration::from_secs(5)).unwrap()
                else { panic!("expected a response") };
            assert_eq!(response.id, lsp_server::RequestId::from(id));
            response.response_result
        };
        client.sender.send(request(1, "initialize", json!({
            "rootUri": uri_of(&source.0).unwrap(), "capabilities": {},
        }))).unwrap();
        reply(1).unwrap();
        client.sender.send(notify("initialized", json!({}))).unwrap();
        snapshot.recv_timeout(Duration::from_secs(5)).unwrap();
        client.sender.send(notify("textDocument/didOpen", json!({"textDocument": {
            "uri": main_uri, "languageId": "blood", "version": 1, "text": saved,
        }}))).unwrap();
        client.sender.send(request(2, "textDocument/rename", json!({
            "textDocument": {"uri": main_uri}, "position": {"line": 0, "character": saved.rfind("old").unwrap()},
            "newName": "renamed",
        }))).unwrap();
        client.sender.send(notify("textDocument/didChange", json!({
            "textDocument": {"uri": main_uri, "version": 2}, "contentChanges": [{"text": edited}],
        }))).unwrap();
        client.sender.send(notify("textDocument/didOpen", json!({"textDocument": {
            "uri": deleted_uri, "languageId": "blood", "version": 1, "text": "fn deleted() {}\n",
        }}))).unwrap();
        fs::remove_file(&deleted).unwrap();
        client.sender.send(notify("textDocument/didClose", json!({"textDocument": {"uri": deleted_uri}}))).unwrap();

        client.sender.send(request(3, "textDocument/semanticTokens/full", json!({"textDocument": {"uri": main_uri}}))).unwrap();
        assert!(!reply(3).unwrap()["data"].as_array().unwrap().is_empty());
        let local_definition = json!({
            "textDocument": {"uri": main_uri}, "position": {"line": 0, "character": edited.rfind("current").unwrap()},
        });
        client.sender.send(request(4, "textDocument/definition", local_definition.clone())).unwrap();
        assert_eq!(reply(4).unwrap()[0]["range"]["start"]["character"], edited.find("current").unwrap());
        let references = json!({
            "textDocument": {"uri": main_uri}, "position": {"line": 0, "character": edited.find("answer").unwrap()},
            "context": {"includeDeclaration": true},
        });
        client.sender.send(request(5, "textDocument/references", references.clone())).unwrap();
        client.sender.send(notify("$/cancelRequest", json!({"id": 5}))).unwrap();
        assert_eq!(reply(5).unwrap_err().code, lsp_server::ErrorCode::RequestCanceled as i32);
        client.sender.send(request(6, "textDocument/references", references)).unwrap();
        client.sender.send(request(7, "textDocument/definition", local_definition)).unwrap();
        assert_eq!(reply(7).unwrap()[0]["uri"], json!(main_uri));
        assert!(client.receiver.try_recv().is_err(), "workspace requests wait for the full index");

        release.send(()).unwrap();
        assert_eq!(reply(2).unwrap_err().code, lsp_server::ErrorCode::ContentModified as i32);
        let uses = reply(6).unwrap();
        let uses = uses.as_array().unwrap();
        assert_eq!(uses.len(), 2);
        assert!(uses.iter().any(|location| location["uri"] == json!(api_uri)));
        assert!(uses.iter().any(|location| location["uri"] == json!(main_uri)));
        client.sender.send(request(8, "workspace/symbol", json!({"query": ""}))).unwrap();
        let symbols = reply(8).unwrap();
        let names: Vec<_> = symbols.as_array().unwrap().iter().map(|symbol| symbol["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["answer", "edited"]);
        client.sender.send(request(9, "shutdown", json!(null))).unwrap();
        reply(9).unwrap();
        client.sender.send(notify("exit", json!(null))).unwrap();
        thread.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn compiler_hover_and_completion_resolve_an_instantiated_generic_without_editing_the_source() {
        let source = std::env::temp_dir().join(format!("blood-ls-hover-probe-{}", std::process::id()));
        fs::create_dir(&source).unwrap();
        let source = ValidationDirectory(source.canonicalize().unwrap());
        let main = source.0.join("main.blood");
        let text = "namespace probe;\nstruct Record { magnitude: u64 }\n\
            fn identity<T>(move value: T) -> T { value }\n\
            fn read() -> u64 {\n    let inferred = identity(move Record { magnitude: 42u64 })\n    inferred.magnitude\n}\n";
        fs::write(&main, text).unwrap();
        fs::write(source.0.join("package.blood"), "Package { name: \"probe\" }\n").unwrap();
        let compiler = source.0.join("compiler.sh");
        fs::write(&compiler, r#"#!/bin/sh
[ "$1" != lsp ] || exit 0
grep -Fq 'else { $blood_lsp_type_probe }' main.blood || exit 1
if grep -Eq '^[ ]+inferred\.$' main.blood; then exit 1; fi
cat <<'JSON'
{"diagnostics":["[check] rejected typed_hole: $blood_lsp_type_probe : probe.Record (probe.read) at main.blood:5:77 (expr 6)"]}
JSON
exit 1
"#).unwrap();
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o700)).unwrap();
        let uri = uri_of(&main).unwrap();
        let root = uri_of(&source.0).unwrap();
        let (server, client) = Connection::memory();
        let thread = std::thread::spawn(move || serve(server, Some(compiler.as_os_str())).unwrap());
        client.sender.send(request(1, "initialize", json!({"rootUri": root, "capabilities": {}}))).unwrap();
        client.receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        client.sender.send(notify("initialized", json!({}))).unwrap();
        client.sender.send(notify("textDocument/didOpen", json!({"textDocument": {
            "uri": uri, "languageId": "blood", "version": 1, "text": text,
        }}))).unwrap();
        client.sender.send(request(2, "textDocument/hover", json!({
            "textDocument": {"uri": uri}, "position": {"line": 5, "character": 6},
        }))).unwrap();
        let Message::Response(reply) = client.receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
            else { panic!("expected hover response") };
        let unfinished = text.replace("inferred.magnitude", "inferred.");
        client.sender.send(notify("textDocument/didChange", json!({
            "textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": unfinished}],
        }))).unwrap();
        client.sender.send(request(4, "textDocument/completion", json!({
            "textDocument": {"uri": uri}, "position": {"line": 5, "character": 13},
        }))).unwrap();
        let Message::Response(completions) = client.receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
            else { panic!("expected completion response") };
        client.sender.send(request(3, "shutdown", json!(null))).unwrap();
        client.receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        client.sender.send(notify("exit", json!(null))).unwrap();
        thread.join().unwrap();
        assert_eq!(reply.response_result.unwrap()["contents"]["value"], "```blood\nlet inferred: probe.Record\n```");
        let completions = completions.response_result.unwrap();
        assert_eq!(completions[0]["label"], "magnitude");
        assert_eq!(completions[0]["detail"], "u64");
        assert_eq!(fs::read_to_string(main).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn compiler_inlay_hints_batch_generic_bindings_and_follow_unsaved_edits() {
        use std::time::Duration;

        let root = std::env::temp_dir().join(format!("blood-ls-inlay-probe-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let root = ValidationDirectory(root.canonicalize().unwrap());
        let main = root.0.join("main.blood");
        let text = "struct First {}\nstruct Second {}\n\
            fn identity<T>(move value: T) -> T { value }\n\
            fn f() {\n    let first = identity(move First {})\n    let second = identity(move Second {})\n}\n";
        fs::write(&main, text).unwrap();
        fs::write(root.0.join("package.blood"), "Package { name: \"probe\" }\n").unwrap();
        let compiler = root.0.join("compiler.sh");
        fs::write(&compiler, r#"#!/bin/sh
[ "$1" != lsp ] || exit 0
grep -Fq '$blood_lsp_type_probe_0' main.blood && grep -Fq '$blood_lsp_type_probe_1' main.blood || exit 1
printf x >> "${0%/*}/probe-count"
first=probe.First
if grep -q UnsavedFirst main.blood; then first=probe.UnsavedFirst; fi
printf '{"diagnostics":["[check] rejected typed_hole: $blood_lsp_type_probe_0 : %s (probe.f) at main.blood:5:20 (expr 1)", "[check] rejected typed_hole: $blood_lsp_type_probe_1 : probe.Second\\n  move first : %s (probe.f) at main.blood:6:20 (expr 2)"]}\n' "$first" "$first"
exit 1
"#).unwrap();
        fs::set_permissions(&compiler, fs::Permissions::from_mode(0o700)).unwrap();
        let uri = uri_of(&main).unwrap();
        let (server, client) = Connection::memory();
        let thread = std::thread::spawn(move || serve(server, Some(compiler.as_os_str())).unwrap());
        let reply = |id| {
            let Message::Response(response) = client.receiver.recv_timeout(Duration::from_secs(5)).unwrap()
                else { panic!("expected a response") };
            assert_eq!(response.id, lsp_server::RequestId::from(id));
            response.response_result.unwrap()
        };
        client.sender.send(request(1, "initialize", json!({"rootUri": uri_of(&root.0), "capabilities": {}}))).unwrap();
        reply(1);
        client.sender.send(notify("initialized", json!({}))).unwrap();
        client.sender.send(notify("textDocument/didOpen", json!({"textDocument": {
            "uri": uri, "languageId": "blood", "version": 1, "text": text,
        }}))).unwrap();
        let hints = |id| {
            client.sender.send(request(id, "textDocument/inlayHint", json!({
                "textDocument": {"uri": uri}, "range": {"start": {"line": 4, "character": 0}, "end": {"line": 6, "character": 0}},
            }))).unwrap();
            reply(id).as_array().unwrap().iter().map(|hint| hint["label"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(hints(2), [": probe.First", ": probe.Second"]);
        assert_eq!(hints(3), [": probe.First", ": probe.Second"]);
        assert_eq!(fs::read_to_string(root.0.join("probe-count")).unwrap(), "x");
        client.sender.send(notify("textDocument/didChange", json!({
            "textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": text.replace("First", "UnsavedFirst")}],
        }))).unwrap();
        assert_eq!(hints(4), [": probe.UnsavedFirst", ": probe.Second"]);
        assert_eq!(fs::read_to_string(root.0.join("probe-count")).unwrap(), "xx");
        assert_eq!(fs::read_to_string(main).unwrap(), text);
        client.sender.send(request(5, "shutdown", json!(null))).unwrap();
        reply(5);
        client.sender.send(notify("exit", json!(null))).unwrap();
        thread.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn expanded_rename_is_checked_in_a_temporary_workspace() {
        let source = std::env::temp_dir().join(format!("blood-ls-rename-source-{}", std::process::id()));
        let _ = fs::remove_dir_all(&source);
        fs::create_dir(&source).unwrap();
        let source = ValidationDirectory(source.canonicalize().unwrap());
        let main = source.0.join("main.blood");
        fs::write(&main, "struct Config {}\nfn make() -> Config { Config {} }\n").unwrap();
        fs::write(source.0.join("package.blood"), "Package { name: \"rename\" }\n").unwrap();
        fs::write(source.0.join("package.lock"), "locked dependencies\n").unwrap();
        let mut workspace = Workspace::new();
        workspace.load_dir(&source.0);
        let offset = workspace.document(&main).unwrap().text.find("Config").unwrap();
        let rename = workspace.rename(&main, offset, "Settings").unwrap();

        let validator = source.0.join("validator.sh");
        fs::write(&validator, "#!/bin/sh\ngrep -q Settings \"$5/main.blood\" && grep -qx 'locked dependencies' \"$5/package.lock\"\n").unwrap();
        let mut permissions = fs::metadata(&validator).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(&validator, permissions).unwrap();
        assert!(validate_rename(&workspace, &main, &rename.edits, validator.as_os_str()).is_ok());

        fs::write(&validator, "#!/bin/sh\nexit 1\n").unwrap();
        assert!(validate_rename(&workspace, &main, &rename.edits, validator.as_os_str()).is_err());

        fs::write(&main, "struct Changed {}\n").unwrap();
        assert_eq!(
            validate_rename(&workspace, &main, &rename.edits, validator.as_os_str()),
            Err("An indexed Blood source changed on disk. Open it and retry."),
        );
    }

    /// Drives the server in memory: initialize, open two files, ask for a definition, shut down.
    #[test]
    fn answers_definition_requests_over_the_protocol() {
        let (server, client) = Connection::memory();
        let thread = std::thread::spawn(move || serve(server, None).unwrap());

        client.sender.send(request(1, "initialize", json!({ "capabilities": {} }))).unwrap();
        let Message::Response(init) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        let init = init.response_result.unwrap();
        assert_eq!(init["capabilities"]["definitionProvider"], json!(true));
        assert_eq!(init["capabilities"]["typeDefinitionProvider"], json!(true));
        assert_eq!(init["capabilities"]["implementationProvider"], json!(true));
        assert_eq!(init["capabilities"]["documentSymbolProvider"], json!(true));
        assert_eq!(init["capabilities"]["workspaceSymbolProvider"], json!(true));
        assert_eq!(init["capabilities"]["foldingRangeProvider"], json!(true));
        assert_eq!(init["capabilities"]["inlayHintProvider"], json!(true));
        assert_eq!(init["capabilities"]["signatureHelpProvider"]["triggerCharacters"], json!(["(", ","]));
        assert_eq!(init["capabilities"]["semanticTokensProvider"]["full"], json!(true));
        assert_eq!(init["capabilities"]["semanticTokensProvider"]["legend"]["tokenTypes"][0], json!("keyword"));
        client.sender.send(notify("initialized", json!({}))).unwrap();

        let native = "file:///work/native.blood";
        let main = "file:///work/main.blood";
        client.sender.send(notify("textDocument/didOpen", json!({ "textDocument": {
            "uri": native, "languageId": "blood", "version": 1,
            "text": "namespace thorn;\nfn ok(rc: i32) needs { Sys } fails { Problem } {}\n" } }))).unwrap();
        client.sender.send(notify("textDocument/didOpen", json!({ "textDocument": {
            "uri": main, "languageId": "blood", "version": 1,
            "text": "namespace thorn;\nfn main() {\n    ok(fd)?\n}\n" } }))).unwrap();

        let hinted = "file:///work/hinted.blood";
        client.sender.send(notify("textDocument/didOpen", json!({ "textDocument": {
            "uri": hinted, "languageId": "blood", "version": 1,
            "text": "struct Config {}\nfn make() -> Config {}\nfn f() { let config = make() }\n" } }))).unwrap();
        client.sender.send(request(3, "textDocument/inlayHint", json!({
            "textDocument": { "uri": hinted },
            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 3, "character": 0 } }
        }))).unwrap();
        let Message::Response(hints) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(hints.response_result.unwrap(), json!([{
            "position": { "line": 2, "character": 19 }, "label": ": Config", "kind": 1
        }]));

        client.sender.send(request(15, "textDocument/typeDefinition", json!({
            "textDocument": { "uri": hinted }, "position": { "line": 2, "character": 15 }
        }))).unwrap();
        let Message::Response(type_found) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(type_found.response_result.unwrap(), json!([{ "uri": hinted,
            "range": { "start": { "line": 0, "character": 7 }, "end": { "line": 0, "character": 13 } } }]));

        let implemented = "file:///work/implemented.blood";
        client.sender.send(notify("textDocument/didOpen", json!({ "textDocument": {
            "uri": implemented, "languageId": "blood", "version": 1,
            "text": "trait Show {}\nstruct Config {}\nimpl Show for Config {}\n" } }))).unwrap();
        client.sender.send(request(16, "textDocument/implementation", json!({
            "textDocument": { "uri": implemented }, "position": { "line": 0, "character": 7 }
        }))).unwrap();
        let Message::Response(implemented_by) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(implemented_by.response_result.unwrap(), json!([{ "uri": implemented,
            "range": { "start": { "line": 2, "character": 14 }, "end": { "line": 2, "character": 20 } } }]));

        client.sender.send(request(2, "textDocument/definition", json!({
            "textDocument": { "uri": main }, "position": { "line": 2, "character": 5 } }))).unwrap();
        let Message::Response(found) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(found.response_result.unwrap(), json!([{ "uri": native,
            "range": { "start": { "line": 1, "character": 3 }, "end": { "line": 1, "character": 5 } } }]));

        client.sender.send(request(14, "textDocument/signatureHelp", json!({
            "textDocument": { "uri": main }, "position": { "line": 2, "character": 8 }
        }))).unwrap();
        let Message::Response(help) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        let help = help.response_result.unwrap();
        assert_eq!(help["activeParameter"], 0);
        assert_eq!(help["signatures"][0]["label"], "fn ok(rc: i32) needs { Sys } fails { Problem }");
        assert_eq!(help["signatures"][0]["parameters"][0]["label"], "rc: i32");

        client.sender.send(request(4, "textDocument/references", json!({
            "textDocument": { "uri": native }, "position": { "line": 1, "character": 3 },
            "context": { "includeDeclaration": false } }))).unwrap();
        let Message::Response(uses) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(uses.response_result.unwrap(), json!([{ "uri": main,
            "range": { "start": { "line": 2, "character": 4 }, "end": { "line": 2, "character": 6 } } }]));

        client.sender.send(request(5, "textDocument/documentHighlight", json!({
            "textDocument": { "uri": native }, "position": { "line": 1, "character": 7 } }))).unwrap();
        let Message::Response(marks) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(marks.response_result.unwrap(), json!([
            { "range": { "start": { "line": 1, "character": 6 }, "end": { "line": 1, "character": 8 } }, "kind": 3 }]));

        client.sender.send(notify("textDocument/didChange", json!({
            "textDocument": { "uri": main, "version": 2 },
            "contentChanges": [{ "text": "namespace thorn;\nfn main() {\n    o\n}\n" }] }))).unwrap();
        client.sender.send(request(6, "textDocument/completion", json!({
            "textDocument": { "uri": main }, "position": { "line": 2, "character": 5 } }))).unwrap();
        let Message::Response(suggestions) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        let items = suggestions.response_result.unwrap();
        let ok = items.as_array().unwrap().iter().find(|i| i["label"] == "ok").expect("ok is suggested");
        assert_eq!(ok["kind"], json!(3));
        assert_eq!(ok["detail"], json!("fn ok(rc: i32) needs { Sys } fails { Problem }"));

        client.sender.send(request(7, "textDocument/hover", json!({
            "textDocument": { "uri": native }, "position": { "line": 1, "character": 4 } }))).unwrap();
        let Message::Response(shown) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(shown.response_result.unwrap()["contents"], json!({
            "kind": "markdown", "value": "```blood\nfn ok(rc: i32) needs { Sys } fails { Problem };\n```" }));

        client.sender.send(request(8, "textDocument/semanticTokens/full", json!({
            "textDocument": { "uri": native } }))).unwrap();
        let Message::Response(colors) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        let data = colors.response_result.unwrap()["data"].clone();
        // `namespace` at line 0, column 0, 9 long, type 0 (keyword), no modifiers; then `thorn`.
        assert_eq!(data.as_array().unwrap()[..5], json!([0, 0, 9, 0, 0]).as_array().unwrap()[..]);

        client.sender.send(request(9, "textDocument/documentSymbol", json!({
            "textDocument": { "uri": native }
        }))).unwrap();
        let Message::Response(symbols) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(symbols.response_result.unwrap(), json!([{
            "name": "ok", "kind": 12, "containerName": "thorn", "location": { "uri": native,
            "range": { "start": { "line": 1, "character": 3 }, "end": { "line": 1, "character": 5 } }
        } }]));

        client.sender.send(request(10, "workspace/symbol", json!({ "query": "  THORN.MA " }))).unwrap();
        let Message::Response(symbols) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        let symbols = symbols.response_result.unwrap();
        assert_eq!(symbols.as_array().unwrap().len(), 1);
        assert_eq!(symbols[0]["name"], "main");
        assert_eq!(symbols[0]["location"]["uri"], main);

        client.sender.send(request(11, "textDocument/foldingRange", json!({
            "textDocument": { "uri": main }
        }))).unwrap();
        let Message::Response(folds) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(folds.response_result.unwrap(), json!([{ "startLine": 1, "endLine": 3 }]));

        let unsaved = std::env::temp_dir().join(format!("blood-lsp-unsaved-{}.blood", std::process::id()));
        assert!(!unsaved.exists());
        let unsaved = uri_of(&unsaved).unwrap();
        client.sender.send(notify("textDocument/didOpen", json!({ "textDocument": {
            "uri": unsaved, "languageId": "blood", "version": 1, "text": "fn unsaved_only() {}\n"
        } }))).unwrap();
        client.sender.send(request(12, "workspace/symbol", json!({ "query": "unsaved_only" }))).unwrap();
        let Message::Response(symbols) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(symbols.response_result.unwrap()[0]["name"], "unsaved_only");
        client.sender.send(notify("textDocument/didClose", json!({ "textDocument": { "uri": unsaved } }))).unwrap();
        client.sender.send(request(13, "workspace/symbol", json!({ "query": "unsaved_only" }))).unwrap();
        let Message::Response(symbols) = client.receiver.recv().unwrap() else { panic!("expected a response") };
        assert_eq!(symbols.response_result.unwrap(), json!([]));

        client.sender.send(request(3, "shutdown", json!(null))).unwrap();
        client.receiver.recv().unwrap();
        client.sender.send(notify("exit", json!(null))).unwrap();
        thread.join().unwrap();
    }
}
