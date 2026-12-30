use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use files::{Format, Revision, SaveError};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{
    Editor, EditorState, GoToDefinition, InputEvent, Position, Rope, RopeExt, ShowCompletions,
    ShowHover, ShowSignatureHelp, TabSize,
};
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Sizable, TitleBar, WindowExt, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::brand;
use crate::chat::{Chat, ChatEvent};
use crate::community::Community;
use crate::comparison::{Comparison, ComparisonEvent};
use crate::duel::{Applied, Arena};
use crate::explorer::{Explorer, OpenFile};
use crate::languages::{self, Jump, Languages, LanguagesEvent, Status};
use crate::library::{Library, LibraryEvent};
use crate::look::Look;
use crate::metrics;
use crate::motion;
use crate::preferences::Preferences;
use crate::preview::{Installed, Offer, Preview};
use crate::problems::{self, Problems, ProblemsEvent};
use crate::profile::ProfilePage;
use crate::review::{Review, Show, Source};
use crate::terminal::{Exited, Terminal};
use crate::theme;
use crate::trophies::{self, Deed};
use crate::updates::Updates;

actions!(
    workspace,
    [OpenFolder, Save, CloseTab, NextTab, ToggleTerminal, GoBack]
);

/// Where a key is meant for the code, and not for another field.
const EDITOR: &str = "Input && mode == editor";
/// Jumps that can be undone.
const MAX_TRAIL: usize = 50;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-o", OpenFolder, None),
        KeyBinding::new("ctrl-s", Save, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        // `ctrl-'` is the same physical key on ABNT2 keyboards.
        KeyBinding::new("ctrl-'", ToggleTerminal, None),
        KeyBinding::new("alt-left", GoBack, None),
        KeyBinding::new("f12", GoToDefinition, Some(EDITOR)),
        KeyBinding::new("ctrl-space", ShowCompletions, Some(EDITOR)),
        KeyBinding::new("ctrl-shift-space", ShowSignatureHelp, Some(EDITOR)),
        KeyBinding::new("ctrl-k ctrl-i", ShowHover, Some(EDITOR)),
    ]);
}

struct Document {
    path: PathBuf,
    /// The same path without links, in the letter case of the disk.
    real: Option<PathBuf>,
    editor: Entity<EditorState>,
    /// The text on disk, as far as this document knows.
    saved: Rope,
    format: Format,
    revision: Revision,
    dirty: bool,
    _subscription: Subscription,
}

impl Document {
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

struct Folder {
    path: PathBuf,
    explorer: Entity<Explorer>,
    chat: Entity<Chat>,
    review: Entity<Review>,
    languages: Entity<Languages>,
    problems: Entity<Problems>,
    _watch: Option<files::Watch>,
    _changes: Task<()>,
    _subscriptions: [Subscription; 7],
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Files,
    Review,
    Problems,
    Skills,
    Look,
}

/// What the center can show.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    Document(usize),
    Comparison,
    Page(Page),
}

/// A tab with something other than a file. There is one of each at most.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Page {
    Duel,
    Skill,
    Profile,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Duel => "Duelo",
            Self::Skill => "Skill",
            Self::Profile => "Perfil",
        }
    }
}

pub struct Workspace {
    folder: Option<Folder>,
    documents: Vec<Document>,
    comparison: Option<(Entity<Comparison>, Subscription)>,
    pages: Vec<(Page, AnyView, Option<Subscription>)>,
    active: Option<Shown>,
    terminal: Option<(Entity<Terminal>, Subscription)>,
    terminal_visible: bool,
    side: Option<Side>,
    /// Built when first shown: it lists every installed font.
    look: Option<Entity<Look>>,
    updates: Entity<Updates>,
    community: Entity<Community>,
    /// Built when first shown, for the folder that is open.
    library: Option<(Entity<Library>, Subscription)>,
    chat_visible: bool,
    /// Where the user was before each jump.
    trail: Vec<(PathBuf, Position)>,
    focus: FocusHandle,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let updates = cx.new(Updates::new);
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        Self {
            updates,
            folder: None,
            documents: Vec::new(),
            comparison: None,
            pages: Vec::new(),
            active: None,
            terminal: None,
            terminal_visible: false,
            side: Some(Side::Files),
            look: None,
            community: cx.new(Community::new),
            library: None,
            chat_visible: true,
            trail: Vec::new(),
            focus,
        }
    }

    pub fn open_folder(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let explorer = cx.new(|cx| Explorer::new(path.clone(), cx));
        let review = cx.new(|cx| Review::new(path.clone(), window, cx));
        let chat = cx.new(|cx| Chat::new(path.clone(), review.clone(), window, cx));
        let languages = cx.new(|_| Languages::new(path.clone()));
        let problems = cx.new(|cx| Problems::new(languages.clone(), cx));
        let _subscriptions = [
            cx.observe(&review, |this, _, cx| {
                this.follow_changes(cx);
                cx.notify();
            }),
            cx.observe(&languages, |this, _, cx| {
                this.count_errors(cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &languages,
                window,
                |this, _, event, window, cx| match event {
                    LanguagesEvent::Jump(jump) => this.jump(jump, window, cx),
                    LanguagesEvent::Message(text) => window.push_notification(text.clone(), cx),
                },
            ),
            cx.subscribe_in(
                &problems,
                window,
                |this, _, event, window, cx| match event {
                    ProblemsEvent::Open(path, start) => {
                        this.visit(path, |text| text.offset_to_position(*start), window, cx);
                    }
                    ProblemsEvent::Install(language, old) => {
                        this.offer_install(*language, old.clone(), window, cx);
                    }
                    ProblemsEvent::Fix(request) => {
                        this.chat_visible = true;
                        if let Some(folder) = &this.folder {
                            folder
                                .chat
                                .update(cx, |chat, cx| chat.draft(request, window, cx));
                        }
                        cx.notify();
                    }
                },
            ),
            cx.subscribe_in(&explorer, window, |this, _, OpenFile(path), window, cx| {
                this.open_file(path.clone(), window, cx)
            }),
            cx.subscribe_in(&review, window, |this, review, Show(source), window, cx| {
                let current = this.comparison.as_ref();
                if current.is_some_and(|(shown, _)| shown.read(cx).source() == Some(source)) {
                    return this.activate(Some(Shown::Comparison), window, cx);
                }
                let comparison = cx.new(|cx| Comparison::new(source.clone(), review.clone(), cx));
                this.compare(comparison, window, cx);
            }),
            cx.subscribe_in(&chat, window, |this, _, event, window, cx| match event {
                ChatEvent::Review => this.start_review(window, cx),
                ChatEvent::Duel(prompt) => this.open_duel(prompt, window, cx),
                ChatEvent::Preview(edit) => {
                    if let Some(folder) = &this.folder {
                        let review = folder.review.clone();
                        let comparison = cx.new(|cx| Comparison::proposed(edit, review, cx));
                        this.compare(comparison, window, cx);
                    }
                }
            }),
        ];

        let (sender, mut changes) = mpsc::unbounded::<HashSet<PathBuf>>();
        let watch = files::watch(&path, sender);
        let _changes = cx.spawn_in(window, async move |this, cx| {
            while let Some(mut paths) = changes.next().await {
                // Builds and agents touch many files at once; handle each burst together.
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                while let Ok(more) = changes.try_recv() {
                    paths.extend(more);
                }
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_disk_change(&paths, window, cx)
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        if let Err(error) = &watch {
            window.push_notification(format!("Sem aviso de mudanças no disco: {error}"), cx);
        }

        Preferences::update(cx, |preferences| preferences.add_recent(&path));
        self.folder = Some(Folder {
            chat,
            review,
            path,
            explorer,
            languages: languages.clone(),
            problems,
            _watch: watch.ok(),
            _changes,
            _subscriptions,
        });
        self.trail.clear();
        // Those of another folder go with a server that is there, so they come last.
        let inside = |doc: &&Document| doc.path.starts_with(languages.read(cx).folder());
        let (inside, outside): (Vec<_>, Vec<_>) = self.documents.iter().partition(inside);
        for doc in inside.into_iter().chain(outside) {
            languages.update(cx, |languages, cx| {
                languages.open(&doc.path, &doc.editor, window, cx);
            });
        }
        self.close_comparison(window, cx);
        self.close_page(Page::Duel, window, cx);
        self.close_page(Page::Skill, window, cx);
        self.library = None;
        if self.side == Some(Side::Skills) {
            self.build_library(window, cx);
        }
        self.show_side(self.side, cx);
    }

    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.documents.iter().position(|doc| doc.path == path) {
            return self.activate(Some(Shown::Document(ix)), window, cx);
        }
        let file = match files::load(&path) {
            Ok(file) => file,
            Err(error) => {
                let message = format!("Não abriu {}: {error}", path.display());
                return window.push_notification(message, cx);
            }
        };
        let language = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("text")
            .to_string();
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .soft_wrap(false)
                .default_value(file.text)
        });
        let _subscription = cx.subscribe_in(&editor, window, |this, editor, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                metrics::next_frame("edição", window);
                if let Some(doc) = this.documents.iter_mut().find(|doc| doc.editor == *editor) {
                    doc.dirty = *editor.read(cx).text() != doc.saved;
                    cx.notify();
                }
            }
        });
        if let Some(folder) = &self.folder {
            folder.languages.update(cx, |languages, cx| {
                languages.open(&path, &editor, window, cx);
            });
        }
        self.documents.push(Document {
            real: std::fs::canonicalize(&path).ok(),
            path,
            saved: editor.read(cx).text().clone(),
            editor,
            format: file.format,
            revision: file.revision,
            dirty: false,
            _subscription,
        });
        self.activate(Some(Shown::Document(self.documents.len() - 1)), window, cx);
    }

    /// Opens a file and puts the caret where `place` says, given its text.
    fn visit(
        &mut self,
        path: &Path,
        place: impl FnOnce(&Rope) -> Position,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = self.document().map(|doc| {
            let position = doc.editor.read(cx).cursor_position();
            (doc.path.clone(), position)
        });
        let open = self.documents.iter().find(|doc| doc.path == path);
        let open = open.or_else(|| {
            // The same file may come under another name, through a link or another case.
            let real = std::fs::canonicalize(path).ok()?;
            let mut documents = self.documents.iter();
            documents.find(|doc| doc.real.as_ref() == Some(&real))
        });
        let path = open.map_or(path, |doc| &doc.path).to_path_buf();
        self.open_file(path.clone(), window, cx);
        let Some(doc) = self.document().filter(|doc| doc.path == path) else {
            return;
        };
        doc.editor.update(cx, |editor, cx| {
            let position = place(editor.text());
            editor.set_cursor_position(position, window, cx);
        });
        if let Some(from) = from {
            self.trail.push(from);
            let extra = self.trail.len().saturating_sub(MAX_TRAIL);
            self.trail.drain(..extra);
        }
    }

    fn jump(&mut self, jump: &Jump, window: &mut Window, cx: &mut Context<Self>) {
        let place = |text: &Rope| {
            text.offset_to_position(languages::from_server(text, jump.position, jump.encoding))
        };
        self.visit(&jump.path, place, window, cx);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((path, position)) = self.trail.pop() {
            let length = self.trail.len();
            self.visit(&path, |_| position, window, cx);
            self.trail.truncate(length);
        }
    }

    /// Tells the language servers which files the agent changed.
    fn follow_changes(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = &self.folder else {
            return;
        };
        let review = folder.review.read(cx);
        // Half-done work is full of errors that mean nothing.
        if review.following() {
            return;
        }
        let there = |change: &&review::Change| change.kind != review::Kind::Deleted;
        let changed: BTreeSet<_> = review
            .changes()
            .iter()
            .filter(there)
            .map(|change| folder.path.join(&change.path))
            .filter(|path| language::Language::of(path).is_some())
            .collect();
        folder.languages.update(cx, |languages, cx| {
            languages.follow_changes(changed, cx);
        });
    }

    /// Tells the review how many errors each changed file has.
    fn count_errors(&mut self, cx: &mut Context<Self>) {
        let Some(folder) = &self.folder else {
            return;
        };
        let languages = folder.languages.read(cx);
        let changes = folder.review.read(cx).changes().iter();
        let errors: HashMap<_, _> = changes
            .map(|change| {
                let errors = languages.errors(&folder.path.join(&change.path));
                (change.path.clone(), errors)
            })
            .filter(|(_, errors)| *errors > 0)
            .collect();
        folder
            .review
            .update(cx, |review, cx| review.set_errors(errors, cx));
    }

    /// Explains what is missing, and leaves the command in the terminal if the user wants.
    fn offer_install(
        &mut self,
        language: language::Language,
        old: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = match language {
            language::Language::TypeScript => "Erros e sugestões para TypeScript",
            language::Language::Python => "Erros e sugestões para Python",
        };
        let command = language.install();
        let tool = command.split(' ').next().unwrap_or_default();
        let mut text = match language {
            language::Language::TypeScript => {
                "Quem entende o código é o TypeScript, da Microsoft, instalado no seu PC."
            }
            language::Language::Python => {
                "Quem entende o código é o ty, um programa da Astral, instalado no seu PC."
            }
        }
        .to_string();
        if let Some(old) = old {
            text += &format!(
                " A versão {old} que está instalada é antiga demais, e o comando instala a \
                  atual."
            );
        }
        let open_page: Choice = Rc::new(move |_: &mut Self, _: &mut Window, cx: &mut _| {
            cx.open_url(language.install_page());
        });
        let mut choices = vec![("Ver o site", open_page)];
        if programs::is_installed(tool) {
            text += &format!(
                "\n\n{command}\n\nO comando vai para o terminal e só roda quando você apertar \
                 Enter."
            );
            choices.push((
                "Pôr no terminal",
                Rc::new(move |this: &mut Self, window, cx| {
                    let used = this.terminal.is_some();
                    if !this.terminal_visible {
                        this.toggle_terminal(window, cx);
                    }
                    if let Some((terminal, _)) = &this.terminal {
                        terminal.focus_handle(cx).focus(window, cx);
                        if used {
                            // Something may be running there, and would take it as typed.
                            cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                            let text = "O terminal já estava aberto, então o comando foi \
                                        copiado. Cole com Ctrl+V quando ele estiver livre.";
                            window.push_notification(text, cx);
                        } else {
                            terminal.update(cx, |terminal, cx| terminal.suggest(command, cx));
                        }
                    }
                    if let Some(folder) = &this.folder {
                        folder.languages.update(cx, |languages, cx| {
                            languages.wait_for_install(language, cx);
                        });
                    }
                }),
            ));
        } else {
            text += &format!("\n\nPara instalar é preciso ter antes o {tool}. O site explica.");
        }
        self.ask(title, text, choices, window, cx);
    }

    /// Shows `side` next to the documents, or nothing.
    fn show_side(&mut self, side: Option<Side>, cx: &mut Context<Self>) {
        self.side = side;
        if let Some(folder) = &self.folder {
            folder.review.update(cx, |review, cx| {
                review.set_visible(side == Some(Side::Review), cx);
            });
        }
        cx.notify();
    }

    fn toggle_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.look.is_none() {
            self.look = Some(cx.new(|cx| Look::new(self.updates.clone(), window, cx)));
        }
        self.toggle_side(Side::Look, cx);
    }

    fn build_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.folder.as_ref().map(|folder| folder.path.clone());
        let community = self.community.clone();
        let library = cx.new(|cx| Library::new(root, community, window, cx));
        let subscription =
            cx.subscribe_in(&library, window, |this, _, event, window, cx| match event {
                LibraryEvent::Edit(path) => this.open_file(path.clone(), window, cx),
                LibraryEvent::Preview(offer) => this.open_skill(offer.clone(), window, cx),
            });
        self.library = Some((library, subscription));
    }

    fn toggle_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.library {
            Some((library, _)) => library.update(cx, |library, cx| library.refresh(cx)),
            None => self.build_library(window, cx),
        }
        self.toggle_side(Side::Skills, cx);
    }

    fn open_skill(&mut self, offer: Offer, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.folder.as_ref().map(|folder| folder.path.clone());
        let known = self.community.read(cx).shelf().is_some_and(|shelf| {
            let same = |entry: &skills::Entry| entry.name == offer.name;
            shelf.skills.iter().any(same)
        });
        let preview = cx.new(|_| Preview::new(offer, known, root));
        let installed = cx.subscribe_in(&preview, window, |this, _, _: &Installed, window, cx| {
            this.close_page(Page::Skill, window, cx);
            if let Some((library, _)) = &this.library {
                library.update(cx, |library, cx| library.refresh(cx));
            }
        });
        self.show_page(Page::Skill, preview.into(), Some(installed), window, cx);
    }

    fn open_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_page(Page::Profile) {
            return self.activate(Some(Shown::Page(Page::Profile)), window, cx);
        }
        let community = self.community.clone();
        let page = cx.new(|cx| ProfilePage::new(community, window, cx));
        self.show_page(Page::Profile, page.into(), None, window, cx);
    }

    fn toggle_side(&mut self, side: Side, cx: &mut Context<Self>) {
        self.show_side((self.side != Some(side)).then_some(side), cx);
    }

    /// Opens the review at the first change.
    fn start_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_side(Some(Side::Review), cx);
        self.compare_next(window, cx);
    }

    /// Shows the first undecided change. Returns whether there is one.
    fn compare_next(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(review) = self.folder.as_ref().map(|folder| folder.review.clone()) else {
            return false;
        };
        let Some(change) = review.read(cx).changes().first() else {
            return false;
        };
        let source = Source::Agent(change.path.clone());
        let comparison = cx.new(|cx| Comparison::new(source, review, cx));
        self.compare(comparison, window, cx);
        true
    }

    /// Moves on once the comparison has nothing left to decide.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let deciding = self.comparison.as_ref().is_some_and(|(comparison, _)| {
            matches!(comparison.read(cx).source(), Some(Source::Agent(_)))
        });
        let on_screen = self.active == Some(Shown::Comparison);
        if !(deciding && on_screen && self.compare_next(window, cx)) {
            self.close_comparison(window, cx);
        }
    }

    fn compare(
        &mut self,
        comparison: Entity<Comparison>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription =
            cx.subscribe_in(
                &comparison,
                window,
                |this, _, event, window, cx| match event {
                    ComparisonEvent::Settled => this.settle(window, cx),
                    ComparisonEvent::Open(path) => this.open_file(path.clone(), window, cx),
                },
            );
        self.comparison = Some((comparison, subscription));
        self.activate(Some(Shown::Comparison), window, cx);
    }

    fn close_comparison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comparison = None;
        if self.active == Some(Shown::Comparison) {
            self.activate(self.tabs().last().copied(), window, cx);
        }
        cx.notify();
    }

    /// Opens `page`, or puts another view in its tab.
    fn show_page(
        &mut self,
        page: Page,
        view: AnyView,
        subscription: Option<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.pages.retain(|(known, ..)| *known != page);
        self.pages.push((page, view, subscription));
        self.activate(Some(Shown::Page(page)), window, cx);
    }

    fn close_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.pages.retain(|(known, ..)| *known != page);
        if self.active == Some(Shown::Page(page)) {
            self.activate(self.tabs().last().copied(), window, cx);
        }
        cx.notify();
    }

    /// Whether closing `page` throws away answers that already cost something.
    fn loses_answers(&self, page: Page, cx: &App) -> bool {
        self.pages
            .iter()
            .filter(|(known, ..)| *known == page)
            .filter_map(|(_, view, _)| view.clone().downcast::<Arena>().ok())
            .any(|arena| arena.read(cx).has_started())
    }

    fn has_page(&self, page: Page) -> bool {
        self.pages.iter().any(|(known, ..)| *known == page)
    }

    fn open_duel(&mut self, prompt: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_page(Page::Duel) {
            // It may be running, so it is never replaced.
            return self.activate(Some(Shown::Page(Page::Duel)), window, cx);
        }
        let Some(folder) = &self.folder else {
            return;
        };
        let review = folder.review.clone();
        let arena = cx.new(|cx| Arena::new(prompt, review, window, cx));
        let applied = cx.subscribe_in(&arena, window, |this, _, _: &Applied, window, cx| {
            trophies::record(Deed::Judged, window, cx);
            this.close_page(Page::Duel, window, cx);
            this.show_side(Some(Side::Review), cx);
        });
        self.show_page(Page::Duel, arena.into(), Some(applied), window, cx);
    }

    /// Every tab, in the order on screen.
    fn tabs(&self) -> Vec<Shown> {
        let documents = (0..self.documents.len()).map(Shown::Document);
        let comparison = self.comparison.as_ref().map(|_| Shown::Comparison);
        let pages = self.pages.iter().map(|(page, ..)| Shown::Page(*page));
        documents.chain(comparison).chain(pages).collect()
    }

    fn document(&self) -> Option<&Document> {
        match self.active? {
            Shown::Document(ix) => self.documents.get(ix),
            _ => None,
        }
    }

    fn activate(&mut self, shown: Option<Shown>, window: &mut Window, cx: &mut Context<Self>) {
        self.active = shown;
        if let Some(folder) = &self.folder {
            let path = self.document().map(|doc| doc.path.as_path());
            folder
                .languages
                .update(cx, |languages, _| languages.activate(path));
        }
        match (self.document(), shown, &self.comparison) {
            (Some(doc), ..) => doc.editor.update(cx, |editor, cx| editor.focus(window, cx)),
            (_, Some(Shown::Comparison), Some((comparison, _))) => {
                comparison.focus_handle(cx).focus(window, cx);
            }
            _ => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    fn on_disk_change(
        &mut self,
        paths: &HashSet<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(folder) = &self.folder {
            folder.explorer.update(cx, |explorer, cx| {
                if paths.iter().any(|path| explorer.shows(path)) {
                    explorer.refresh(cx);
                }
            });
            folder.review.update(cx, |review, cx| {
                review.on_disk_change(paths, window, cx);
            });
        }
        if let Some((library, _)) = &self.library
            && paths.iter().any(|path| path.ends_with("SKILL.md"))
        {
            library.update(cx, |library, cx| library.refresh(cx));
        }
        let languages = self.folder.as_ref().map(|folder| folder.languages.clone());
        for doc in &mut self.documents {
            // Unsaved edits win; saving then reports that the disk changed too.
            if doc.dirty || !paths.contains(&doc.path) {
                continue;
            }
            let Ok(file) = files::load(&doc.path) else {
                continue;
            };
            if file.revision == doc.revision {
                continue;
            }
            doc.editor.update(cx, |editor, cx| {
                let cursor = editor.cursor_position();
                let scroll = editor.scroll_offset();
                editor.set_value(file.text, window, cx);
                editor.set_cursor_position(cursor, window, cx);
                editor.set_scroll_offset(scroll, cx);
            });
            doc.saved = doc.editor.read(cx).text().clone();
            doc.format = file.format;
            doc.revision = file.revision;
            if let Some(languages) = &languages {
                languages.update(cx, |languages, cx| languages.reloaded(&doc.path, cx));
            }
            cx.notify();
        }
        if let Some(languages) = languages {
            languages.update(cx, |languages, cx| languages.changed_on_disk(paths, cx));
        }
    }

    /// Saves one document. Returns whether it is now on disk.
    fn save(
        &mut self,
        ix: usize,
        overwrite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(doc) = self.documents.get_mut(ix) else {
            return false;
        };
        let text = doc.editor.read(cx).text().clone();
        let expected = (!overwrite).then_some(doc.revision);
        match files::save(&doc.path, &text.to_string(), doc.format, expected) {
            Ok(revision) => {
                if let Some(folder) = &self.folder {
                    let (path, before) = (doc.path.clone(), doc.revision);
                    folder
                        .review
                        .update(cx, |review, _| review.saved(path, before));
                }
                doc.revision = revision;
                doc.saved = text;
                doc.dirty = false;
                cx.notify();
                true
            }
            Err(SaveError::Changed) => {
                let path = doc.path.clone();
                self.activate(Some(Shown::Document(ix)), window, cx);
                self.ask(
                    "O arquivo mudou no disco",
                    format!(
                        "{} foi alterado ou removido fora da IDE desde que você abriu.",
                        path.display()
                    ),
                    vec![(
                        "Sobrescrever",
                        Rc::new(move |this: &mut Self, window, cx| {
                            if let Some(ix) = this.documents.iter().position(|doc| doc.path == path)
                            {
                                this.save(ix, true, window, cx);
                            }
                        }),
                    )],
                    window,
                    cx,
                );
                false
            }
            Err(error) => {
                let message = format!("Não salvou {}: {error}", doc.path.display());
                window.push_notification(message, cx);
                false
            }
        }
    }

    fn close(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        let ix = match shown {
            Shown::Document(ix) => ix,
            Shown::Comparison => return self.close_comparison(window, cx),
            Shown::Page(page) if self.loses_answers(page, cx) => {
                return self.ask(
                    "Fechar o duelo?",
                    "As respostas dos dois agentes serão descartadas.".into(),
                    vec![(
                        "Fechar",
                        Rc::new(move |this: &mut Self, window, cx| {
                            this.close_page(page, window, cx);
                        }),
                    )],
                    window,
                    cx,
                );
            }
            Shown::Page(page) => return self.close_page(page, window, cx),
        };
        let Some(doc) = self.documents.get(ix) else {
            return;
        };
        if !doc.dirty {
            return self.remove(ix, window, cx);
        }
        let position =
            |this: &Self, path: &Path| this.documents.iter().position(|doc| doc.path == path);
        let (save, discard) = (doc.path.clone(), doc.path.clone());
        self.ask(
            "Salvar antes de fechar?",
            format!("{} tem alterações não salvas.", doc.name()),
            vec![
                (
                    "Descartar",
                    Rc::new(move |this: &mut Self, window, cx| {
                        if let Some(ix) = position(this, &discard) {
                            this.remove(ix, window, cx);
                        }
                    }),
                ),
                (
                    "Salvar",
                    Rc::new(move |this: &mut Self, window, cx| {
                        if let Some(ix) = position(this, &save)
                            && this.save(ix, false, window, cx)
                        {
                            this.remove(ix, window, cx);
                        }
                    }),
                ),
            ],
            window,
            cx,
        );
    }

    fn remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.documents.remove(ix);
        if let Some(folder) = &self.folder {
            folder
                .languages
                .update(cx, |languages, cx| languages.close(&doc.path, cx));
        }
        let active = match self.active {
            Some(Shown::Document(active)) if ix < active => Some(Shown::Document(active - 1)),
            Some(Shown::Document(active)) if active >= self.documents.len() => {
                self.tabs().last().copied()
            }
            active => active,
        };
        self.activate(active, window, cx);
    }

    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.documents.iter().any(|doc| doc.dirty) {
            return true;
        }
        self.leave(Rc::new(|_, window, _| window.remove_window()), window, cx);
        false
    }

    /// Does `leave`, which ends this window, once no text can be lost by it.
    fn leave(&mut self, leave: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.documents.iter().filter(|doc| doc.dirty);
        let unsaved: Vec<_> = unsaved.map(Document::name).collect();
        if unsaved.is_empty() {
            return leave(self, window, cx);
        }
        let save: Choice = {
            let leave = leave.clone();
            Rc::new(move |this, window, cx| {
                for ix in 0..this.documents.len() {
                    if this.documents[ix].dirty && !this.save(ix, false, window, cx) {
                        return;
                    }
                }
                leave(this, window, cx);
            })
        };
        self.ask(
            "Salvar antes de sair?",
            format!("Alterações não salvas em: {}.", unsaved.join(", ")),
            vec![("Descartar", leave), ("Salvar tudo", save)],
            window,
            cx,
        );
    }

    /// Offers to open again now, in the version that is already in place.
    fn offer_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(version) = self.updates.read(cx).ready().cloned() else {
            return;
        };
        let mut text = format!(
            "O Revesso {version} já está instalado e entra sozinho na próxima vez que você \
             abrir. Reiniciar agora abre a mesma pasta e os mesmos arquivos, mas encerra a \
             conversa com o agente, a revisão e o terminal."
        );
        if self.loses_answers(Page::Duel, cx) {
            text += " As respostas do duelo também se perdem.";
        }
        let restart: Choice =
            Rc::new(|this, window, cx| this.leave(Rc::new(Self::restart), window, cx));
        self.ask(
            "Reiniciar agora?",
            text,
            vec![("Reiniciar", restart)],
            window,
            cx,
        );
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The last file given is the one that shows.
        let shown = self.document().map(|doc| &doc.path);
        let files = self.documents.iter().map(|doc| &doc.path);
        let files = files.filter(|path| Some(*path) != shown).chain(shown);
        // The path this program was opened by, where the new version is now.
        let opened = std::env::current_exe().and_then(|program| {
            std::process::Command::new(program)
                .arg(match &self.folder {
                    Some(folder) => folder.path.as_os_str(),
                    None => crate::NO_FOLDER.as_ref(),
                })
                .args(files)
                .spawn()
        });
        match opened {
            Ok(_) => window.remove_window(),
            Err(error) => {
                window.push_notification(format!("Não reiniciou: {error}"), cx);
            }
        }
    }

    /// Asks before something that could lose text. "Cancelar" is always offered.
    fn ask(
        &self,
        title: &'static str,
        description: String,
        choices: Vec<(&'static str, Choice)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.close_all_dialogs(cx);
        let this = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let last = choices.len() - 1;
            let buttons = choices.iter().enumerate().map(|(ix, (label, choice))| {
                let (this, choice) = (this.clone(), choice.clone());
                let button = Button::new(("choice", ix)).label(*label);
                let button = if ix == last {
                    button.primary()
                } else {
                    button.outline()
                };
                button.on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    this.update(cx, |this, cx| choice(this, window, cx));
                })
            });
            dialog.title(title).description(description.clone()).footer(
                DialogFooter::new()
                    .child(
                        Button::new("choice-cancel")
                            .ghost()
                            .label("Cancelar")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .children(buttons),
            )
        });
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Abrir pasta".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open_folder(path, window, cx));
            }
        })
        .detach();
    }

    fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_visible {
            self.terminal_visible = false;
            return self.activate(self.active, window, cx);
        }
        if self.terminal.is_none() {
            let folder = self.folder.as_ref().map(|folder| folder.path.clone());
            let terminal = match Terminal::spawn(folder, None) {
                Ok(parts) => cx.new(|cx| Terminal::new(parts, cx)),
                Err(error) => {
                    return window.push_notification(format!("Terminal não abriu: {error}"), cx);
                }
            };
            let subscription =
                cx.subscribe_in(&terminal, window, |this, _, _: &Exited, window, cx| {
                    this.terminal = None;
                    this.terminal_visible = false;
                    this.activate(this.active, window, cx);
                });
            self.terminal = Some((terminal, subscription));
        }
        self.terminal_visible = true;
        if let Some((terminal, _)) = &self.terminal {
            terminal.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn render_title(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let folder = self.folder.as_ref().map(|folder| {
            let name = folder.path.file_name().unwrap_or(folder.path.as_os_str());
            name.to_string_lossy().into_owned()
        });
        TitleBar::new().child(
            h_flex()
                .gap_3()
                .text_size(px(13.))
                .child(
                    h_flex()
                        .gap_2()
                        .child(brand::mark(px(14.), cx.theme().foreground))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(brand::NAME)),
                )
                .children(
                    folder
                        .map(|folder| div().text_color(cx.theme().muted_foreground).child(folder)),
                ),
        )
    }

    /// Shows and hides the panels.
    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = |id: &'static str, icon: Lucide, label: &'static str, hint: &'static str, on| {
            Button::new(id)
                .ghost()
                .w(px(48.))
                .h(px(48.))
                .px_0()
                .tooltip(hint)
                .text_color(if on {
                    cx.theme().foreground
                } else {
                    theme::faint(cx)
                })
                .child(
                    v_flex()
                        .items_center()
                        .gap_1()
                        .child(Icon::new(icon).with_size(px(17.)))
                        .child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(label),
                        ),
                )
        };
        let has_folder = self.folder.is_some();
        v_flex()
            .h_full()
            .w(px(60.))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .py_2()
            .border_r_1()
            .border_color(cx.theme().border)
            .children(has_folder.then(|| {
                item(
                    "rail-files",
                    Lucide::Files,
                    "Arquivos",
                    "Mostrar ou esconder arquivos",
                    self.side == Some(Side::Files),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_side(Side::Files, cx)))
            }))
            .children(self.folder.as_ref().map(|folder| {
                let waiting = !folder.review.read(cx).changes().is_empty();
                item(
                    "rail-review",
                    Lucide::FileDiff,
                    "Revisão",
                    "Mostrar ou esconder revisão",
                    self.side == Some(Side::Review),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_side(Side::Review, cx)))
                .children(waiting.then(|| {
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(10.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(cx.theme().foreground)
                }))
            }))
            .children(self.folder.as_ref().map(|folder| {
                let (errors, _) = folder.languages.read(cx).count();
                item(
                    "rail-problems",
                    Lucide::TriangleAlert,
                    "Erros",
                    "Mostrar ou esconder erros e avisos",
                    self.side == Some(Side::Problems),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_side(Side::Problems, cx)))
                .children((errors > 0).then(|| {
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(10.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(cx.theme().red)
                }))
            }))
            .children(has_folder.then(|| {
                item(
                    "rail-chat",
                    Lucide::MessageSquare,
                    "Agente",
                    "Mostrar ou esconder agente",
                    self.chat_visible,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.chat_visible = !this.chat_visible;
                    cx.notify();
                }))
            }))
            .child(
                item(
                    "rail-terminal",
                    Lucide::SquareTerminal,
                    "Terminal",
                    "Mostrar ou esconder terminal",
                    self.terminal_visible,
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_terminal(window, cx))),
            )
            .child(
                item(
                    "rail-skills",
                    Lucide::Blocks,
                    "Skills",
                    "Mostrar ou esconder skills",
                    self.side == Some(Side::Skills),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_library(window, cx))),
            )
            .child(div().flex_1())
            .children(self.updates.read(cx).ready().map(|_| {
                item(
                    "rail-update",
                    Lucide::Download,
                    "Atualizar",
                    "Uma versão nova está pronta",
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| this.offer_restart(window, cx)))
                .child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(10.))
                        .size(px(6.))
                        .rounded_full()
                        .bg(cx.theme().green),
                )
            }))
            .child(
                item(
                    "rail-profile",
                    Lucide::UserRound,
                    "Perfil",
                    "Abrir perfil",
                    self.active == Some(Shown::Page(Page::Profile)),
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_profile(window, cx))),
            )
            .child(
                item(
                    "rail-look",
                    Lucide::Palette,
                    "Aparência",
                    "Mostrar ou esconder aparência",
                    self.side == Some(Side::Look),
                )
                .on_click(cx.listener(|this, _, window, cx| this.toggle_look(window, cx))),
            )
            .child(
                item(
                    "rail-open",
                    Lucide::FolderOpen,
                    "Abrir",
                    "Abrir outra pasta",
                    false,
                )
                .on_click(cx.listener(|this, _, window, cx| this.pick_folder(window, cx))),
            )
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let tabs = self.tabs();
        let close = |id: ElementId, hint: String, shown: Shown, cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .xsmall()
                .icon(IconName::Close)
                .tooltip(hint)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close(shown, window, cx);
                }))
        };
        div()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                TabBar::new("documents")
                    .outline()
                    .small()
                    .when_some(
                        self.active
                            .and_then(|active| tabs.iter().position(|tab| *tab == active)),
                        TabBar::selected_index,
                    )
                    .children(tabs.iter().map(|shown| {
                        let (label, id, hint) = match *shown {
                            Shown::Document(ix) => {
                                let doc = &self.documents[ix];
                                let marker = if doc.dirty { "● " } else { "" };
                                (
                                    format!("{marker}{}", doc.name()),
                                    ("close", ix).into(),
                                    format!("Fechar {}", doc.name()),
                                )
                            }
                            Shown::Comparison => (
                                self.comparison
                                    .as_ref()
                                    .map(|(comparison, _)| comparison.read(cx).title())
                                    .unwrap_or_default()
                                    .to_string(),
                                "close-comparison".into(),
                                "Fechar diff".into(),
                            ),
                            Shown::Page(page) => (
                                page.title().into(),
                                page.title().into(),
                                format!("Fechar {}", page.title()),
                            ),
                        };
                        Tab::new().label(label).suffix(close(id, hint, *shown, cx))
                    }))
                    .on_click(move |ix, window, cx| {
                        this.update(cx, |this, cx| {
                            if let Some(shown) = this.tabs().get(*ix) {
                                this.activate(Some(*shown), window, cx);
                            }
                        });
                    }),
            )
    }

    fn render_center(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(doc) = self.document() {
            return v_flex()
                .size_full()
                .child(self.render_tabs(cx))
                .child(
                    div().flex_1().min_h_0().child(
                        Editor::new(&doc.editor)
                            .aria_label("Editor")
                            .bordered(false)
                            .p_0()
                            .h(relative(1.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(cx.theme().mono_font_size),
                    ),
                )
                .into_any_element();
        }
        let view = match self.active {
            Some(Shown::Comparison) => self
                .comparison
                .as_ref()
                .map(|(comparison, _)| comparison.clone().into_any_element()),
            Some(Shown::Page(page)) => self
                .pages
                .iter()
                .find(|(known, ..)| *known == page)
                .map(|(_, view, _)| view.clone().into_any_element()),
            _ => None,
        };
        if let Some(view) = view {
            return v_flex()
                .size_full()
                .child(self.render_tabs(cx))
                .child(div().flex_1().min_h_0().child(view))
                .into_any_element();
        }
        let page = v_flex().size_full().items_center().justify_center();
        if self.folder.is_some() {
            return page
                .child(
                    v_flex()
                        .w(px(240.))
                        .gap_2()
                        .child(theme::shortcut("Ctrl S", "Salvar", cx))
                        .child(theme::shortcut("Ctrl W", "Fechar aba", cx))
                        .child(theme::shortcut("Ctrl Tab", "Próxima aba", cx))
                        .child(theme::shortcut("F12", "Ir para a definição", cx))
                        .child(theme::shortcut("Alt ←", "Voltar", cx))
                        .child(theme::shortcut("Ctrl '", "Terminal", cx))
                        .child(theme::shortcut("Ctrl O", "Abrir pasta", cx)),
                )
                .into_any_element();
        }
        let recent: Vec<_> = Preferences::read(cx)
            .recent()
            .into_iter()
            .filter(|folder| folder.is_dir())
            .enumerate()
            .map(|(ix, folder)| {
                let name = folder.file_name().unwrap_or(folder.as_os_str());
                let name = name.to_string_lossy().into_owned();
                let content = h_flex()
                    .gap_3()
                    .text_size(px(13.))
                    .child(div().text_color(cx.theme().foreground).child(name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::faint(cx))
                            .child(folder.display().to_string()),
                    );
                theme::row(("recent", ix), format!("Abrir {name}"), content).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.open_folder(folder.clone(), window, cx);
                    },
                ))
            })
            .collect();
        page.gap_8()
            .p_8()
            .child(
                h_flex()
                    .w_full()
                    .max_w(px(620.))
                    .gap_6()
                    .child(brand::entrance("entrance", px(76.), cx.theme().foreground))
                    .child(motion::rise(
                        "welcome",
                        v_flex()
                            .child(
                                div()
                                    .text_size(px(40.))
                                    .line_height(relative(1.15))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(brand::NAME),
                            )
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(brand::LINE),
                            ),
                    )),
            )
            .child(
                v_flex()
                    .id("drop-folder")
                    .w_full()
                    .max_w(px(620.))
                    .h(px(230.))
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(cx.theme().border)
                    .drag_over::<ExternalPaths>(|style, _, _, cx| {
                        style.border_color(cx.theme().foreground)
                    })
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                        if let Some(path) = paths.paths().iter().find(|path| path.is_dir()) {
                            this.open_folder(path.clone(), window, cx);
                        }
                    }))
                    .child(Icon::new(Lucide::FolderOpen).with_size(px(28.)))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child("Arraste a pasta do projeto para cá"),
                    )
                    .child(
                        Button::new("open-folder")
                            .primary()
                            .rounded(theme::pill(cx))
                            .px_5()
                            .label("Escolher pasta")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_folder(window, cx)),
                            ),
                    ),
            )
            .children((!recent.is_empty()).then(|| {
                v_flex()
                    .w_full()
                    .max_w(px(620.))
                    .gap_1()
                    .child(theme::section("Recentes", cx).px_2().pb_1())
                    .children(recent)
            }))
            .into_any_element()
    }

    fn render_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let doc = self.document()?;
        let root = self.folder.as_ref().map(|folder| folder.path.as_path());
        let path = root
            .and_then(|root| doc.path.strip_prefix(root).ok())
            .unwrap_or(&doc.path);
        let position = doc.editor.read(cx).cursor_position();
        let (errors, warnings) = self
            .folder
            .as_ref()
            .map_or((0, 0), |folder| folder.languages.read(cx).count());
        let problems = (errors + warnings > 0).then(|| {
            Button::new("status-problems")
                .ghost()
                .xsmall()
                .label(problems::summary(errors, warnings))
                .tooltip("Mostrar os erros e avisos")
                .text_color(match errors {
                    0 => cx.theme().muted_foreground,
                    _ => cx.theme().red,
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_side(Some(Side::Problems), cx);
                }))
        });
        Some(
            h_flex()
                .h(px(28.))
                .flex_shrink_0()
                .justify_between()
                .px_4()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_size(px(12.))
                .text_color(theme::faint(cx))
                .child(path.display().to_string())
                .child(
                    h_flex()
                        .gap_3()
                        .children(problems)
                        .children(self.render_language(&doc.path, cx))
                        .child(format!("{}:{}", position.line + 1, position.character + 1)),
                ),
        )
    }

    /// The state of the server behind the file on screen.
    fn render_language(&self, path: &Path, cx: &mut Context<Self>) -> Option<Button> {
        let languages = &self.folder.as_ref()?.languages;
        let (language, status) = languages.read(cx).status(path)?;
        let name = language.name();
        let button = Button::new("status-language").ghost().xsmall();
        let restart = cx.listener(move |this, _, _, cx| {
            if let Some(folder) = &this.folder {
                folder
                    .languages
                    .update(cx, |languages, cx| languages.restart(language, cx));
            }
        });
        Some(match status {
            Status::Starting => button
                .label(format!("{name}: abrindo"))
                .text_color(theme::faint(cx)),
            Status::Ready(version, project) => {
                let version = version
                    .map(|version| format!(" {version}"))
                    .unwrap_or_default();
                let project = project.map(|own| format!(", o projeto usa {own}"));
                button
                    .label(format!("{name}{version}{}", project.unwrap_or_default()))
                    .text_color(theme::faint(cx))
                    .tooltip("Reiniciar o servidor da linguagem")
                    .on_click(restart)
            }
            Status::Missing => button
                .label(format!("Ligar erros e sugestões de {name}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.offer_install(language, None, window, cx);
                })),
            Status::Old(version) => button
                .label(format!("{name} {version} é antigo demais"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.offer_install(language, Some(version.clone()), window, cx);
                })),
            Status::Failed(error) => button
                .label(format!("{name} parou"))
                .text_color(cx.theme().red)
                .tooltip(format!("{error}. Clique para tentar de novo."))
                .on_click(restart),
        })
    }
}

type Choice = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut center =
            v_resizable("center").child(resizable_panel().child(self.render_center(cx)));
        if self.terminal_visible
            && let Some((terminal, _)) = &self.terminal
        {
            center = center.child(resizable_panel().size(px(260.)).child(terminal.clone()));
        }

        let side = match (self.side, &self.folder) {
            (Some(Side::Files), Some(folder)) => {
                Some(("files", folder.explorer.clone().into_any_element()))
            }
            (Some(Side::Review), Some(folder)) => {
                Some(("review", folder.review.clone().into_any_element()))
            }
            (Some(Side::Problems), Some(folder)) => {
                Some(("problems", folder.problems.clone().into_any_element()))
            }
            (Some(Side::Skills), _) => self
                .library
                .as_ref()
                .map(|(library, _)| ("skills", library.clone().into_any_element())),
            (Some(Side::Look), _) => self
                .look
                .as_ref()
                .map(|look| ("look", look.clone().into_any_element())),
            _ => None,
        };
        // Panel sizes are remembered by position, and the agent's panel comes with the folder.
        let body = h_resizable(match self.folder {
            Some(_) => "workspace",
            None => "welcome",
        })
        .child(
            resizable_panel()
                .size(px(230.))
                .flex_none()
                .visible(side.is_some())
                .children(side.map(|(id, side)| motion::slide(id, div().size_full().child(side)))),
        )
        .child(resizable_panel().child(center))
        .children(self.folder.as_ref().map(|folder| {
            resizable_panel()
                .size(px(370.))
                .flex_none()
                .visible(self.chat_visible)
                .child(folder.chat.clone())
        }));

        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.pick_folder(window, cx)))
            .on_action(cx.listener(|this, _: &Save, window, cx| {
                if let Some(Shown::Document(ix)) = this.active {
                    this.save(ix, false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                if let Some(shown) = this.active {
                    this.close(shown, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                let tabs = this.tabs();
                let current = tabs.iter().position(|tab| Some(*tab) == this.active);
                let next = current.map_or(0, |ix| (ix + 1) % tabs.len());
                this.activate(tabs.get(next).copied(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| {
                this.toggle_terminal(window, cx);
            }))
            .child(self.render_title(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_rail(cx))
                    .child(div().flex_1().min_w_0().h_full().child(body)),
            )
            .children(self.render_status(cx))
    }
}
