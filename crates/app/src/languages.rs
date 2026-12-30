//! Keeps the language servers of the open folder, and what they say about its files.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures::future::{Either, select};
use futures::{StreamExt, pin_mut};
use gpui_kit::component::input::{EditorState, InputEdit, InputEditsEvent, Rope, RopeExt};
use gpui_kit::*;
use language::{Encoding, Error, Event, Found, Language, MAX_TEXT, Session, Starting};
use lsp_types::{
    CompletionItem, Diagnostic, DiagnosticSeverity, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, NumberOrString, Position, TextEdit,
};

use crate::assist::Assist;

/// A pause this long means the user stopped typing for now.
const PAUSE: Duration = Duration::from_millis(250);
/// How long a server nobody needs stays around.
const REST: Duration = Duration::from_secs(120);
const START: Duration = Duration::from_secs(60);
/// A server that keeps falling is left alone after this many times in [`FALLS_WITHIN`].
const MAX_FALLS: usize = 4;
const FALLS_WITHIN: Duration = Duration::from_secs(180);
/// Files of an agent looked at without being open.
const MAX_CHANGED: usize = 100;
/// Letters kept of one message. Some are as long as a type can be.
const MAX_MESSAGE: usize = 2000;
/// Problems kept for one file.
const MAX_PROBLEMS: usize = 500;

/// Asks to show a place in a file, in the columns of a server.
pub struct Jump {
    pub path: PathBuf,
    pub position: Position,
    pub encoding: Encoding,
}

pub enum LanguagesEvent {
    Jump(Jump),
    /// Something a server wants the user to read.
    Message(String),
}

/// Something wrong in a file, or worth knowing.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Where in the text, in bytes.
    pub range: Range<usize>,
    /// Where it starts, as the editor counts.
    pub start: Position,
    pub severity: DiagnosticSeverity,
    pub message: SharedString,
    /// What the server calls it, such as `ts2322`.
    pub code: Option<SharedString>,
    /// The two together, as the editor's Markdown wants them.
    shown: String,
    tags: Option<Vec<lsp_types::DiagnosticTag>>,
}

/// A change of the text, in bytes.
type Edit = (usize, usize, usize);

/// A file open in an editor.
struct File {
    key: Key,
    editor: WeakEntity<EditorState>,
    text: Rope,
    /// The text after the last edit that was told, which may be behind `text`.
    told: Rope,
    /// The text the server has, and what happened to it since. `None` until it gets one here.
    sent: Option<Rope>,
    since: Vec<Edit>,
    /// The suggestions on screen, as the server gave them.
    shown: Vec<CompletionItem>,
    imports: Vec<Import>,
    _edits: Subscription,
}

/// The import of an accepted suggestion, on its way from the server.
struct Import {
    id: usize,
    /// The text its places count from, and what happened to it since.
    base: Rope,
    since: Vec<Edit>,
    /// Where the suggestion is. Without it, the import is for nothing.
    word: Range<usize>,
    _task: Task<()>,
}

/// One server for each language and project.
type Key = (Language, PathBuf);

enum State {
    Starting,
    Ready {
        session: Box<Session>,
        /// The version the project itself asks for, when it is another one.
        project: Option<String>,
    },
    Missing,
    Old(String),
    Failed(SharedString),
}

struct Running {
    state: State,
    falls: Vec<Instant>,
    /// It said what it thinks of every file it was given.
    checked: bool,
    /// Files that changed on disk and it does not know about yet.
    news: HashSet<PathBuf>,
    _news: Option<Task<()>>,
    _life: Task<()>,
    _pull: Task<()>,
    _rest: Task<()>,
}

/// What to say about the language of a file.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// On its way up, or still reading.
    Starting,
    /// The version of the server, and the one of the project when it differs.
    Ready(Option<String>, Option<String>),
    Missing,
    Old(String),
    Failed(SharedString),
}

pub struct Languages {
    folder: PathBuf,
    files: HashMap<PathBuf, File>,
    servers: HashMap<Key, Running>,
    /// What is wrong in each file, and which server says so.
    problems: BTreeMap<PathBuf, (Key, Vec<Problem>)>,
    /// Files an agent changed and nobody decided on yet, and the server of each.
    changed: BTreeMap<PathBuf, Key>,
    /// How many of those are too many to look at.
    left_out: usize,
    /// The file on screen, which is looked at first.
    active: Option<PathBuf>,
    last_message: String,
    last_import: usize,
    _installs: HashMap<Language, Task<()>>,
}

impl EventEmitter<LanguagesEvent> for Languages {}

impl Languages {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            files: HashMap::new(),
            servers: HashMap::new(),
            problems: BTreeMap::new(),
            changed: BTreeMap::new(),
            left_out: 0,
            active: None,
            last_message: String::new(),
            last_import: 0,
            _installs: HashMap::new(),
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Every known problem worth a line in a list, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&Path, Vec<&Problem>)> {
        self.problems.iter().filter_map(|(path, (_, problems))| {
            let serious: Vec<_> = problems
                .iter()
                .filter(|problem| problem.is_serious())
                .collect();
            (!serious.is_empty()).then_some((path.as_path(), serious))
        })
    }

    /// How many errors and warnings there are.
    pub fn count(&self) -> (usize, usize) {
        let all = self.problems.values().flat_map(|(_, problems)| problems);
        all.fold((0, 0), |(errors, warnings), problem| {
            match problem.severity {
                DiagnosticSeverity::ERROR => (errors + 1, warnings),
                DiagnosticSeverity::WARNING => (errors, warnings + 1),
                _ => (errors, warnings),
            }
        })
    }

    /// How many errors `path` has.
    pub fn errors(&self, path: &Path) -> usize {
        let problems = self.problems.get(path).into_iter();
        problems
            .flat_map(|(_, problems)| problems)
            .filter(|problem| problem.severity == DiagnosticSeverity::ERROR)
            .count()
    }

    /// What to say about the server of an open file. `None` for a language without one.
    pub fn status(&self, path: &Path) -> Option<(Language, Status)> {
        let key = &self.files.get(path)?.key;
        Some((key.0, self.status_of(key)?))
    }

    /// The languages in use whose files were not all looked at, and why.
    pub fn unchecked(&self) -> Vec<(Language, Status)> {
        let opened = self.files.values().map(|file| &file.key);
        let mut unchecked: Vec<(Language, Status)> = Vec::new();
        for key in opened.chain(self.changed.values()) {
            let done = self.servers.get(key).is_some_and(|server| server.checked);
            if done || unchecked.iter().any(|(language, _)| *language == key.0) {
                continue;
            }
            if let Some(status) = self.status_of(key) {
                unchecked.push((key.0, status));
            }
        }
        unchecked
    }

    /// How many changed files nobody looked at, because there are too many.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    fn status_of(&self, key: &Key) -> Option<Status> {
        Some(match &self.servers.get(key)?.state {
            State::Starting => Status::Starting,
            State::Ready { session, project } => {
                Status::Ready(session.version().map(str::to_string), project.clone())
            }
            State::Missing => Status::Missing,
            State::Old(version) => Status::Old(version.clone()),
            State::Failed(error) => Status::Failed(error.clone()),
        })
    }

    /// The server a file belongs to. A file from outside, such as one of a library, goes with a
    /// server that is already there.
    fn key(&self, path: &Path) -> Option<Key> {
        let language = Language::of(path)?;
        if path.starts_with(&self.folder) {
            return Some((language, language.root(path, &self.folder)));
        }
        let mut keys = self.servers.keys();
        keys.find(|(known, _)| *known == language).cloned()
    }

    /// Follows a file that was opened in `editor`.
    pub fn open(
        &mut self,
        path: &Path,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What the servers of another folder said, if it was open then.
        editor.update(cx, |editor, _| {
            if let Some(set) = editor.diagnostics_mut() {
                set.clear();
            }
        });
        let text = editor.read(cx).text().clone();
        let Some(key) = self.key(path).filter(|_| text.len() <= MAX_TEXT) else {
            return;
        };
        let followed = path.to_path_buf();
        let _edits = cx.subscribe_in(
            editor,
            window,
            move |this, _, event: &InputEditsEvent, window, cx| {
                this.edited(&followed, event.edits(), window, cx);
            },
        );
        let assist = Assist::new(cx.weak_entity(), path.into(), editor.downgrade());
        editor.update(cx, |editor, cx| assist.install(editor, cx));
        self.files.insert(
            path.into(),
            File {
                key: key.clone(),
                editor: editor.downgrade(),
                told: text.clone(),
                text,
                sent: None,
                since: Vec::new(),
                shown: Vec::new(),
                imports: Vec::new(),
                _edits,
            },
        );
        self.need(&key, cx);
        self.rest(&key, cx);
        self.mark(path, cx);
        self.pull(&key, Duration::ZERO, cx);
        cx.notify();
    }

    pub fn close(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(file) = self.files.remove(path) else {
            return;
        };
        if let Some(session) = self.session(&file.key) {
            session.close(path);
        }
        if !self.changed.contains_key(path) {
            self.problems.remove(path);
        }
        self.rest(&file.key, cx);
        // Others may have counted on a text that was not saved.
        self.pull(&file.key, Duration::ZERO, cx);
        cx.notify();
    }

    pub fn activate(&mut self, path: Option<&Path>) {
        self.active = path.map(Path::to_path_buf);
    }

    /// The editor of `path` got another text from the disk.
    pub fn reloaded(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(file) = self.files.get_mut(path) else {
            return;
        };
        let Some(editor) = file.editor.upgrade() else {
            return;
        };
        file.text = editor.read(cx).text().clone();
        file.told = file.text.clone();
        // Nobody told what changed, so nothing can be placed in the new text.
        file.imports.clear();
        file.shown.clear();
        file.since.clear();
        let key = file.key.clone();
        self.flush(path);
        self.pull(&key, Duration::ZERO, cx);
    }

    /// Files changed on disk, by anyone. Call it after the open ones were reloaded.
    pub fn changed_on_disk(&mut self, paths: &HashSet<PathBuf>, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.servers.keys().cloned().collect();
        for key in keys {
            let Some(server) = self.servers.get_mut(&key) else {
                continue;
            };
            if !matches!(server.state, State::Ready { .. }) {
                continue;
            }
            server.news.extend(paths.iter().cloned());
            if server._news.is_none() {
                let told = key.clone();
                server._news = Some(cx.spawn(async move |this, cx| {
                    Self::tell_news(&this, &told, cx).await;
                }));
            }
        }
    }

    /// Tells a server what changed on disk, one burst after the other. An installation changes
    /// thousands of files, so looking at them is no work for the interface.
    async fn tell_news(this: &WeakEntity<Self>, key: &Key, cx: &mut AsyncApp) {
        loop {
            let next = this.update(cx, |this, _| {
                let server = this.servers.get_mut(key)?;
                let paths = std::mem::take(&mut server.news);
                let State::Ready { session, .. } = &server.state else {
                    return None;
                };
                if paths.is_empty() {
                    return None;
                }
                let changed = this.changed.iter();
                let mut looks = changed.filter(|(_, other)| *other == key);
                let looks = looks.any(|(path, _)| paths.contains(path));
                Some((session.changed_on_disk(paths), looks))
            });
            let Ok(Some((told, looks))) = next else {
                break;
            };
            if cx.background_spawn(told).await || looks {
                let _ = this.update(cx, |this, cx| this.pull(key, PAUSE, cx));
            }
        }
        let _ = this.update(cx, |this, _| {
            if let Some(server) = this.servers.get_mut(key) {
                server._news = None;
            }
        });
    }

    /// Looks at the files an agent changed too, until someone decided on them.
    pub fn follow_changes(&mut self, changed: BTreeSet<PathBuf>, cx: &mut Context<Self>) {
        let known = self.changed.keys();
        if known.eq(changed.iter().take(MAX_CHANGED))
            && self.left_out == changed.len().saturating_sub(MAX_CHANGED)
        {
            return;
        }
        self.left_out = changed.len().saturating_sub(MAX_CHANGED);
        let changed: BTreeMap<_, _> = changed
            .into_iter()
            .take(MAX_CHANGED)
            .filter_map(|path| {
                let key = self.key(&path)?;
                Some((path, key))
            })
            .collect();
        let before = std::mem::replace(&mut self.changed, changed);
        for path in before.keys() {
            if !self.files.contains_key(path) && !self.changed.contains_key(path) {
                self.problems.remove(path);
            }
        }
        let needed: HashSet<_> = self.changed.values().cloned().collect();
        for key in &needed {
            self.need(key, cx);
        }
        // The servers of the old ones have files to close, too.
        for key in needed
            .into_iter()
            .chain(before.into_values())
            .collect::<HashSet<_>>()
        {
            if let Some(server) = self.servers.get_mut(&key) {
                server.checked = false;
            }
            self.rest(&key, cx);
            self.pull(&key, Duration::ZERO, cx);
        }
        cx.notify();
    }

    fn session(&mut self, key: &Key) -> Option<&mut Session> {
        match &mut self.servers.get_mut(key)?.state {
            State::Ready { session, .. } => Some(session),
            _ => None,
        }
    }

    pub fn encoding(&self, path: &Path) -> Encoding {
        let state = self
            .files
            .get(path)
            .and_then(|file| self.servers.get(&file.key))
            .map(|server| &server.state);
        match state {
            Some(State::Ready { session, .. }) => session.encoding(),
            _ => Encoding::default(),
        }
    }

    /// Whether `text` is still what the file has.
    pub fn is_current(&self, path: &Path, text: &Rope) -> bool {
        self.files.get(path).is_some_and(|file| file.text == *text)
    }

    /// The session of an open file, once the server has the present `text`.
    pub fn synced(&mut self, path: &Path, text: &Rope) -> Option<&Session> {
        self.files.get_mut(path)?.text = text.clone();
        self.flush(path)
    }

    /// The session of an open file as it is, for a question that does not need the text.
    pub fn ready(&self, path: &Path) -> Option<&Session> {
        match &self.servers.get(&self.files.get(path)?.key)?.state {
            State::Ready { session, .. } => Some(session),
            _ => None,
        }
    }

    fn flush(&mut self, path: &Path) -> Option<&Session> {
        let file = self.files.get_mut(path)?;
        let State::Ready { session, .. } = &mut self.servers.get_mut(&file.key)?.state else {
            return None;
        };
        if !session.is_open(path) || file.sent.as_ref() != Some(&file.text) {
            session.update(path, file.text.to_string());
            file.sent = Some(file.text.clone());
            file.since.clear();
        }
        Some(session)
    }

    /// Starts the server of `key` unless it is there.
    fn need(&mut self, key: &Key, cx: &mut Context<Self>) {
        let falls = match self.servers.get_mut(key) {
            Some(server) => match server.state {
                State::Starting | State::Ready { .. } | State::Failed(_) => return,
                // Someone may have installed it since.
                State::Missing | State::Old(_) => std::mem::take(&mut server.falls),
            },
            None => Vec::new(),
        };
        self.start(key, falls, Duration::ZERO, cx);
    }

    fn start(&mut self, key: &Key, falls: Vec<Instant>, delay: Duration, cx: &mut Context<Self>) {
        self.forget(key, cx);
        let (language, root) = key.clone();
        let folder = self.folder.clone();
        let started = key.clone();
        let _life = cx.spawn(async move |this, cx| {
            let key = started;
            cx.background_executor().timer(delay).await;
            let started = cx.background_spawn(async move {
                let home = std::env::home_dir();
                if root.parent().is_none()
                    || home.is_some_and(|home| programs::is_inside(&home, &root))
                {
                    // It would read every file of the user.
                    let reason = "abra a pasta de um projeto, e não o disco todo";
                    return Err(State::Failed(reason.into()));
                }
                match language.find(&folder) {
                    Found::Ready(program) => {
                        let project = language.project_version(&folder);
                        let started = Starting::new(language, &program, &root);
                        started
                            .map(|(starting, events)| (starting, events, project))
                            .map_err(|error| State::Failed(error.to_string().into()))
                    }
                    Found::Missing => Err(State::Missing),
                    Found::Old(version) => Err(State::Old(version)),
                }
            });
            let (starting, mut events, project) = match started.await {
                Ok(started) => started,
                Err(state) => {
                    let _ = this.update(cx, |this, cx| this.set_state(&key, state, cx));
                    return;
                }
            };
            let result = {
                let finish = starting.finish();
                let timer = cx.background_executor().timer(START);
                pin_mut!(finish, timer);
                match select(finish, timer).await {
                    Either::Left((result, _)) => result.map_err(Some),
                    Either::Right(_) => Err(None),
                }
            };
            let error = match result {
                Ok(session) => {
                    let ready = this.update(cx, |this, cx| {
                        this.greet(&key, session, project, cx);
                    });
                    if ready.is_err() {
                        return;
                    }
                    None
                }
                // What it wrote before it fell comes with the events.
                Err(Some(Error::Gone)) => None,
                Err(Some(error)) => Some(error.to_string()),
                Err(None) => Some("demorou demais para responder".into()),
            };
            if let Some(error) = error {
                let state = State::Failed(error.into());
                let _ = this.update(cx, |this, cx| this.set_state(&key, state, cx));
                return;
            }
            while let Some(event) = events.next().await {
                if this
                    .update(cx, |this, cx| this.on_event(&key, event, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let running = Running {
            state: State::Starting,
            falls,
            checked: false,
            news: HashSet::new(),
            _news: None,
            _life,
            _pull: Task::ready(()),
            _rest: Task::ready(()),
        };
        self.servers.insert(key.clone(), running);
        self.rest(key, cx);
        cx.notify();
    }

    /// Drops what a server said that nobody can ask anymore.
    fn forget(&mut self, key: &Key, cx: &mut Context<Self>) {
        let said = self.problems.iter().filter(|(_, (other, _))| other == key);
        for path in said.map(|(path, _)| path.clone()).collect::<Vec<_>>() {
            self.problems.remove(&path);
            self.mark(&path, cx);
        }
    }

    fn set_state(&mut self, key: &Key, state: State, cx: &mut Context<Self>) {
        if let Some(server) = self.servers.get_mut(key) {
            server.state = state;
        }
        cx.notify();
    }

    /// The server is ready: it gets the files that were waiting.
    fn greet(
        &mut self,
        key: &Key,
        session: Session,
        project: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let major = |version: &str| version.split('.').next().unwrap_or_default().to_string();
        let own = session.version().map(major);
        let project = project.filter(|project| own.as_ref() != Some(&major(project)));
        let session = Box::new(session);
        self.set_state(key, State::Ready { session, project }, cx);
        for path in self.open_files(key) {
            self.flush(&path);
        }
        self.pull(key, Duration::ZERO, cx);
    }

    fn on_event(&mut self, key: &Key, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Stale => self.pull(key, Duration::ZERO, cx),
            Event::Message(text) => {
                if text != self.last_message {
                    self.last_message.clone_from(&text);
                    let text = format!("{}: {}", key.0.name(), short(&text, 500));
                    cx.emit(LanguagesEvent::Message(text));
                }
            }
            Event::Problems(params) => {
                let Some(path) = language::to_path(&params.uri) else {
                    return;
                };
                let Some(session) = self.session(key) else {
                    return;
                };
                // For these it is asked, and a late push would undo a newer answer.
                if session.is_asked_about(&path) {
                    return;
                }
                let encoding = session.encoding();
                let text = match self.files.get(&path) {
                    Some(file) => file.text.clone(),
                    // A settings file, most of the time.
                    None if path.starts_with(&self.folder) => load(&path).unwrap_or_default(),
                    None => return,
                };
                self.store(key, &path, &text, params.diagnostics, encoding, cx);
            }
            Event::Exited(reason) => {
                let Some(server) = self.servers.get_mut(key) else {
                    return;
                };
                let mut falls = std::mem::take(&mut server.falls);
                falls.retain(|fall| fall.elapsed() < FALLS_WITHIN);
                falls.push(Instant::now());
                if falls.len() > MAX_FALLS {
                    self.forget(key, cx);
                    let state = State::Failed(reason.into());
                    return self.set_state(key, state, cx);
                }
                let delay = Duration::from_secs(1 << (falls.len() - 1));
                self.start(key, falls, delay, cx);
            }
        }
    }

    /// Starts the servers of `language` over.
    pub fn restart(&mut self, language: Language, cx: &mut Context<Self>) {
        let known = |key: &&Key| key.0 == language;
        let keys: Vec<_> = self.servers.keys().filter(known).cloned().collect();
        for key in keys {
            self.start(&key, Vec::new(), Duration::ZERO, cx);
        }
    }

    /// Starts the server as soon as it shows up on this PC.
    pub fn wait_for_install(&mut self, language: Language, cx: &mut Context<Self>) {
        let folder = self.folder.clone();
        let wait = cx.spawn(async move |this, cx| {
            // Installing takes a minute at most, but the user may do something else first.
            for _ in 0..600 {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let folder = folder.clone();
                let found = cx.background_spawn(async move { language.find(&folder) });
                if matches!(found.await, Found::Ready(_)) {
                    let _ = this.update(cx, |this, cx| this.restart(language, cx));
                    return;
                }
            }
        });
        self._installs.insert(language, wait);
    }

    fn open_files(&self, key: &Key) -> Vec<PathBuf> {
        let files = self.files.iter().filter(|(_, file)| file.key == *key);
        let mut paths: Vec<_> = files.map(|(path, _)| path.clone()).collect();
        paths.sort_by_key(|path| (self.active.as_ref() != Some(path), path.clone()));
        paths
    }

    /// Files of `key` that only an agent touched.
    fn changed_files(&self, key: &Key) -> Vec<PathBuf> {
        let changed = self.changed.iter();
        changed
            .filter(|(path, other)| *other == key && !self.files.contains_key(*path))
            .map(|(path, _)| path.clone())
            .collect()
    }

    fn is_needed(&self, key: &Key) -> bool {
        let mut opened = self.files.values().map(|file| &file.key);
        opened.any(|other| other == key) || self.changed.values().any(|other| other == key)
    }

    /// Lets a server go some time after its last file.
    fn rest(&mut self, key: &Key, cx: &mut Context<Self>) {
        let needed = self.is_needed(key);
        let waited = key.clone();
        if let Some(server) = self.servers.get_mut(key) {
            server._rest = match needed {
                true => Task::ready(()),
                false => cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(REST).await;
                    let _ = this.update(cx, |this, cx| {
                        if !this.is_needed(&waited) {
                            this.forget(&waited, cx);
                            this.servers.remove(&waited);
                            cx.notify();
                        }
                    });
                }),
            };
        }
    }

    /// Asks for the problems of every file of `key`, one after the other. A newer call takes
    /// the place of an older one, whose answers would be about texts that are gone.
    fn pull(&mut self, key: &Key, delay: Duration, cx: &mut Context<Self>) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let key = key.clone();
        server._pull = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(Some(paths)) = this.update(cx, |this, _| this.next_round(&key)) else {
                return;
            };
            for path in paths {
                // A server at work may ask for patience.
                for _ in 0..5 {
                    let Ok(open) = this.update(cx, |this, _| this.files.contains_key(&path)) else {
                        return;
                    };
                    let file = path.clone();
                    let loaded = match open {
                        true => None,
                        false => cx.background_spawn(async move { load(&file) }).await,
                    };
                    let Ok(Some((text, encoding, reply))) =
                        this.update(cx, |this, _| this.ask_problems(&key, &path, loaded))
                    else {
                        break;
                    };
                    match cx.background_spawn(reply).await {
                        Ok(report) => {
                            let updated = this.update(cx, |this, cx| {
                                if let Some(items) = items(report) {
                                    this.store(&key, &path, &text, items, encoding, cx);
                                }
                            });
                            if updated.is_err() {
                                return;
                            }
                            break;
                        }
                        Err(error) if error.is_outdated() => {
                            cx.background_executor().timer(PAUSE).await;
                        }
                        Err(_) => break,
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.close_unseen(&key);
                if let Some(server) = this.servers.get_mut(&key)
                    && !std::mem::replace(&mut server.checked, true)
                {
                    cx.notify();
                }
            });
        });
    }

    /// The files to ask about, once the server can answer.
    fn next_round(&mut self, key: &Key) -> Option<Vec<PathBuf>> {
        // An earlier round may have ended before it closed what it opened.
        self.close_unseen(key)?;
        let mut paths = self.open_files(key);
        paths.extend(self.changed_files(key));
        Some(paths)
    }

    /// Leaves the server only the files that are in an editor. It follows the others on disk.
    fn close_unseen(&mut self, key: &Key) -> Option<()> {
        let State::Ready { session, .. } = &mut self.servers.get_mut(key)?.state else {
            return None;
        };
        session.close_others(|path| self.files.contains_key(path));
        Some(())
    }

    /// `loaded` is the text on disk, for a file that is not open.
    fn ask_problems(
        &mut self,
        key: &Key,
        path: &Path,
        loaded: Option<Rope>,
    ) -> Option<(
        Rope,
        Encoding,
        language::Reply<DocumentDiagnosticReportResult>,
    )> {
        if let Some(file) = self.files.get(path) {
            let text = file.text.clone();
            let session = self.flush(path)?;
            return Some((text, session.encoding(), session.problems(path)?));
        }
        let Some(text) = loaded else {
            self.problems.remove(path);
            return None;
        };
        let session = self.session(key)?;
        session.update(path, text.to_string());
        Some((text, session.encoding(), session.problems(path)?))
    }

    fn store(
        &mut self,
        key: &Key,
        path: &Path,
        text: &Rope,
        diagnostics: Vec<Diagnostic>,
        encoding: Encoding,
        cx: &mut Context<Self>,
    ) {
        let mut problems: Vec<_> = diagnostics
            .into_iter()
            .map(|diagnostic| Problem::new(diagnostic, text, encoding))
            .collect();
        problems.sort_by_key(|problem| (problem.range.start, problem.severity));
        problems.truncate(MAX_PROBLEMS);
        let before = self.problems.remove(path).map(|(_, problems)| problems);
        let same = before.unwrap_or_default() == problems;
        if !problems.is_empty() {
            self.problems.insert(path.into(), (key.clone(), problems));
        }
        self.mark(path, cx);
        if !same {
            cx.notify();
        }
    }

    /// Underlines the problems of `path` in its editor.
    fn mark(&self, path: &Path, cx: &mut Context<Self>) {
        let editor = self.files.get(path).and_then(|file| file.editor.upgrade());
        let Some(editor) = editor else {
            return;
        };
        let problems = self.problems.get(path);
        let problems = problems.map_or(&[][..], |(_, problems)| problems);
        editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            let Some(set) = editor.diagnostics_mut() else {
                return;
            };
            if set.is_empty() && problems.is_empty() {
                return;
            }
            set.clear();
            set.extend(problems.iter().map(|problem| problem.mark(&text)));
            cx.notify();
        });
    }

    fn edited(
        &mut self,
        path: &Path,
        edits: &[(InputEdit, Rope)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(file), Some((_, text))) = (self.files.get_mut(path), edits.last()) else {
            return;
        };
        file.text = text.clone();
        let edits: Vec<Edit> = edits
            .iter()
            .map(|(edit, text)| {
                let edit = (edit.start_byte, edit.old_end_byte, edit.new_end_byte);
                let before = std::mem::replace(&mut file.told, text.clone());
                narrowed(edit, &before, text)
            })
            .collect();
        // A question right after the edit may have sent the new text already.
        match file.sent.as_ref() == Some(text) {
            true => file.since.clear(),
            false => file.since.extend(&edits),
        }
        file.imports.retain_mut(|import| {
            import.since.extend(&edits);
            // An undone suggestion needs no import.
            follow(&import.word, &edits)
                .map(|word| import.word = word)
                .is_some()
        });
        if let Some((_, problems)) = self.problems.get_mut(path) {
            for edit in &edits {
                problems.retain_mut(|problem| match shifted(&problem.range, *edit) {
                    Some(range) => {
                        problem.range = range;
                        true
                    }
                    None => false,
                });
            }
            for problem in problems {
                problem.start = text.offset_to_position(problem.range.start);
            }
        }
        let key = file.key.clone();
        self.accepted(path, &edits, window, cx);
        // The editor drops its marks with every edit.
        self.mark(path, cx);
        self.pull(&key, PAUSE, cx);
        cx.notify();
    }

    /// Remembers the suggestions on screen. An accepted one carries as many empty edits at the
    /// start of the file as its place in the list, which is the only trace the editor leaves
    /// of which one it was.
    pub fn show(&mut self, path: &Path, items: Vec<CompletionItem>) {
        if let Some(file) = self.files.get_mut(path) {
            file.shown = items;
        }
    }

    /// Adds the import of a suggestion, which many servers tell only after it was chosen.
    fn accepted(
        &mut self,
        path: &Path,
        edits: &[Edit],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get_mut(path) else {
            return;
        };
        let empty = |edit: &Edit| *edit == (0, 0, 0);
        let place = edits.iter().filter(|edit| empty(edit)).count();
        let shown = std::mem::take(&mut file.shown);
        let item = place
            .checked_sub(1)
            .and_then(|ix| shown.into_iter().nth(ix));
        let (Some(item), Some(base)) = (item, file.sent.clone()) else {
            return;
        };
        let since = file.since.clone();
        let main = edits.iter().position(|edit| !empty(edit)).unwrap_or(0);
        let (start, _, end) = edits[main];
        let Some(word) = follow(&(start..end), &edits[main + 1..]) else {
            return;
        };
        let Some(session) = self.ready(path).filter(|session| session.resolves()) else {
            return;
        };
        let encoding = session.encoding();
        // The question is about the text the server has, so the new one waits until it is asked.
        let reply = cx.background_spawn(session.resolve(item));
        self.last_import += 1;
        let id = self.last_import;
        let followed = path.to_path_buf();
        let _task = cx.spawn_in(window, async move |this, cx| {
            let edits = reply.await.ok().and_then(|item| item.additional_text_edits);
            let edits = edits.unwrap_or_default();
            // An edit in the middle of a composition, as in Japanese, would write it twice.
            while let Ok(true) = this.read_with(cx, |this, cx| this.is_composing(&followed, cx)) {
                cx.background_executor().timer(PAUSE).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.import(&followed, id, edits, encoding, window, cx);
            });
        });
        if let Some(file) = self.files.get_mut(path) {
            file.imports.push(Import {
                id,
                base,
                since,
                word,
                _task,
            });
        }
    }

    fn is_composing(&self, path: &Path, cx: &App) -> bool {
        let editor = self.files.get(path).and_then(|file| file.editor.upgrade());
        editor.is_some_and(|editor| editor.read(cx).is_composing())
    }

    fn import(
        &mut self,
        path: &Path,
        id: usize,
        edits: Vec<TextEdit>,
        encoding: Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get_mut(path) else {
            return;
        };
        let Some(ix) = file.imports.iter().position(|import| import.id == id) else {
            return;
        };
        let import = file.imports.remove(ix);
        let Some(editor) = file.editor.upgrade() else {
            return;
        };
        let placed: Option<Vec<_>> = edits
            .into_iter()
            .map(|edit| {
                let range = from_server(&import.base, edit.range.start, encoding)
                    ..from_server(&import.base, edit.range.end, encoding);
                Some((follow(&range, &import.since)?, edit.new_text))
            })
            .collect();
        if let Some(edits) = placed.filter(|edits| !edits.is_empty()) {
            editor.update(cx, |editor, cx| {
                // The user goes on typing where they were, not at the import.
                let selections = editor.selections().into_iter().map(|(range, reversed)| {
                    let range = after(range.start, &edits)..after(range.end, &edits);
                    (range, reversed)
                });
                let selections: Vec<_> = selections.collect();
                editor.replace_ranges(edits, window, cx);
                editor.set_selections(selections, cx);
            });
        }
    }
}

impl Problem {
    fn new(diagnostic: Diagnostic, text: &Rope, encoding: Encoding) -> Self {
        let start = from_server(text, diagnostic.range.start, encoding);
        let end = from_server(text, diagnostic.range.end, encoding);
        let source = diagnostic.source.unwrap_or_default();
        let message = short(&diagnostic.message, MAX_MESSAGE).to_string();
        let code: Option<SharedString> = diagnostic.code.map(|code| match code {
            NumberOrString::Number(code) if source == "ts" => format!("ts{code}").into(),
            NumberOrString::Number(code) => code.to_string().into(),
            NumberOrString::String(code) => code.into(),
        });
        let mut shown = plain(&message);
        if let Some(code) = &code {
            shown = format!("{shown} ({})", plain(code));
        }
        Self {
            range: start..end.max(start),
            start: text.offset_to_position(start),
            severity: diagnostic.severity.unwrap_or(DiagnosticSeverity::ERROR),
            message: message.into(),
            code,
            shown,
            tags: diagnostic.tags,
        }
    }

    /// Whether it belongs in a list, and not only in the text.
    fn is_serious(&self) -> bool {
        matches!(
            self.severity,
            DiagnosticSeverity::ERROR | DiagnosticSeverity::WARNING
        )
    }

    fn mark(&self, text: &Rope) -> Diagnostic {
        let position = |offset: usize| text.offset_to_position(offset.min(text.len()));
        Diagnostic {
            range: lsp_types::Range::new(position(self.range.start), position(self.range.end)),
            severity: Some(self.severity),
            message: self.shown.clone(),
            tags: self.tags.clone(),
            ..Default::default()
        }
    }
}

fn items(report: DocumentDiagnosticReportResult) -> Option<Vec<Diagnostic>> {
    match report {
        DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(report)) => {
            Some(report.full_document_diagnostic_report.items)
        }
        _ => None,
    }
}

/// Text that the editor's Markdown shows as it is.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut start = true;
    for char in text.chars() {
        match char {
            '\n' => plain.push_str("\\\n"),
            // Servers indent the reasons below a message.
            ' ' if start => plain.push('\u{a0}'),
            _ if char.is_ascii_punctuation() => plain.extend(['\\', char]),
            _ => plain.push(char),
        }
        start = char == '\n' || (start && char == ' ');
    }
    plain
}

/// The text of a file that is not open. `None` when it is gone, or too big for a server.
fn load(path: &Path) -> Option<Rope> {
    let size = std::fs::metadata(path).ok()?.len();
    let file = (size <= MAX_TEXT as u64).then(|| files::load(path).ok())??;
    Some(Rope::from(file.text))
}

/// The beginning of `text`, with a sign that there was more.
pub fn short(text: &str, most: usize) -> std::borrow::Cow<'_, str> {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]).into(),
        None => text.into(),
    }
}

/// Only what `edit` changed. The end of a composition comes as an edit of the whole text.
fn narrowed(edit: Edit, before: &Rope, after: &Rope) -> Edit {
    if edit != (0, before.len(), after.len()) || edit == (0, 0, 0) {
        return edit;
    }
    let (before, after) = (before.to_string(), after.to_string());
    let same = |(a, b): &(char, char)| a == b;
    let head = before.chars().zip(after.chars()).take_while(same);
    let start: usize = head.map(|(char, _)| char.len_utf8()).sum();
    let (old, new) = (&before[start..], &after[start..]);
    let tail = old.chars().rev().zip(new.chars().rev()).take_while(same);
    let end: usize = tail.map(|(char, _)| char.len_utf8()).sum();
    (start, before.len() - end, after.len() - end)
}

/// Where a problem is after `edit`. When its text changed it grows or shrinks along, and when
/// that went away it goes too.
fn shifted(range: &Range<usize>, edit: Edit) -> Option<Range<usize>> {
    let (start, old_end, new_end) = edit;
    let inside = start >= range.start && old_end <= range.end;
    moved(range, edit).or_else(|| inside.then(|| range.start..range.end - old_end + new_end))
}

/// Where `range` is after `edit`, if that did not touch it. What is written right at an empty
/// one comes after it, so an import stays before the word that asks for it.
fn moved(range: &Range<usize>, edit: Edit) -> Option<Range<usize>> {
    let (start, old_end, new_end) = edit;
    if start >= range.end {
        return Some(range.clone());
    }
    let shift = |offset: usize| offset - old_end + new_end;
    (old_end <= range.start).then(|| shift(range.start)..shift(range.end))
}

/// Where `range` is after all of `edits`, one after the other.
fn follow(range: &Range<usize>, edits: &[Edit]) -> Option<Range<usize>> {
    let mut edits = edits.iter();
    edits.try_fold(range.clone(), |range, edit| moved(&range, *edit))
}

/// Where `offset` is once `edits`, which all count from the same text, are made.
fn after(offset: usize, edits: &[(Range<usize>, String)]) -> usize {
    let before = edits.iter().filter(|(range, _)| range.end <= offset);
    let (added, removed) = before.fold((0, 0), |(added, removed), (range, text)| {
        (added + text.len(), removed + range.len())
    });
    offset + added - removed
}

/// A place of the editor in the columns of a server.
pub fn to_server(text: &Rope, offset: usize, encoding: Encoding) -> Position {
    let point = text.offset_to_point(offset);
    let start = text.line_start_offset(point.row);
    let column = match encoding {
        Encoding::Utf8 => offset - start,
        Encoding::Utf16 => text.offset_to_offset_utf16(offset) - text.offset_to_offset_utf16(start),
    };
    Position::new(point.row as u32, column as u32)
}

/// The byte a server means. A place outside the text becomes the nearest one inside.
pub fn from_server(text: &Rope, position: Position, encoding: Encoding) -> usize {
    let line = position.line as usize;
    if line >= text.lines_len() {
        return text.len();
    }
    let start = text.line_start_offset(line);
    let column = position.character as usize;
    let offset = match encoding {
        Encoding::Utf8 => start + column,
        Encoding::Utf16 => text.offset_utf16_to_offset(text.offset_to_offset_utf16(start) + column),
    };
    let mut offset = offset.min(text.line_end_offset(line));
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::{Rope, RopeExt};
    use language::Encoding;
    use lsp_types::Position;

    use super::{after, follow, from_server, narrowed, plain, shifted, short, to_server};

    #[test]
    fn places_survive_the_trip_to_a_server() {
        let text = Rope::from("um\naé🎉b\r\núltima");
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            for offset in (0..=text.len()).filter(|offset| text.is_char_boundary(*offset)) {
                let place = to_server(&text, offset, encoding);
                let end = text.line_end_offset(place.line as usize);
                assert_eq!(from_server(&text, place, encoding), offset.min(end));
            }
        }
        let after = "um\naé🎉".len();
        assert_eq!(
            to_server(&text, after, Encoding::Utf16),
            Position::new(1, 4)
        );
        assert_eq!(to_server(&text, after, Encoding::Utf8), Position::new(1, 7));
        // Out of the line, out of the text, and inside a character.
        let end = "um".len();
        assert_eq!(
            from_server(&text, Position::new(0, 99), Encoding::Utf16),
            end
        );
        assert_eq!(
            from_server(&text, Position::new(9, 0), Encoding::Utf8),
            text.len()
        );
        let inside = from_server(&text, Position::new(1, 2), Encoding::Utf8);
        assert_eq!(inside, "um\na".len());
    }

    #[test]
    fn marks_stay_on_their_text() {
        // Before, after, and touching either end.
        assert_eq!(shifted(&(10..14), (0, 0, 3)), Some(13..17));
        assert_eq!(shifted(&(10..14), (0, 5, 0)), Some(5..9));
        assert_eq!(shifted(&(10..14), (20, 25, 20)), Some(10..14));
        assert_eq!(shifted(&(10..14), (14, 14, 15)), Some(10..14));
        assert_eq!(shifted(&(10..14), (10, 10, 12)), Some(12..16));
        // Inside it, all of it, and across its end.
        assert_eq!(shifted(&(10..14), (12, 12, 13)), Some(10..15));
        assert_eq!(shifted(&(10..14), (10, 14, 10)), Some(10..10));
        assert_eq!(shifted(&(10..14), (12, 16, 12)), None);
    }

    #[test]
    fn an_import_lands_where_it_was_meant_or_not_at_all() {
        assert_eq!(follow(&(10..14), &[(12, 12, 13)]), None);
        assert_eq!(follow(&(0..0), &[(5, 8, 20)]), Some(0..0));
        // Typed right where the import goes, letter by letter, and then completed.
        assert_eq!(
            follow(&(9..9), &[(9, 9, 10), (10, 10, 11), (9, 11, 15)]),
            Some(9..9)
        );
        // The word it is for: more after it is fine, undoing it is not.
        assert_eq!(follow(&(9..15), &[(15, 15, 16), (0, 0, 4)]), Some(13..19));
        assert_eq!(follow(&(9..15), &[(9, 15, 11)]), None);
    }

    #[test]
    fn a_composition_changes_only_its_word() {
        let (before, after) = (Rope::from("é aa b\n"), Rope::from("é aにa b\n"));
        let whole = (0, before.len(), after.len());
        assert_eq!(narrowed(whole, &before, &after), (4, 4, 7));
        assert_eq!(narrowed((4, 4, 7), &before, &after), (4, 4, 7));
        let (empty, some) = (Rope::from(""), Rope::from("a"));
        assert_eq!(narrowed((0, 0, 1), &empty, &some), (0, 0, 1));
    }

    #[test]
    fn the_caret_stays_with_its_word_when_an_import_comes() {
        let edits = [(0..0, "import a\n".to_string()), (5..8, "b".to_string())];
        assert_eq!(after(20, &edits), 27);
        assert_eq!(after(3, &edits), 12);
    }

    #[test]
    fn messages_show_as_they_were_written() {
        assert_eq!(plain("Type '*a*' <T>"), r"Type \'\*a\*\' \<T\>");
        assert_eq!(plain("um\n  dois três"), "um\\\n\u{a0}\u{a0}dois três");
        assert_eq!(short("ação", 4), "ação");
        assert_eq!(short("ação", 2), "aç…");
    }
}
