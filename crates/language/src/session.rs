//! A server that finished introducing itself, and the files it knows.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use futures::channel::mpsc;
use lsp_types::notification::{
    DidChangeTextDocument, DidChangeWatchedFiles, DidCloseTextDocument, DidOpenTextDocument,
    Initialized,
};
use lsp_types::request::{
    Completion, DocumentDiagnosticRequest, GotoDefinition, HoverRequest, Request as _,
    ResolveCompletionItem, SignatureHelpRequest,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionParams, CompletionResponse,
    DidChangeTextDocumentParams, DidChangeWatchedFilesParams, DidCloseTextDocumentParams,
    DidOpenTextDocumentParams, DocumentDiagnosticReportResult, FileChangeType, FileEvent,
    GotoDefinitionParams, GotoDefinitionResponse, Hover, HoverParams, InitializedParams, Position,
    SignatureHelp, SignatureHelpContext, SignatureHelpParams, TextDocumentContentChangeEvent,
    TextDocumentIdentifier, TextDocumentItem, TextDocumentPositionParams, Uri,
    VersionedTextDocumentIdentifier,
};
use programs::Invocation;
use serde_json::{Value, json};

use crate::kind::{self, Language};
use crate::place;
use crate::server::{Error, Event, Host, Reply, Server};
use crate::text::{self, Encoding};

/// A bigger file would cost its size several times over, here and in the server.
pub const MAX_TEXT: usize = 4 * 1024 * 1024;

/// What the server says it can do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Abilities {
    encoding: Encoding,
    /// Takes only the part of a text that changed.
    incremental: bool,
    /// Tells the problems of a file when asked.
    problems: bool,
    completion: bool,
    resolves: bool,
    completion_triggers: Vec<String>,
    hover: bool,
    definition: bool,
    signature: bool,
    signature_triggers: Vec<String>,
}

impl Abilities {
    fn of(capabilities: &Value) -> Self {
        let on = |name: &str| !matches!(capabilities[name], Value::Null | Value::Bool(false));
        let texts = |list: &Value| -> Vec<String> {
            let list = list.as_array().into_iter().flatten();
            list.filter_map(|text| Some(text.as_str()?.into()))
                .collect()
        };
        let sync = &capabilities["textDocumentSync"];
        let sync = if sync.is_object() {
            &sync["change"]
        } else {
            sync
        };
        let completion = &capabilities["completionProvider"];
        let signature = &capabilities["signatureHelpProvider"];
        let mut signature_triggers = texts(&signature["triggerCharacters"]);
        signature_triggers.extend(texts(&signature["retriggerCharacters"]));
        Self {
            encoding: match capabilities["positionEncoding"].as_str() {
                Some("utf-8") => Encoding::Utf8,
                _ => Encoding::Utf16,
            },
            incremental: *sync == 2,
            problems: on("diagnosticProvider"),
            completion: on("completionProvider"),
            resolves: completion["resolveProvider"] == true,
            completion_triggers: texts(&completion["triggerCharacters"]),
            hover: on("hoverProvider"),
            definition: on("definitionProvider"),
            signature: on("signatureHelpProvider"),
            signature_triggers,
        }
    }
}

struct Open {
    uri: Uri,
    /// The text the server has.
    text: String,
}

/// A server on its way up.
pub struct Starting {
    server: Server,
    answer: Reply<Value>,
}

impl Starting {
    /// Starts the server of `language` for the project in `root`.
    pub fn new(
        language: Language,
        program: &Invocation,
        root: &Path,
    ) -> io::Result<(Self, mpsc::UnboundedReceiver<Event>)> {
        let uri = place::to_uri(root).ok_or(io::ErrorKind::InvalidInput)?;
        let name = root.file_name().unwrap_or(root.as_os_str());
        let folders = json!([{ "uri": uri, "name": name.to_string_lossy() }]);
        let host = Host {
            settings: language.settings(),
            folders: folders.clone(),
        };
        let (server, events) = Server::start(program, language.hidden(root), host)?;
        Ok((Self::introduce(server, &uri, &folders), events))
    }

    fn introduce(server: Server, root: &Uri, folders: &Value) -> Self {
        let markup = json!(["markdown", "plaintext"]);
        let answer = server.ask(
            "initialize",
            &json!({
                "processId": std::process::id(),
                "clientInfo": { "name": "revesso", "version": env!("CARGO_PKG_VERSION") },
                "rootUri": root,
                "workspaceFolders": folders,
                "capabilities": {
                    "general": { "positionEncodings": ["utf-8", "utf-16"] },
                    "workspace": {
                        "configuration": true,
                        "workspaceFolders": true,
                        "didChangeWatchedFiles": {
                            "dynamicRegistration": true,
                            "relativePatternSupport": true,
                        },
                        "diagnostics": { "refreshSupport": true },
                    },
                    "textDocument": {
                        "synchronization": {},
                        "diagnostic": {},
                        "publishDiagnostics": {
                            "relatedInformation": true,
                            "versionSupport": true,
                        },
                        "completion": {
                            "contextSupport": true,
                            "completionItem": {
                                "snippetSupport": true,
                                "insertReplaceSupport": true,
                                "documentationFormat": markup,
                                "deprecatedSupport": true,
                                "labelDetailsSupport": true,
                                "resolveSupport": {
                                    "properties": [
                                        "documentation",
                                        "detail",
                                        "additionalTextEdits",
                                    ],
                                },
                            },
                        },
                        "hover": { "contentFormat": markup },
                        "definition": { "linkSupport": true },
                        "signatureHelp": {
                            "contextSupport": true,
                            "signatureInformation": {
                                "documentationFormat": markup,
                                "activeParameterSupport": true,
                                "parameterInformation": { "labelOffsetSupport": false },
                            },
                        },
                    },
                    "window": { "workDoneProgress": false },
                },
            }),
        );
        Self { server, answer }
    }

    /// Waits for the server to say what it can do.
    pub async fn finish(self) -> Result<Session, Error> {
        let result = self.answer.await?;
        self.server.notify::<Initialized>(InitializedParams {});
        Ok(Session {
            version: version(&result),
            abilities: Abilities::of(&result["capabilities"]),
            server: self.server,
            open: HashMap::new(),
            edits: 0,
        })
    }
}

/// The number alone. Some servers add when and from what they were built.
fn version(result: &Value) -> Option<String> {
    let version = result["serverInfo"]["version"].as_str()?;
    Some(version.split_whitespace().next()?.into())
}

pub struct Session {
    server: Server,
    abilities: Abilities,
    version: Option<String>,
    open: HashMap<PathBuf, Open>,
    /// The version of the last text sent. It only grows, even for a file opened again.
    edits: i32,
}

impl Session {
    /// The version of the server.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn encoding(&self) -> Encoding {
        self.abilities.encoding
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.open.contains_key(path)
    }

    /// Gives the server the present `text` of a file, all of it or only what changed.
    pub fn update(&mut self, path: &Path, text: String) {
        let text = text::for_server(text);
        let Some(open) = self.open.get_mut(path) else {
            let Some(uri) = place::to_uri(path) else {
                return;
            };
            self.edits += 1;
            self.server
                .notify::<DidOpenTextDocument>(DidOpenTextDocumentParams {
                    text_document: TextDocumentItem {
                        uri: uri.clone(),
                        language_id: kind::id(path).into(),
                        version: self.edits,
                        text: text.clone(),
                    },
                });
            self.open.insert(path.into(), Open { uri, text });
            return;
        };
        let Some(mut change) = text::change(&open.text, &text, self.abilities.encoding) else {
            return;
        };
        if !self.abilities.incremental {
            change = TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: text.clone(),
            };
        }
        open.text = text;
        self.edits += 1;
        self.server
            .notify::<DidChangeTextDocument>(DidChangeTextDocumentParams {
                text_document: VersionedTextDocumentIdentifier {
                    uri: open.uri.clone(),
                    version: self.edits,
                },
                content_changes: vec![change],
            });
    }

    pub fn close(&mut self, path: &Path) {
        if let Some(open) = self.open.remove(path) {
            let text_document = TextDocumentIdentifier { uri: open.uri };
            let params = DidCloseTextDocumentParams { text_document };
            self.server.notify::<DidCloseTextDocument>(params);
        }
    }

    /// Closes the files that `keep` does not want.
    pub fn close_others(&mut self, keep: impl Fn(&Path) -> bool) {
        let others = self.open.keys().filter(|path| !keep(path));
        for path in others.cloned().collect::<Vec<_>>() {
            self.close(&path);
        }
    }

    /// Passes on that files changed on disk. Resolves to whether the server cares about any.
    /// It looks at every one of them, so it belongs away from the interface.
    pub fn changed_on_disk(
        &self,
        paths: HashSet<PathBuf>,
    ) -> impl Future<Output = bool> + Send + use<> {
        let outlet = self.server.outlet();
        async move {
            let mut changes = Vec::new();
            for path in outlet.watched(paths.iter()) {
                let Some(uri) = place::to_uri(path) else {
                    continue;
                };
                // Nobody knows whether a file that is there is new, and a server that takes a
                // new one for a changed one never looks at it. Both hold for a file written
                // again.
                let kinds: &[_] = match path.exists() {
                    true => &[FileChangeType::CREATED, FileChangeType::CHANGED],
                    false => &[FileChangeType::DELETED],
                };
                changes.extend(kinds.iter().map(|typ| FileEvent::new(uri.clone(), *typ)));
            }
            if changes.is_empty() {
                return false;
            }
            outlet.notify::<DidChangeWatchedFiles>(DidChangeWatchedFilesParams { changes });
            true
        }
    }

    fn at(&self, path: &Path, position: Position) -> Option<TextDocumentPositionParams> {
        Some(TextDocumentPositionParams {
            text_document: self.document(path)?,
            position,
        })
    }

    fn document(&self, path: &Path) -> Option<TextDocumentIdentifier> {
        let uri = self.open.get(path)?.uri.clone();
        Some(TextDocumentIdentifier { uri })
    }

    /// Whether the problems of `path` come only when asked for.
    pub fn is_asked_about(&self, path: &Path) -> bool {
        self.abilities.problems && self.is_open(path)
    }

    /// Asks for the problems of an open file. `None` when the server tells them by itself.
    pub fn problems(&self, path: &Path) -> Option<Reply<DocumentDiagnosticReportResult>> {
        // The type of `lsp_types` writes null for what is not there, which TypeScript refuses.
        let params = json!({ "textDocument": self.document(path)? });
        let asks = self.abilities.problems;
        asks.then(|| self.server.ask(DocumentDiagnosticRequest::METHOD, &params))
    }

    /// Whether typing `text` should bring suggestions.
    pub fn suggests_after(&self, text: &str) -> bool {
        let triggers = &self.abilities.completion_triggers;
        self.abilities.completion && triggers.iter().any(|trigger| text.ends_with(trigger))
    }

    pub fn suggestions(
        &self,
        path: &Path,
        position: Position,
        context: CompletionContext,
    ) -> Option<Reply<Option<CompletionResponse>>> {
        let params = CompletionParams {
            text_document_position: self.at(path, position)?,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
            context: Some(context),
        };
        let can = self.abilities.completion;
        can.then(|| self.server.request::<Completion>(params))
    }

    /// Whether a suggestion only shows all it does once it is asked about.
    pub fn resolves(&self) -> bool {
        self.abilities.resolves
    }

    pub fn resolve(&self, item: CompletionItem) -> Reply<CompletionItem> {
        self.server.request::<ResolveCompletionItem>(item)
    }

    pub fn hover(&self, path: &Path, position: Position) -> Option<Reply<Option<Hover>>> {
        let params = HoverParams {
            text_document_position_params: self.at(path, position)?,
            work_done_progress_params: Default::default(),
        };
        let can = self.abilities.hover;
        can.then(|| self.server.request::<HoverRequest>(params))
    }

    pub fn definition(
        &self,
        path: &Path,
        position: Position,
    ) -> Option<Reply<Option<GotoDefinitionResponse>>> {
        let params = GotoDefinitionParams {
            text_document_position_params: self.at(path, position)?,
            work_done_progress_params: Default::default(),
            partial_result_params: Default::default(),
        };
        let can = self.abilities.definition;
        can.then(|| self.server.request::<GotoDefinition>(params))
    }

    /// Whether typing `text` should show the parameters of a call.
    pub fn signs_after(&self, text: &str) -> bool {
        let triggers = &self.abilities.signature_triggers;
        self.abilities.signature && triggers.iter().any(|trigger| text.ends_with(trigger))
    }

    pub fn signature(
        &self,
        path: &Path,
        position: Position,
        context: SignatureHelpContext,
    ) -> Option<Reply<Option<SignatureHelp>>> {
        let params = SignatureHelpParams {
            context: Some(context),
            text_document_position_params: self.at(path, position)?,
            work_done_progress_params: Default::default(),
        };
        let can = self.abilities.signature;
        can.then(|| self.server.request::<SignatureHelpRequest>(params))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::server::tests::Fake;

    fn session(capabilities: Value) -> (Session, mpsc::UnboundedReceiver<Event>, Fake) {
        let (server, events, mut fake) = Fake::new();
        let root = place::to_uri(Path::new("C:\\p")).unwrap();
        let starting = Starting::introduce(server, &root, &json!([]));
        let hello = fake.read().unwrap();
        assert_eq!(hello["method"], "initialize");
        let info = json!({ "name": "falso", "version": "1.2.3 (0942e1bcb 2026-12-17)" });
        fake.answer(
            &hello,
            json!({ "capabilities": capabilities, "serverInfo": info }),
        );
        let session = block_on(starting.finish()).ok().unwrap();
        assert_eq!(fake.read().unwrap()["method"], "initialized");
        assert_eq!(session.version(), Some("1.2.3"));
        (session, events, fake)
    }

    #[test]
    fn the_server_always_has_the_present_text() {
        let (mut session, _events, mut fake) = session(json!({
            "textDocumentSync": { "openClose": true, "change": 2 },
            "positionEncoding": "utf-8",
        }));
        let path = Path::new("C:\\p\\a.tsx");
        session.update(path, "const é = 1;".into());
        session.update(path, "const é = 1;".into());
        session.update(path, "const é = 12;".into());
        session.close(path);
        session.update(path, "novo".into());

        let opened = fake.read().unwrap()["params"]["textDocument"].clone();
        assert_eq!(opened["languageId"], "typescriptreact");
        assert_eq!(opened["text"], "const é = 1;");
        let changed = fake.read().unwrap();
        assert_eq!(changed["method"], "textDocument/didChange");
        let change = &changed["params"]["contentChanges"][0];
        assert_eq!(change["text"], "2");
        assert_eq!(
            change["range"]["start"],
            json!({ "line": 0, "character": 12 })
        );
        assert_eq!(fake.read().unwrap()["method"], "textDocument/didClose");
        let again = fake.read().unwrap();
        assert_eq!(again["method"], "textDocument/didOpen");
        let versions = [
            &opened["version"],
            &changed["params"]["textDocument"]["version"],
            &again["params"]["textDocument"]["version"],
        ];
        assert!(versions.is_sorted_by_key(|version| version.as_i64()));
    }

    #[test]
    fn a_server_that_wants_whole_texts_gets_them() {
        let (mut session, _events, mut fake) = session(json!({ "textDocumentSync": 1 }));
        let path = Path::new("C:\\p\\a.py");
        session.update(path, "a = 1".into());
        session.update(path, "a = 2".into());
        fake.read().unwrap();
        let change = fake.read().unwrap()["params"]["contentChanges"][0].clone();
        assert_eq!(change, json!({ "text": "a = 2" }));
        // It offered nothing else, so it is asked for nothing else.
        assert!(session.hover(path, Position::default()).is_none());
        assert!(session.problems(path).is_none());
        assert!(!session.suggests_after("."));
    }

    #[test]
    fn tells_what_happened_on_disk() {
        let (session, _events, mut fake) = session(json!({}));
        let folder = tempfile::tempdir().unwrap();
        let here = folder.path().join("a.py");
        std::fs::write(&here, "").unwrap();
        let paths = HashSet::from([
            here,
            folder.path().join("b.py"),
            folder.path().join("c.txt"),
        ]);
        assert!(!block_on(session.changed_on_disk(paths.clone())));
        fake.write(
            json!({ "id": 1, "method": "client/registerCapability", "params": {
            "registrations": [{ "id": "a", "method": "workspace/didChangeWatchedFiles",
                "registerOptions": { "watchers": [{ "globPattern": "**/*.py" }] } }],
        } }),
        );
        fake.read().unwrap();
        assert!(block_on(session.changed_on_disk(paths)));
        let told = fake.read().unwrap()["params"]["changes"].clone();
        let mut told: Vec<_> = told
            .as_array()
            .unwrap()
            .iter()
            .map(|change| {
                let file = change["uri"].as_str().unwrap().rsplit('/').next().unwrap();
                (file.to_string(), change["type"].as_i64().unwrap())
            })
            .collect();
        told.sort();
        let expected = [("a.py", 1), ("a.py", 2), ("b.py", 3)];
        assert_eq!(told, expected.map(|(file, kind)| (file.to_string(), kind)));
    }

    #[test]
    fn reads_abilities_in_all_their_shapes() {
        let abilities = Abilities::of(&json!({
            "textDocumentSync": 2,
            "hoverProvider": true,
            "definitionProvider": { "workDoneProgress": false },
            "diagnosticProvider": { "interFileDependencies": true },
            "completionProvider": { "triggerCharacters": [".", "\""], "resolveProvider": true },
            "signatureHelpProvider": {
                "triggerCharacters": ["("], "retriggerCharacters": [")"],
            },
        }));
        assert_eq!(
            abilities,
            Abilities {
                encoding: Encoding::Utf16,
                incremental: true,
                problems: true,
                completion: true,
                resolves: true,
                completion_triggers: vec![".".into(), "\"".into()],
                hover: true,
                definition: true,
                signature: true,
                signature_triggers: vec!["(".into(), ")".into()],
            }
        );
        let none = Abilities::of(&json!({ "hoverProvider": false }));
        assert_eq!(none, Abilities::default());
    }
}
