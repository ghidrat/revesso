//! The review panel: what the agent changed, to accept or reject, and what git would commit.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use files::Revision;
use futures::channel::oneshot;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use review::git::{self, Status};
use review::{Baseline, Change, Error, Kind, Part};

use crate::check::Check;
use crate::problems;
use crate::theme;
use crate::trophies::{self, Deed};

/// What a comparison is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A change by the agent, undecided.
    Agent(PathBuf),
    /// A file against the last commit.
    Git(PathBuf),
}

/// The user wants to see a comparison.
pub struct Show(pub Source);

type Job = Box<dyn FnOnce(&mut Baseline) + Send>;

/// Runs everything that touches the baseline, in order: a turn must not begin before the
/// changes of the one before it are known.
struct Worker(std::sync::mpsc::Sender<Job>);

impl Worker {
    fn new(root: PathBuf) -> Self {
        let (jobs, queue) = std::sync::mpsc::channel::<Job>();
        let _ = std::thread::Builder::new()
            .name("review".into())
            .spawn(move || {
                if let Ok(mut baseline) = Baseline::new(root) {
                    queue.into_iter().for_each(|job| job(&mut baseline));
                }
            });
        Self(jobs)
    }

    /// The answer is an error when the thread could not start.
    fn run<R: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Baseline) -> R + Send + 'static,
    ) -> oneshot::Receiver<R> {
        let (sender, receiver) = oneshot::channel();
        let _ = self.0.send(Box::new(move |baseline| {
            let _ = sender.send(job(baseline));
        }));
        receiver
    }
}

/// The undecided changes after a job, and whether the last decision can be undone.
type Outcome = (Result<Vec<Change>, String>, bool);

fn outcome(baseline: &mut Baseline, changes: std::io::Result<Vec<Change>>) -> Outcome {
    (
        changes.map_err(|error| error.to_string()),
        baseline.can_undo(),
    )
}

enum Repository {
    Unknown,
    Missing,
    Failed(SharedString),
    Ready(Status),
}

pub struct Review {
    root: PathBuf,
    worker: Worker,
    changes: Vec<Change>,
    can_undo: bool,
    /// The agent is working, so nothing is final yet.
    turn: bool,
    /// Whether the turn began with a baseline to compare with.
    tracked: bool,
    /// The files the agent said it works on in this turn, if it is one that says so.
    announced: Option<HashSet<String>>,
    /// Changed files the agent never mentioned.
    unannounced: HashSet<PathBuf>,
    /// How many errors the language servers see in each changed file.
    errors: HashMap<PathBuf, usize>,
    /// The job at work collects the changes of a turn.
    collecting: bool,
    /// A decision or a commit is being carried out.
    busy: bool,
    visible: bool,
    repository: Repository,
    /// Counts readings of the repository, so open comparisons know when to look again.
    reading: usize,
    reads_running: bool,
    reads_stale: bool,
    /// Files the user took out of the next commit.
    left_out: HashSet<PathBuf>,
    message: Entity<TextareaState>,
    check: Entity<Check>,
    _subscription: Subscription,
}

impl EventEmitter<Show> for Review {}

impl Review {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 5)
                .placeholder("Mensagem do commit")
        });
        let _subscription = cx.subscribe(&message, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let check = cx.new(|cx| Check::new(root.clone(), window, cx));
        Self {
            worker: Worker::new(root.clone()),
            root,
            changes: Vec::new(),
            can_undo: false,
            turn: false,
            tracked: false,
            announced: None,
            unannounced: HashSet::new(),
            errors: HashMap::new(),
            collecting: false,
            busy: false,
            visible: false,
            repository: Repository::Unknown,
            reading: 0,
            reads_running: false,
            reads_stale: false,
            left_out: HashSet::new(),
            message,
            check,
            _subscription,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    pub fn change(&self, path: &Path) -> Option<&Change> {
        self.changes.iter().find(|change| change.path == path)
    }

    /// Whether a turn is being followed.
    pub fn following(&self) -> bool {
        self.turn
    }

    /// Whether `path` changed without the agent saying so.
    pub fn is_unannounced(&self, path: &Path) -> bool {
        self.unannounced.contains(path)
    }

    pub fn errors(&self, path: &Path) -> usize {
        self.errors.get(path).copied().unwrap_or_default()
    }

    pub fn set_errors(&mut self, errors: HashMap<PathBuf, usize>, cx: &mut Context<Self>) {
        if self.errors != errors {
            self.errors = errors;
            cx.notify();
        }
    }

    /// The agent says it works on `path`.
    pub fn announce(&mut self, path: &Path) {
        let key = key(&self.root.join(path));
        self.announced.get_or_insert_default().insert(key);
    }

    /// Whether decisions have to wait.
    pub fn locked(&self) -> bool {
        self.turn || self.busy
    }

    /// The reading of the repository that lists `path`, if the latest does.
    pub fn git_reading(&self, path: &Path) -> Option<usize> {
        let Repository::Ready(status) = &self.repository else {
            return None;
        };
        status
            .files
            .iter()
            .any(|file| file.path == path)
            .then_some(self.reading)
    }

    /// Copies the folder ahead of the first turn, which then starts at once.
    pub fn prepare(&self) {
        if !self.turn {
            drop(self.worker.run(Baseline::begin));
        }
    }

    /// Fixes what the agent's changes will be compared with. Wait for it before prompting.
    /// `announces` tells whether the agent will say which files it works on.
    pub fn begin(&mut self, announces: bool, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        self.turn = true;
        self.tracked = false;
        self.announced = announces.then(HashSet::new);
        cx.notify();
        let ready = self.worker.run(Baseline::begin);
        cx.spawn(async move |this, cx| {
            let result = match ready.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(_) => Err("não criou o arquivo temporário".into()),
            };
            let _ = this.update(cx, |this, _| this.tracked = result.is_ok());
            result
        })
    }

    /// Collects what changed. Call it once the agent is done or gone.
    pub fn end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.turn) {
            return;
        }
        if std::mem::take(&mut self.tracked) {
            self.collecting = true;
            self.work(window, cx, |baseline| {
                let changes = baseline.end();
                outcome(baseline, changes)
            });
        }
        self.read_repository(Duration::ZERO, cx);
        cx.notify();
    }

    fn work(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        job: impl FnOnce(&mut Baseline) -> Outcome + Send + 'static,
    ) {
        self.busy = true;
        cx.notify();
        let done = self.worker.run(job);
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let collected = std::mem::take(&mut this.collecting);
                match done {
                    Ok((Ok(changes), can_undo)) => {
                        if collected {
                            this.compare_with_announced(&changes);
                        }
                        this.changes = changes;
                        this.can_undo = can_undo;
                    }
                    Ok((Err(error), _)) => {
                        window.push_notification(format!("Revisão falhou: {error}"), cx);
                    }
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Tells which of the changes of this turn the agent mentioned.
    fn compare_with_announced(&mut self, changes: &[Change]) {
        let Some(announced) = &self.announced else {
            return;
        };
        for change in changes {
            if self.changes.contains(change) {
                // From an earlier turn.
                continue;
            }
            if announced.contains(&key(&self.root.join(&change.path))) {
                self.unannounced.remove(&change.path);
            } else {
                self.unannounced.insert(change.path.clone());
            }
        }
    }

    /// Carries out a decision, then compares again even if it failed.
    fn decide(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        decision: impl FnOnce(&mut Baseline) -> Result<(), Error> + Send + 'static,
    ) {
        if self.locked() {
            return;
        }
        let (failed, failure) = oneshot::channel();
        self.work(window, cx, move |baseline| {
            if let Err(error) = decision(baseline) {
                let _ = failed.send(error.to_string());
            }
            let changes = baseline.pending();
            outcome(baseline, changes)
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(error) = failure.await {
                let _ = this.update_in(cx, |_, window, cx| window.push_notification(error, cx));
            }
        })
        .detach();
    }

    pub fn accept(
        &mut self,
        change: Change,
        part: Part,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.decide(window, cx, move |baseline| baseline.accept(&change, part));
        self.note_proof(window, cx);
    }

    fn note_proof(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.check.read(cx).is_proven() {
            trophies::record(Deed::Proven, window, cx);
        }
    }

    pub fn reject(
        &mut self,
        change: Change,
        part: Part,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(part, Part::Hunk(_)) {
            trophies::record(Deed::Picked, window, cx);
        }
        self.decide(window, cx, move |baseline| baseline.reject(&change, part));
    }

    fn compare_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.decide(window, cx, |_| Ok(()));
    }

    /// The user saved `path`, which held `before`.
    pub fn saved(&mut self, path: PathBuf, before: Revision) {
        drop(
            self.worker
                .run(move |baseline| baseline.saved_by_user(&path, before)),
        );
    }

    pub fn on_disk_change(
        &mut self,
        paths: &HashSet<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let touched = |change: &Change| paths.contains(&self.root.join(&change.path));
        if self.changes.iter().any(touched) {
            self.compare_again(window, cx);
        }
        self.check.update(cx, |check, cx| check.look_again(cx));
        self.read_repository(Duration::from_millis(500), cx);
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        self.read_repository(Duration::ZERO, cx);
    }

    /// Reads the repository after `delay`, one reading at a time and only while on screen.
    fn read_repository(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if !self.visible {
            return;
        }
        if self.reads_running {
            self.reads_stale = true;
            return;
        }
        self.reads_running = true;
        let root = self.root.clone();
        let timer = cx.background_executor().timer(delay);
        let status = cx.background_spawn(async move {
            timer.await;
            git::status(&root)
        });
        cx.spawn(async move |this, cx| {
            let status = status.await;
            let _ = this.update(cx, |this, cx| {
                this.repository = match status {
                    Ok(Some(status)) => Repository::Ready(status),
                    Ok(None) => Repository::Missing,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Repository::Failed("O git não está instalado.".into())
                    }
                    Err(error) => Repository::Failed(error.to_string().into()),
                };
                this.reading += 1;
                this.reads_running = false;
                if std::mem::take(&mut this.reads_stale) {
                    this.read_repository(Duration::from_millis(500), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn chosen(&self) -> Vec<PathBuf> {
        let Repository::Ready(status) = &self.repository else {
            return Vec::new();
        };
        status
            .files
            .iter()
            .filter(|file| !self.left_out.contains(&file.path))
            .map(|file| file.path.clone())
            .collect()
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.chosen();
        let message = self.message.read(cx).value().trim().to_string();
        if self.locked() || paths.is_empty() || message.is_empty() {
            return;
        }
        self.busy = true;
        cx.notify();
        let root = self.root.clone();
        let committed = paths.clone();
        let done = cx.background_spawn(async move { git::commit(&root, &paths, &message) });
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match done {
                    Ok(()) => {
                        this.message
                            .update(cx, |message, cx| message.set_value("", window, cx));
                        // Committing a change is agreeing to it.
                        let agreed: Vec<_> = this
                            .changes
                            .iter()
                            .filter(|change| committed.contains(&change.path))
                            .cloned()
                            .collect();
                        if !agreed.is_empty() {
                            this.decide(window, cx, move |baseline| baseline.accept_all(&agreed));
                            this.note_proof(window, cx);
                        }
                    }
                    Err(error) => {
                        window.push_notification(format!("Commit recusado: {error}"), cx);
                    }
                }
                this.read_repository(Duration::ZERO, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_changes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let locked = self.locked();
        let header = h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px_4()
            .justify_between()
            .child(theme::section("Do agente", cx))
            .children(self.can_undo.then(|| {
                Button::new("undo")
                    .ghost()
                    .xsmall()
                    .label("Desfazer")
                    .tooltip("Desfazer a última decisão")
                    .disabled(locked)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.decide(window, cx, Baseline::undo)),
                    )
            }));
        if self.changes.is_empty() {
            let text = match self.turn {
                true => "O agente está trabalhando.",
                false => "Nada para revisar.",
            };
            return v_flex().pb_4().child(header).child(hint(text, cx));
        }
        let rows = uniform_list(
            "agent-changes",
            self.changes.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                this.changes[range.clone()]
                    .iter()
                    .zip(range)
                    .map(|(change, ix)| {
                        let source = Source::Agent(change.path.clone());
                        let quiet = this.is_unannounced(&change.path);
                        let errors = this.errors(&change.path);
                        row(("agent-change", ix), change.kind, &change.path, cx)
                            .when(quiet, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(cx.theme().input)
                                        .text_size(px(10.))
                                        .text_color(cx.theme().muted_foreground)
                                        .child("não citado"),
                                )
                                .tooltip(|window, cx| {
                                    let text = "O agente não citou este arquivo. Pode ter sido um \
                                                comando dele, um formatador ou outro programa.";
                                    Tooltip::new(text).build(window, cx)
                                })
                            })
                            .children((errors > 0).then(|| {
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(cx.theme().red)
                                    .child(problems::summary(errors, 0))
                            }))
                            .child(counts(change.diff.added, change.diff.removed, cx))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Show(source.clone()))))
                    })
                    .collect()
            }),
        );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(rows.flex_1().px_2())
            .child(
                h_flex()
                    .gap_2()
                    .p_3()
                    .child(
                        Button::new("reject-all")
                            .outline()
                            .small()
                            .flex_1()
                            .label("Rejeitar tudo")
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let changes = this.changes.clone();
                                this.decide(window, cx, move |baseline| {
                                    baseline.reject_all(&changes)
                                });
                            })),
                    )
                    .child(
                        Button::new("accept-all")
                            .primary()
                            .small()
                            .flex_1()
                            .label("Aceitar tudo")
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let changes = this.changes.clone();
                                this.decide(window, cx, move |baseline| {
                                    baseline.accept_all(&changes)
                                });
                                this.note_proof(window, cx);
                            })),
                    ),
            )
    }

    fn render_repository(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let section = v_flex()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().border);
        let header = h_flex()
            .h(px(36.))
            .flex_shrink_0()
            .px_4()
            .gap_2()
            .child(theme::section("Git", cx));
        let status = match &self.repository {
            Repository::Ready(status) => status,
            Repository::Unknown => return section.child(header),
            Repository::Missing => {
                return section
                    .child(header)
                    .child(hint("Esta pasta não é um repositório git.", cx));
            }
            Repository::Failed(error) => {
                return section.child(header).child(hint(error.clone(), cx));
            }
        };
        let header = header.child(
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(status.branch.clone()),
        );
        if status.files.is_empty() {
            return section.child(header).child(hint("Nada para commitar.", cx));
        }
        let rows = uniform_list(
            "git-files",
            status.files.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Repository::Ready(status) = &this.repository else {
                    return Vec::new();
                };
                status.files[range.clone()]
                    .iter()
                    .zip(range)
                    .map(|(file, ix)| {
                        let source = Source::Git(file.path.clone());
                        let path = file.path.clone();
                        row(("git-file", ix), file.kind, &file.path, cx)
                            .child(
                                Checkbox::new(("commit-file", ix))
                                    .small()
                                    .accessibility_label(format!("Incluir {}", file.path.display()))
                                    .checked(!this.left_out.contains(&file.path))
                                    .on_change(cx.listener(move |this, include: &bool, _, cx| {
                                        cx.stop_propagation();
                                        if *include {
                                            this.left_out.remove(&path);
                                        } else {
                                            this.left_out.insert(path.clone());
                                        }
                                        cx.notify();
                                    })),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Show(source.clone()))))
                    })
                    .collect()
            }),
        );
        let chosen = self.chosen().len();
        let empty = self.message.read(cx).value().trim().is_empty();
        section.child(header).child(rows.flex_1().px_2()).child(
            v_flex()
                .gap_2()
                .p_3()
                .child(Textarea::new(&self.message).aria_label("Mensagem do commit"))
                .child(
                    Button::new("commit")
                        .primary()
                        .small()
                        .label(match chosen {
                            1 => "Commit de 1 arquivo".to_string(),
                            _ => format!("Commit de {chosen} arquivos"),
                        })
                        .disabled(self.locked() || chosen == 0 || empty)
                        .on_click(cx.listener(|this, _, window, cx| this.commit(window, cx))),
                ),
        )
    }
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .text_size(px(13.))
            .child(self.render_changes(cx))
            .child(self.check.clone())
            .child(self.render_repository(cx))
    }
}

/// The same for every way of writing a path.
fn key(path: &Path) -> String {
    let path: PathBuf = path.components().collect();
    let path = path.to_string_lossy();
    match cfg!(windows) {
        true => path.to_lowercase(),
        false => path.into_owned(),
    }
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px_4()
        .text_size(px(12.))
        .text_color(theme::faint(cx))
        .child(text.into())
}

/// Lines added and removed.
pub fn counts(added: usize, removed: usize, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_shrink_0()
        .gap_1p5()
        .text_size(px(12.))
        .children((added > 0).then(|| div().text_color(theme.green).child(format!("+{added}"))))
        .children((removed > 0).then(|| div().text_color(theme.red).child(format!("−{removed}"))))
}

/// The sign of a kind of change.
pub fn sign(kind: Kind, cx: &App) -> Div {
    let theme = cx.theme();
    let (sign, color) = match kind {
        Kind::Created => ("+", theme.green),
        Kind::Modified => ("~", theme.muted_foreground),
        Kind::Deleted => ("−", theme.red),
    };
    div()
        .w(px(10.))
        .flex_shrink_0()
        .text_color(color)
        .child(sign)
}

fn row(id: impl Into<ElementId>, kind: Kind, path: &Path, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let folder = path.parent().unwrap_or(Path::new("")).to_string_lossy();
    h_flex()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("Comparar {}", path.display()))
        .w_full()
        .h(px(28.))
        .gap_2()
        .px_2()
        .rounded(theme.radius)
        .hover(|style| style.bg(theme.list_hover))
        .child(sign(kind, cx))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_1p5()
                .child(div().flex_shrink_0().child(name.into_owned()))
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme::faint(cx))
                        .child(folder.into_owned()),
                ),
        )
}
