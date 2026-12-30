use std::path::{Path, PathBuf};

use agents::{
    Choice, Command, Edit, Event, OFFERS_READ, Permission, Provider, Setting, SettingKind,
};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::text::{TextView, TextViewState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, IndexPath, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::appearance;
use crate::motion;
use crate::preferences::Preferences;
use crate::review::{Review, counts};
use crate::terminal::{Entered, Exited, Terminal};
use crate::theme;
use crate::trophies::{self, Deed};

enum Message {
    User(SharedString),
    Agent {
        view: Entity<TextViewState>,
        text: String,
    },
    Tool {
        id: String,
        title: SharedString,
    },
    Note(SharedString),
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Stopped,
    Starting,
    Ready,
    LoginRequired,
    NotInstalled,
}

#[derive(Clone)]
struct Item(Choice);

impl SearchableListItem for Item {
    type Value = String;

    fn title(&self) -> SharedString {
        self.0.name.clone().into()
    }

    fn value(&self) -> &String {
        &self.0.id
    }
}

type Picker = Entity<SelectState<SearchableVec<Item>>>;

pub enum ChatEvent {
    /// The user wants to see what the agent changed.
    Review,
    /// The user wants two agents on this request.
    Duel(String),
    /// The user wants to see an edit before allowing it.
    Preview(Edit),
}

impl EventEmitter<ChatEvent> for Chat {}

pub struct Chat {
    root: PathBuf,
    review: Entity<Review>,
    provider: Provider,
    providers: Picker,
    status: Status,
    messages: Vec<Message>,
    prompt: Entity<TextareaState>,
    scroll: ScrollHandle,
    /// Present while an agent process is running.
    agent: Option<UnboundedSender<Command>>,
    settings: Vec<Setting>,
    pickers: Vec<(SettingKind, Picker, Subscription)>,
    /// A pick the agent has not confirmed yet.
    picked: Option<(SettingKind, String)>,
    permissions: Vec<Permission>,
    /// How many permissions the user answered.
    answered: usize,
    /// The prompt of the turn in progress.
    turn: Option<SharedString>,
    /// Holds the prompt back until the agent's changes can be told apart.
    sending: Option<Task<()>>,
    /// The agent now connected has not seen the conversation on screen.
    stranger: bool,
    /// Whether the next prompt takes that conversation along.
    carry: bool,
    /// The agent stopped because the account has no quota left for now.
    used_up: bool,
    /// The program of an agent the user drives by hand.
    console: Option<(Entity<Terminal>, [Subscription; 2])>,
    /// The CLI's own sign-in, while it runs.
    login: Option<(Entity<Terminal>, Subscription)>,
    _events: Task<()>,
    _subscriptions: [Subscription; 3],
}

impl Chat {
    pub fn new(
        root: PathBuf,
        review: Entity<Review>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder("Peça algo ao agente")
        });
        let provider = Preferences::read(cx).provider();
        let choices = Provider::ALL
            .map(|provider| Choice {
                id: provider.id().into(),
                name: provider.name().into(),
            })
            .to_vec();
        let providers = picker(&choices, provider.id(), window, cx);

        let _subscriptions = [
            cx.observe(&review, |_, _, cx| cx.notify()),
            cx.subscribe_in(&prompt, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                // An agent nobody talks to costs nothing: it starts when the user turns to it.
                InputEvent::Focus if this.status == Status::Stopped => this.connect(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&providers, window, |this, _, event, window, cx| {
                let SelectEvent::Confirm(Some(id)) = event else {
                    return;
                };
                if let Some(provider) = Provider::ALL.into_iter().find(|known| known.id() == id) {
                    this.switch(provider, window, cx);
                }
            }),
        ];
        Self {
            root,
            review,
            provider,
            providers,
            status: Status::Stopped,
            messages: Vec::new(),
            prompt,
            scroll: ScrollHandle::new(),
            agent: None,
            settings: Vec::new(),
            pickers: Vec::new(),
            picked: None,
            permissions: Vec::new(),
            answered: 0,
            turn: None,
            sending: None,
            stranger: false,
            carry: false,
            used_up: false,
            console: None,
            login: None,
            _events: Task::ready(()),
            _subscriptions,
        }
    }

    fn note(&mut self, text: String, cx: &mut Context<Self>) {
        self.push(Message::Note(text.into()), cx);
    }

    fn push(&mut self, message: Message, cx: &mut Context<Self>) {
        self.messages.push(message);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Ends the agent process and forgets what it offered.
    fn stop(&mut self, status: Status, window: &mut Window, cx: &mut Context<Self>) {
        self._events = Task::ready(());
        self.sending = None;
        self.agent = None;
        self.settings.clear();
        self.pickers.clear();
        self.picked = None;
        self.permissions.clear();
        self.turn = None;
        self.used_up = false;
        self.console = None;
        self.status = status;
        self.review.update(cx, |review, cx| review.end(window, cx));
        cx.notify();
    }

    fn switch(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        if provider == self.provider {
            return;
        }
        self.stop(Status::Stopped, window, cx);
        self.login = None;
        self.provider = provider;
        Preferences::update(cx, |preferences| preferences.set_provider(provider));
        if !self.messages.is_empty() {
            self.note(format!("Agora com {}.", provider.name()), cx);
        }
        self.connect(window, cx);
    }

    /// Goes on with `provider` where the current agent had to stop.
    fn relay(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        self.providers.update(cx, |providers, cx| {
            providers.set_selected_value(&provider.id().to_string(), window, cx);
        });
        self.switch(provider, window, cx);
        self.carry = self.stranger;
        self.prompt.focus_handle(cx).focus(window, cx);
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(Status::Stopped, window, cx);
        self.messages.clear();
        self.stranger = false;
        self.carry = false;
        self.connect(window, cx);
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.provider.is_console() {
            if !self.provider.is_installed(Some(&self.root)) {
                self.stop(Status::NotInstalled, window, cx);
            }
            return;
        }
        let preferred = Preferences::read(cx).settings(self.provider);
        let session = match agents::start(self.provider, preferred, self.root.clone(), &self.root) {
            Ok(session) => session,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return self.stop(Status::NotInstalled, window, cx);
            }
            Err(error) => {
                self.stop(Status::Stopped, window, cx);
                return self.note(format!("Agente não iniciou: {error}"), cx);
            }
        };
        let mut events = session.events;
        self._events = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let handled =
                    this.update_in(cx, |this, window, cx| this.on_event(event, window, cx));
                if handled.is_err() {
                    return;
                }
            }
        });
        self.agent = Some(session.commands);
        self.status = Status::Starting;
        self.used_up = false;
        self.stranger = self
            .messages
            .iter()
            .any(|message| matches!(message, Message::User(_) | Message::Agent { .. }));
        self.review.read(cx).prepare();
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.prompt.read(cx).value();
        if self.turn.is_some() || text.trim().is_empty() {
            return;
        }
        if self.agent.is_none() {
            self.connect(window, cx);
        }
        if self.agent.is_none() {
            return;
        }
        let ready = self.review.update(cx, |review, cx| review.begin(true, cx));
        let prompt = match self.stranger && self.carry {
            true => with_conversation(&self.messages, &text),
            false => text.to_string(),
        };
        self.sending = Some(cx.spawn_in(window, async move |this, cx| {
            let ready = ready.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = ready {
                    this.note(
                        format!("Este turno não poderá ser revisado nem desfeito: {error}"),
                        cx,
                    );
                }
                if let Some(agent) = &this.agent {
                    // A failure here means the agent ended; its last event reports why.
                    let _ = agent.unbounded_send(Command::Prompt(prompt));
                    this.stranger = false;
                    if this.carry {
                        trophies::record(Deed::Relayed, window, cx);
                    }
                    this.carry = false;
                }
                this.sending = None;
            });
        }));
        self.turn = Some(text.clone());
        self.prompt
            .update(cx, |prompt, cx| prompt.set_value("", window, cx));
        self.push(Message::User(text), cx);
    }

    fn on_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Ready => {
                self.status = Status::Ready;
                cx.notify();
            }
            Event::Settings(settings) => self.show_settings(settings, window, cx),
            Event::Text(text) => {
                if let Some(Message::Agent { view, text: whole }) = self.messages.last_mut() {
                    whole.push_str(&text);
                    view.update(cx, |view, cx| view.push_str(&text, cx));
                    self.scroll.scroll_to_bottom();
                    cx.notify();
                } else {
                    let view = cx.new(|cx| TextViewState::markdown(&text, cx));
                    self.push(Message::Agent { view, text }, cx);
                }
            }
            Event::Tool { id, title, paths } => {
                self.announce(&paths, cx);
                let Some(title) = title.map(SharedString::from) else {
                    return;
                };
                let known = self
                    .messages
                    .iter_mut()
                    .rev()
                    .find_map(|message| match message {
                        Message::Tool { id: known, title } if *known == id => Some(title),
                        _ => None,
                    });
                if let Some(known) = known {
                    *known = title;
                    cx.notify();
                } else {
                    self.push(Message::Tool { id, title }, cx);
                }
            }
            Event::Permission(permission) => {
                self.announce(&permission.paths, cx);
                self.permissions.push(permission);
                cx.notify();
            }
            Event::TurnEnded => {
                self.turn = None;
                self.permissions.clear();
                self.review.update(cx, |review, cx| review.end(window, cx));
                cx.notify();
            }
            Event::Notice(text) => self.note(text, cx),
            Event::LoginRequired => {
                self.restore_prompt(window, cx);
                self.stop(Status::LoginRequired, window, cx);
            }
            Event::Failed(error) => {
                self.restore_prompt(window, cx);
                self.stop(Status::Stopped, window, cx);
                self.used_up = is_limit(&error);
                self.note(format!("Agente encerrou: {error}"), cx);
            }
        }
    }

    /// Gives back a prompt that got no complete answer, unless the user is writing another.
    /// Adds `text` to what the user is writing, who sends it or not.
    pub fn draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt.update(cx, |prompt, cx| {
            let written = prompt.value();
            let text = match written.trim() {
                "" => text.to_string(),
                written => format!("{written}\n\n{text}"),
            };
            prompt.set_value(text, window, cx);
            prompt.focus(window, cx);
        });
        cx.notify();
    }

    fn restore_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.turn.take()
            && self.prompt.read(cx).value().is_empty()
        {
            self.prompt
                .update(cx, |prompt, cx| prompt.set_value(text, window, cx));
        }
    }

    fn show_settings(
        &mut self,
        settings: Vec<Setting>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((kind, value)) = self.picked.take()
            && settings
                .iter()
                .any(|setting| setting.kind == kind && setting.current == value)
        {
            let provider = self.provider;
            Preferences::update(cx, |preferences| preferences.set(provider, kind, &value));
        }
        self.pickers = settings
            .iter()
            .filter(|setting| setting.choices.len() > 1)
            .map(|setting| {
                let kind = setting.kind;
                let picker = picker(&setting.choices, &setting.current, window, cx);
                let subscription = cx.subscribe(&picker, move |this, _, event, _| {
                    let SelectEvent::Confirm(Some(value)) = event else {
                        return;
                    };
                    if let Some(agent) = &this.agent {
                        this.picked = Some((kind, value.clone()));
                        let _ = agent.unbounded_send(Command::Set(kind, value.clone()));
                    }
                });
                (kind, picker, subscription)
            })
            .collect();
        self.settings = settings;
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending.take().is_some() {
            // The agent has not seen the prompt yet, so it is as if it was never sent.
            self.messages.pop();
            self.restore_prompt(window, cx);
            self.review.update(cx, |review, cx| review.end(window, cx));
            return cx.notify();
        }
        // Dropping the pending requests answers them as cancelled.
        self.permissions.clear();
        if let Some(agent) = &self.agent {
            let _ = agent.unbounded_send(Command::Cancel);
        }
        cx.notify();
    }

    fn answer(&mut self, option: String, cx: &mut Context<Self>) {
        if !self.permissions.is_empty() {
            let _ = self.permissions.remove(0).reply.send(option);
            self.answered += 1;
            cx.notify();
        }
    }

    fn announce(&self, paths: &[PathBuf], cx: &mut Context<Self>) {
        self.review.update(cx, |review, _| {
            paths.iter().for_each(|path| review.announce(path));
        });
    }

    /// Opens the agent's own interface. Its changes are followed from each Enter on.
    fn open_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = match self.provider.console(&self.root) {
            Ok(command) => command,
            Err(_) => return self.stop(Status::NotInstalled, window, cx),
        };
        let terminal = match Terminal::spawn(Some(self.root.clone()), Some(command)) {
            Ok(shell) => cx.new(|cx| Terminal::new(shell, cx)),
            Err(error) => {
                return self.note(format!("{} não abriu: {error}", self.provider.name()), cx);
            }
        };
        let subscriptions = [
            cx.subscribe_in(&terminal, window, |this, _, _: &Exited, window, cx| {
                this.stop(Status::Stopped, window, cx);
            }),
            cx.subscribe(&terminal, |this, _, _: &Entered, cx| this.follow(cx)),
        ];
        terminal.focus_handle(cx).focus(window, cx);
        self.console = Some((terminal, subscriptions));
        self.review.read(cx).prepare();
        cx.notify();
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.review.read(cx).following() {
            self.review
                .update(cx, |review, cx| review.begin(false, cx))
                .detach();
        }
    }

    fn start_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = match self.provider.login(&self.root) {
            Ok(command) => command,
            Err(_) => return self.stop(Status::NotInstalled, window, cx),
        };
        let terminal = match Terminal::spawn(Some(self.root.clone()), Some(command)) {
            Ok(shell) => cx.new(|cx| Terminal::new(shell, cx)),
            Err(error) => return self.note(format!("Login não abriu: {error}"), cx),
        };
        let subscription = cx.subscribe_in(&terminal, window, |this, _, exited, window, cx| {
            // After a failure the terminal stays, so its message can be read.
            if let Exited { success: true } = exited {
                this.login = None;
                // Only a new process sees the new account.
                this.stop(Status::Stopped, window, cx);
                this.connect(window, cx);
            }
        });
        terminal.focus_handle(cx).focus(window, cx);
        self.login = Some((terminal, subscription));
        cx.notify();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let busy = self.turn.is_some();
        h_flex()
            .gap_1()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div().w(px(150.)).child(
                    Select::new(&self.providers)
                        .small()
                        .appearance(false)
                        .accessibility_label("Provider")
                        .disabled(busy),
                ),
            )
            .child(div().flex_1())
            .child(
                Button::new("login")
                    .ghost()
                    .small()
                    .icon(Icon::new(Lucide::User))
                    .tooltip("Entrar na conta")
                    .disabled(busy || self.login.is_some() || self.provider.is_console())
                    .on_click(cx.listener(|this, _, window, cx| this.start_login(window, cx))),
            )
            .child(
                Button::new("restart")
                    .ghost()
                    .small()
                    .icon(Icon::new(Lucide::SquarePen))
                    .tooltip("Nova conversa")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
            )
    }

    /// What stands between the user and the agent, with the way past it.
    fn render_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = self.provider.name();
        let panel = card(cx);
        if let Some((terminal, _)) = &self.login {
            return Some(
                panel
                    .child(format!("Entrando no {name} pelo CLI oficial"))
                    .child(div().h(px(280.)).child(terminal.clone()))
                    .child(
                        Button::new("login-close")
                            .self_start()
                            .outline()
                            .small()
                            .label("Fechar login")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.login = None;
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
        }
        if self.used_up {
            let others = Provider::ALL
                .into_iter()
                .filter(|other| *other != self.provider)
                .filter(|other| !other.is_console() && other.is_installed(Some(&self.root)))
                .map(|other| {
                    Button::new(other.id())
                        .outline()
                        .small()
                        .label(other.name())
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.relay(other, window, cx)),
                        )
                });
            let others: Vec<_> = others.collect();
            let text = match others.is_empty() {
                true => format!("A cota do {name} acabou por agora."),
                false => format!("A cota do {name} acabou por agora. Continuar a conversa com:"),
            };
            return Some(
                panel
                    .child(text)
                    .child(h_flex().gap_2().flex_wrap().children(others))
                    .into_any_element(),
            );
        }
        match self.status {
            Status::Starting => Some(
                div()
                    .px_4()
                    .pb_3()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child(format!("Conectando ao {name}…"))
                    .into_any_element(),
            ),
            Status::LoginRequired => Some(
                panel
                    .child(format!("{name} precisa que você entre na sua conta."))
                    .child(
                        Button::new("login-now")
                            .self_start()
                            .primary()
                            .small()
                            .label(format!("Entrar no {name}"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.start_login(window, cx)),
                            ),
                    )
                    .into_any_element(),
            ),
            Status::NotInstalled => {
                let page = self.provider.install_page();
                Some(
                    panel
                        .child(format!("O CLI do {name} não está instalado."))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("install")
                                        .primary()
                                        .small()
                                        .label("Como instalar")
                                        .on_click(move |_, _, cx| cx.open_url(page)),
                                )
                                .child(
                                    Button::new("retry")
                                        .outline()
                                        .small()
                                        .label("Já instalei")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.connect(window, cx);
                                        })),
                                ),
                        )
                        .into_any_element(),
                )
            }
            Status::Stopped | Status::Ready => None,
        }
    }

    fn render_permission(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let permission = self.permissions.first()?;
        let buttons = permission.options.iter().enumerate().map(|(ix, option)| {
            let id = option.id.clone();
            Button::new(("permission", ix))
                .outline()
                .small()
                .label(option.label.clone())
                .when(option.lasting, |button| {
                    button.tooltip(
                        "O agente guarda esta resposta e não pergunta mais por ações deste tipo.",
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| this.answer(id.clone(), cx)))
        });
        let previews = permission.edits.iter().enumerate().map(|(ix, edit)| {
            let name = edit.path.file_name().unwrap_or(edit.path.as_os_str());
            let label = format!("Ver mudança em {}", name.to_string_lossy());
            let edit = edit.clone();
            Button::new(("preview", ix))
                .outline()
                .small()
                .self_start()
                .label(label)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatEvent::Preview(edit.clone()))))
        });
        // The button for an edit already names its file.
        let edited = |path: &PathBuf| permission.edits.iter().any(|edit| edit.path == *path);
        let paths = permission
            .paths
            .iter()
            .filter(|path| !edited(path))
            .map(|path| {
                div()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child(self.place(path))
            });
        let card = card(cx)
            .child(theme::section("Permissão", cx))
            .child(
                div()
                    .id("permission-action")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(cx.theme().mono_font_size)
                    .child(permission.action.clone()),
            )
            .children(paths)
            .children(previews)
            .child(h_flex().gap_2().flex_wrap().children(buttons));
        // The next request in line rises too, so an answer is never given to the wrong one.
        let id = SharedString::from(format!("permission-{}", self.answered));
        Some(motion::rise(id, card))
    }

    /// Inside the open folder a short path is enough; anywhere else, all of it.
    fn place(&self, path: &Path) -> String {
        match path.strip_prefix(&self.root) {
            Ok(inside) if inside.as_os_str().is_empty() => "na pasta aberta".into(),
            Ok(inside) => inside.display().to_string(),
            Err(_) => path.display().to_string(),
        }
    }

    fn picker(&self, wanted: SettingKind) -> Option<&Picker> {
        let (_, picker, _) = self.pickers.iter().find(|(kind, ..)| *kind == wanted)?;
        Some(picker)
    }

    fn select(
        &self,
        kind: SettingKind,
        label: &'static str,
    ) -> Option<Select<SearchableVec<Item>>> {
        Some(
            Select::new(self.picker(kind)?)
                .xsmall()
                .appearance(false)
                .accessibility_label(label)
                .search_placeholder("Buscar")
                .menu_width(px(280.))
                .disabled(self.turn.is_some()),
        )
    }

    /// A few modes fit side by side, where the current one is always in sight.
    fn render_mode(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mode = self
            .settings
            .iter()
            .find(|setting| setting.kind == SettingKind::Mode && setting.choices.len() > 1)?;
        if mode.choices.len() > 3 {
            return Some(self.select(SettingKind::Mode, "Modo")?.into_any_element());
        }
        let busy = self.turn.is_some();
        let choices = mode.choices.iter().enumerate().map(|(ix, choice)| {
            let id = choice.id.clone();
            let button = Button::new(("mode", ix))
                .xsmall()
                .flex_1()
                .h(px(26.))
                .rounded(cx.theme().radius)
                .label(choice.name.clone())
                .disabled(busy);
            let button = if choice.id == mode.current {
                button.primary()
            } else {
                button.ghost().text_color(cx.theme().muted_foreground)
            };
            button.on_click(cx.listener(move |this, _, _, _| {
                if let Some(agent) = &this.agent {
                    let _ = agent.unbounded_send(Command::Set(SettingKind::Mode, id.clone()));
                }
            }))
        });
        Some(
            h_flex()
                .gap_1()
                .p_1()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().border)
                .children(choices)
                .into_any_element(),
        )
    }

    /// Points to the review once there is something to decide.
    fn render_changes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let changes = self.review.read(cx).changes();
        if self.turn.is_some() || changes.is_empty() {
            return None;
        }
        let (added, removed) = changes.iter().fold((0, 0), |(added, removed), change| {
            (added + change.diff.added, removed + change.diff.removed)
        });
        let text = match changes.len() {
            1 => "1 arquivo mudou".to_string(),
            count => format!("{count} arquivos mudaram"),
        };
        let review = self.review.read(cx);
        let quiet = changes
            .iter()
            .filter(|change| review.is_unannounced(&change.path))
            .count();
        let errors = changes.iter().map(|change| review.errors(&change.path));
        let errors: usize = errors.sum();
        Some(motion::rise(
            "changes",
            h_flex()
                .mx_3()
                .mb_3()
                .px_4()
                .py_2()
                .gap_3()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().input)
                .text_size(px(13.))
                .child(
                    v_flex()
                        .child(
                            h_flex()
                                .gap_3()
                                .child(text)
                                .child(counts(added, removed, cx)),
                        )
                        .children((quiet > 0).then(|| {
                            div()
                                .text_size(px(12.))
                                .text_color(theme::faint(cx))
                                .child(match quiet {
                                    1 => "1 que o agente não citou".to_string(),
                                    _ => format!("{quiet} que o agente não citou"),
                                })
                        }))
                        .children((errors > 0).then(|| {
                            div().text_size(px(12.)).text_color(cx.theme().red).child(
                                match errors {
                                    1 => "1 erro nestes arquivos".to_string(),
                                    _ => format!("{errors} erros nestes arquivos"),
                                },
                            )
                        })),
                )
                .child(div().flex_1())
                .child(
                    Button::new("review")
                        .primary()
                        .small()
                        .label("Revisar")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Review))),
                ),
        ))
    }

    /// Every agent and what it costs, while there is no conversation yet.
    fn render_agents(&self, cx: &mut Context<Self>) -> AnyElement {
        let folder = self.root.file_name().unwrap_or(self.root.as_os_str());
        let rows = Provider::ALL.into_iter().map(|provider| {
            let offer = provider.offer();
            let chosen = provider == self.provider;
            let theme = cx.theme();
            let details = chosen.then(|| {
                v_flex()
                    .pt_1()
                    .gap_1()
                    .text_size(px(12.))
                    .text_color(theme.muted_foreground)
                    .child(offer.note)
                    .child(
                        h_flex()
                            .justify_between()
                            .text_color(theme::faint(cx))
                            .child(format!("Conferido em {OFFERS_READ}"))
                            .child(
                                Button::new(("offer", provider as usize))
                                    .ghost()
                                    .xsmall()
                                    .label("Ver no site")
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        cx.open_url(offer.page);
                                    }),
                            ),
                    )
            });
            let content = v_flex()
                .w_full()
                .text_size(px(14.))
                .text_color(theme.foreground)
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::MEDIUM)
                                .child(provider.name()),
                        )
                        .children(offer.free.then(|| {
                            div()
                                .px_1p5()
                                .rounded(px(4.))
                                .border_1()
                                .border_color(theme.input)
                                .text_size(px(10.))
                                .text_color(theme.muted_foreground)
                                .child("grátis")
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::faint(cx))
                        .child(offer.cost),
                )
                .children(details);
            let row = theme::row(
                ("agent", provider as usize),
                format!("Usar {}", provider.name()),
                content,
            )
            .px_3()
            .py_2()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(match chosen {
                true => theme.input,
                false => theme.transparent,
            });
            row.on_click(cx.listener(move |this, _, window, cx| {
                this.providers.update(cx, |providers, cx| {
                    providers.set_selected_value(&provider.id().to_string(), window, cx);
                });
                this.switch(provider, window, cx);
            }))
        });
        v_flex()
            .id("agents")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_3()
            .gap_0p5()
            .child(
                v_flex()
                    .px_3()
                    .pt_3()
                    .pb_3()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Quem vai ajudar?"),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("na pasta {}", folder.to_string_lossy())),
                    ),
            )
            .children(rows)
            .into_any_element()
    }

    /// Offers to tell a new agent what happened before it came.
    fn render_carry(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.stranger || self.turn.is_some() {
            return None;
        }
        let name = self.provider.name();
        Some(
            Checkbox::new("carry")
                .small()
                .checked(self.carry)
                .label(format!("Levar a conversa acima para o {name}"))
                .on_click(cx.listener(|this, carry: &bool, _, cx| {
                    this.carry = *carry;
                    cx.notify();
                })),
        )
    }

    /// The agent's own interface, with the review beside it.
    fn render_console(&self, cx: &mut Context<Self>) -> Div {
        let name = self.provider.name();
        let Some((terminal, _)) = &self.console else {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_4()
                .p_6()
                .child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(13.))
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            "Abre o programa oficial aqui dentro, com o login dele. \
                             A revisão funciona igual.",
                        ),
                )
                .child(
                    Button::new("open-console")
                        .primary()
                        .rounded(theme::pill(cx))
                        .px_5()
                        .label(format!("Abrir {name}"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_console(window, cx))),
                );
        };
        let following = self.review.read(cx).following();
        v_flex()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_h_0().child(terminal.clone()))
            .children(following.then(|| {
                h_flex()
                    .px_4()
                    .py_2()
                    .gap_3()
                    .justify_between()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child("Acompanhando o que muda na pasta")
                    .child(
                        Button::new("collect")
                            .outline()
                            .small()
                            .label("Conferir")
                            .tooltip("Mostrar o que mudou até agora")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.review.update(cx, |review, cx| review.end(window, cx));
                            })),
                    )
            }))
    }

    fn render_composer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let focused = self.prompt.focus_handle(cx).is_focused(window);
        let action = Button::new("send")
            .primary()
            .small()
            .rounded(theme::pill(cx));
        let action = if self.turn.is_some() {
            action
                .icon(Icon::new(Lucide::Square))
                .tooltip("Parar")
                .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx)))
        } else {
            action
                .icon(Icon::new(Lucide::ArrowUp))
                .tooltip("Enviar")
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };
        v_flex()
            .gap_1()
            .p_2()
            .rounded(cx.theme().radius_lg)
            .border_1()
            .border_color(if focused {
                appearance::extras(cx).strong_line
            } else {
                cx.theme().input
            })
            .child(
                Textarea::new(&self.prompt)
                    .aria_label("Mensagem")
                    .appearance(false),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .children(self.select(SettingKind::Model, "Modelo")),
                    )
                    .children(
                        self.select(SettingKind::Effort, "Esforço")
                            .map(|select| div().w(px(84.)).child(select)),
                    )
                    .child(
                        Button::new("duel")
                            .ghost()
                            .small()
                            .icon(Icon::new(Lucide::Swords))
                            .tooltip("Duelo: dois agentes no mesmo pedido")
                            .disabled(self.turn.is_some())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let prompt = this.prompt.read(cx).value().to_string();
                                cx.emit(ChatEvent::Duel(prompt));
                            })),
                    )
                    .child(action),
            )
    }
}

/// Whether an agent's error says that the account has to wait.
fn is_limit(error: &str) -> bool {
    let error = error.to_lowercase();
    [
        "rate limit",
        "rate_limit",
        "ratelimit",
        "usage limit",
        "limit reached",
        "limit exceeded",
        "quota",
        "too many requests",
        "resource_exhausted",
        "insufficient credit",
        "insufficient balance",
    ]
    .iter()
    .any(|sign| error.contains(sign))
}

/// `prompt` after what was said so far, for an agent that was not there.
fn with_conversation(messages: &[Message], prompt: &str) -> String {
    /// Leaves room for the request in small context windows.
    const MAX: usize = 24_000;
    let mut parts = Vec::new();
    let mut size = 0;
    for message in messages.iter().rev() {
        let part = match message {
            Message::User(text) => format!("Pessoa: {text}"),
            Message::Agent { text, .. } => format!("Agente: {text}"),
            Message::Tool { title, .. } => format!("(ferramenta: {title})"),
            Message::Note(_) => continue,
        };
        size += part.len();
        if size > MAX {
            parts.push("(o começo ficou de fora)".to_string());
            break;
        }
        parts.push(part);
    }
    parts.reverse();
    format!(
        "Outro agente trabalhou nesta pasta antes de você. A conversa dele, só como contexto:\n\n\
         {}\n\n---\n\nPedido atual:\n{prompt}",
        parts.join("\n\n")
    )
}

/// Something that needs the user, set apart from the conversation.
fn card(cx: &App) -> Div {
    v_flex()
        .gap_3()
        .mx_3()
        .mb_3()
        .p_4()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().input)
        .text_size(px(13.))
}

fn picker(
    choices: &[Choice],
    current: &str,
    window: &mut Window,
    cx: &mut Context<Chat>,
) -> Picker {
    let selected = choices
        .iter()
        .position(|choice| choice.id == current)
        .map(IndexPath::new);
    // Searching only pays off in long lists.
    let searchable = choices.len() > 8;
    let items: Vec<_> = choices.iter().cloned().map(Item).collect();
    cx.new(|cx| {
        SelectState::new(SearchableVec::new(items), selected, window, cx).searchable(searchable)
    })
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.provider.is_console() && self.status != Status::NotInstalled {
            return v_flex()
                .size_full()
                .text_size(px(14.))
                .child(self.render_header(cx))
                .child(self.render_console(cx))
                .children(self.render_changes(cx));
        }
        let line = cx.theme().input;
        let messages = self.messages.iter().enumerate().map(|(ix, message)| {
            let message = match message {
                Message::User(text) => div()
                    .px_3()
                    .py_2()
                    .rounded(cx.theme().radius_lg)
                    .border_1()
                    .border_color(line)
                    .child(text.clone()),
                Message::Agent { view, .. } => div().child(TextView::new(view).selectable(true)),
                Message::Tool { title: text, .. } | Message::Note(text) => div()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child(text.clone()),
            };
            motion::rise(("message", ix), message)
        });
        let conversation = if self.messages.is_empty() {
            self.render_agents(cx)
        } else {
            v_flex()
                .id("messages")
                .flex_1()
                .min_h_0()
                .p_4()
                .gap_4()
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .children(messages)
                .into_any_element()
        };

        v_flex()
            .size_full()
            .text_size(px(14.))
            .child(self.render_header(cx))
            .child(conversation)
            .children(self.render_permission(cx))
            .children(self.render_status(cx))
            .children(self.render_changes(cx))
            .child(
                v_flex()
                    .gap_2()
                    .px_3()
                    .pb_3()
                    .children(self.render_carry(cx))
                    .child(self.render_composer(window, cx))
                    .children(self.render_mode(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_new_agent_gets_the_end_of_a_long_conversation() {
        let messages = [
            Message::User("primeiro".into()),
            Message::User("x".repeat(23_990).into()),
            Message::Note("aviso da IDE".into()),
            Message::User("último".into()),
        ];
        let prompt = with_conversation(&messages, "continue");
        assert!(prompt.ends_with("Pedido atual:\ncontinue"));
        assert!(prompt.contains("Pessoa: último"));
        assert!(prompt.contains("o começo ficou de fora"));
        assert!(!prompt.contains("primeiro") && !prompt.contains("aviso da IDE"));
    }

    #[core::prelude::v1::test]
    fn tells_a_used_up_account_from_other_errors() {
        assert!(is_limit("Internal error: Rate limit exceeded, retry in 5h"));
        assert!(is_limit("RESOURCE_EXHAUSTED"));
        assert!(!is_limit("connection closed"));
    }
}
