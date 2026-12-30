//! The duel: one request, two agents, each in its own copy of the folder, and a map of where
//! they agree. The user takes what is good from either side.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use agents::{Command, Event, Permission, Provider};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{
    ActiveTheme, Disableable, IndexPath, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::*;
use review::duel::{Agreement, Duel, Piece, Version};

use crate::preferences::Preferences;
use crate::review::Review;
use crate::{motion, theme};

/// The changes are in the folder, ready to review.
pub struct Applied;

impl EventEmitter<Applied> for Arena {}

enum Stage {
    Setup,
    Copying,
    Running,
    Comparing,
    Map,
    Applying,
}

#[derive(PartialEq)]
enum State {
    Waiting,
    Working,
    Done,
    Failed(SharedString),
}

struct Side {
    provider: Provider,
    picker: Entity<SelectState<SearchableVec<SharedString>>>,
    state: State,
    agent: Option<UnboundedSender<Command>>,
    permissions: Vec<Permission>,
    /// The latest tool, or the end of what the agent wrote.
    doing: SharedString,
    said: String,
    steps: usize,
    began: Instant,
    took: Option<u64>,
    _events: Task<()>,
    _subscription: Subscription,
}

pub struct Arena {
    review: Entity<Review>,
    prompt: Entity<TextareaState>,
    stage: Stage,
    sides: [Side; 2],
    duel: Option<Arc<Duel>>,
    pieces: Vec<(Piece, Option<usize>)>,
    list: ListState,
    /// Files too big to compare.
    left_out: usize,
    work: Task<()>,
    _subscription: Subscription,
}

fn fighters(project: &Path) -> Vec<Provider> {
    let installed =
        |provider: &Provider| !provider.is_console() && provider.is_installed(Some(project));
    Provider::ALL.into_iter().filter(installed).collect()
}

impl Arena {
    pub fn new(
        prompt: &str,
        review: Entity<Review>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = prompt.to_string();
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 10)
                .placeholder("O que os dois devem fazer")
                .default_value(text)
        });
        let _subscription = cx.subscribe(&prompt, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let known = fighters(review.read(cx).root());
        let first = Some(Preferences::read(cx).provider())
            .filter(|provider| known.contains(provider))
            .or(known.first().copied())
            .unwrap_or(Provider::OpenCode);
        let second = known
            .iter()
            .copied()
            .find(|provider| *provider != first)
            .unwrap_or(first);
        let sides = [(0, first), (1, second)].map(|(lane, provider)| {
            let names: Vec<_> = known
                .iter()
                .map(|provider| SharedString::from(provider.name()))
                .collect();
            let selected = known.iter().position(|known| *known == provider);
            let picker = cx.new(|cx| {
                let selected = selected.map(IndexPath::new);
                SelectState::new(SearchableVec::new(names), selected, window, cx)
            });
            let _subscription = cx.subscribe(&picker, move |this: &mut Self, _, event, cx| {
                let SelectEvent::Confirm(Some(name)) = event else {
                    return;
                };
                if let Some(provider) = Provider::ALL
                    .into_iter()
                    .find(|known| known.name() == name.as_str())
                {
                    this.sides[lane].provider = provider;
                    cx.notify();
                }
            });
            Side {
                provider,
                picker,
                state: State::Waiting,
                agent: None,
                permissions: Vec::new(),
                doing: SharedString::default(),
                said: String::new(),
                steps: 0,
                began: Instant::now(),
                took: None,
                _events: Task::ready(()),
                _subscription,
            }
        });
        Self {
            review,
            prompt,
            stage: Stage::Setup,
            sides,
            duel: None,
            pieces: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            left_out: 0,
            work: Task::ready(()),
            _subscription,
        }
    }

    pub fn has_started(&self) -> bool {
        !matches!(self.stage, Stage::Setup)
    }

    /// Two sides may be the same agent, so the name alone does not tell them apart.
    fn name(&self, lane: usize) -> String {
        let name = self.sides[lane].provider.name();
        match self.sides[0].provider == self.sides[1].provider {
            true => format!("{name} {}", lane + 1),
            false => name.to_string(),
        }
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.read(cx).value().trim().is_empty() {
            return;
        }
        self.stage = Stage::Copying;
        cx.notify();
        let root = self.review.read(cx).root().to_path_buf();
        let copies = cx.background_spawn(async move { Duel::new(&root) });
        self.work = cx.spawn_in(window, async move |this, cx| {
            let copies = copies.await;
            let _ = this.update_in(cx, |this, window, cx| match copies {
                Ok(duel) => {
                    this.duel = Some(Arc::new(duel));
                    this.stage = Stage::Running;
                    this.start_side(0, window, cx);
                    this.start_side(1, window, cx);
                }
                Err(error) => {
                    window.push_notification(format!("Não copiou a pasta: {error}"), cx);
                    this.reset(cx);
                }
            });
        });
    }

    fn start_side(&mut self, lane: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(duel) = &self.duel else {
            return;
        };
        let provider = self.sides[lane].provider;
        let preferred = Preferences::read(cx).settings(provider);
        let folder = duel.folder(lane).to_path_buf();
        let project = self.review.read(cx).root();
        let session = match agents::start(provider, preferred, folder, project) {
            Ok(session) => session,
            Err(error) => {
                return self.finish(lane, State::Failed(error.to_string().into()), window, cx);
            }
        };
        let prompt = self.prompt.read(cx).value().to_string();
        let _ = session.commands.unbounded_send(Command::Prompt(prompt));
        let mut events = session.events;
        let side = &mut self.sides[lane];
        side.agent = Some(session.commands);
        side.state = State::Working;
        side.began = Instant::now();
        side.took = None;
        side.steps = 0;
        side.said.clear();
        side.doing = "Conectando…".into();
        side._events = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                let handled = this.update_in(cx, |this, window, cx| {
                    this.on_event(lane, event, window, cx);
                });
                if handled.is_err() {
                    return;
                }
            }
        });
        cx.notify();
    }

    fn on_event(&mut self, lane: usize, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let side = &mut self.sides[lane];
        match event {
            Event::Ready => side.doing = "Pensando…".into(),
            Event::Text(text) => {
                side.said.push_str(&text);
                let start = side.said.len().saturating_sub(240);
                let start = side.said.ceil_char_boundary(start);
                side.doing = side.said[start..].to_string().into();
            }
            Event::Tool { title, .. } => {
                if let Some(title) = title {
                    side.steps += 1;
                    side.doing = title.into();
                }
            }
            Event::Permission(permission) => side.permissions.push(permission),
            Event::Settings(_) | Event::Notice(_) => {}
            Event::TurnEnded => return self.finish(lane, State::Done, window, cx),
            Event::LoginRequired => {
                let reason = "Falta entrar na conta. Entre pelo chat e tente de novo.";
                return self.finish(lane, State::Failed(reason.into()), window, cx);
            }
            Event::Failed(error) => {
                return self.finish(lane, State::Failed(error.into()), window, cx);
            }
        }
        cx.notify();
    }

    fn finish(&mut self, lane: usize, state: State, window: &mut Window, cx: &mut Context<Self>) {
        let side = &mut self.sides[lane];
        side.took = Some(side.began.elapsed().as_secs());
        side.state = state;
        side.permissions.clear();
        // Ends the process. Its copy of the folder stays until the duel is over.
        side.agent = None;
        cx.notify();
        let working = |side: &Side| matches!(side.state, State::Waiting | State::Working);
        if self.sides.iter().any(working) {
            return;
        }
        if self.sides.iter().any(|side| side.state == State::Done) {
            self.compare(window, cx);
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(duel) = self.duel.clone() else {
            return;
        };
        self.stage = Stage::Comparing;
        let compared = cx.background_spawn(async move { duel.compare() });
        self.work = cx.spawn_in(window, async move |this, cx| {
            let compared = compared.await;
            let _ = this.update_in(cx, |this, window, cx| match compared {
                Ok((pieces, left_out)) => {
                    this.pieces = pieces
                        .into_iter()
                        .map(|piece| {
                            let agreed = piece.agreement() == Agreement::Both;
                            (piece, agreed.then_some(0))
                        })
                        .collect();
                    this.left_out = left_out.len();
                    this.list.reset(this.pieces.len());
                    this.stage = Stage::Map;
                    cx.notify();
                }
                Err(error) => {
                    window.push_notification(format!("Não comparou: {error}"), cx);
                    this.reset(cx);
                }
            });
        });
        cx.notify();
    }

    /// Forgets the answers and goes back to the request.
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.work = Task::ready(());
        for side in &mut self.sides {
            side._events = Task::ready(());
            side.agent = None;
            side.permissions.clear();
            side.state = State::Waiting;
        }
        self.duel = None;
        self.pieces.clear();
        self.list.reset(0);
        self.stage = Stage::Setup;
        cx.notify();
    }

    fn choose(&mut self, choice: impl Fn(&Piece) -> Option<usize>, cx: &mut Context<Self>) {
        for (piece, chosen) in &mut self.pieces {
            // The same text from either side counts as the first.
            *chosen = choice(piece).map(|lane| match piece.agreement() {
                Agreement::Both => 0,
                _ => lane,
            });
        }
        // Rows remember their height, not their content.
        cx.notify();
    }

    fn taken(&self) -> usize {
        self.pieces
            .iter()
            .filter(|(_, choice)| choice.is_some())
            .count()
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(duel) = self.duel.clone() else {
            return;
        };
        if self.review.read(cx).locked() {
            return window.push_notification("Espere o agente do chat terminar.", cx);
        }
        self.stage = Stage::Applying;
        cx.notify();
        let ready = self.review.update(cx, |review, cx| review.begin(false, cx));
        let pieces = self.pieces.clone();
        self.work = cx.spawn_in(window, async move |this, cx| {
            // Without a baseline the change could not be taken back.
            let applied = match ready.await {
                Ok(()) => {
                    cx.background_spawn(async move {
                        duel.apply(&pieces).map_err(|error| error.to_string())
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.review.update(cx, |review, cx| review.end(window, cx));
                match applied {
                    Ok(()) => cx.emit(Applied),
                    Err(error) => {
                        this.stage = Stage::Map;
                        window.push_notification(format!("Não aplicou: {error}"), cx);
                        cx.notify();
                    }
                }
            });
        });
    }

    fn render_setup(&self, cx: &mut Context<Self>) -> AnyElement {
        let empty = self.prompt.read(cx).value().trim().is_empty();
        let picker = |lane: usize| {
            div().flex_1().child(
                Select::new(&self.sides[lane].picker)
                    .accessibility_label(["Primeiro agente", "Segundo agente"][lane]),
            )
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p_8()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(560.))
                    .gap_5()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Duelo"),
                            )
                            .child(div().text_color(cx.theme().muted_foreground).child(
                                "O mesmo pedido para dois agentes, cada um numa cópia da \
                                         pasta. Depois você vê onde concordam e pega o melhor de \
                                         cada um.",
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .child(picker(0))
                            .child(div().text_color(theme::faint(cx)).child("e"))
                            .child(picker(1)),
                    )
                    .child(Textarea::new(&self.prompt).aria_label("Pedido do duelo"))
                    .child(
                        h_flex()
                            .gap_4()
                            .child(
                                Button::new("duel-start")
                                    .primary()
                                    .rounded(theme::pill(cx))
                                    .px_5()
                                    .label("Começar")
                                    .disabled(empty)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.start(window, cx)),
                                    ),
                            )
                            .child(div().text_size(px(12.)).text_color(theme::faint(cx)).child(
                                "Gasta da cota dos dois. Arquivos do .gitignore ficam de fora.",
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_side(&self, lane: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let side = &self.sides[lane];
        let status = match (&side.state, side.took) {
            (State::Waiting, _) => "Esperando".to_string(),
            (State::Working, _) => match side.steps {
                0 => "Trabalhando".into(),
                1 => "Trabalhando · 1 passo".into(),
                steps => format!("Trabalhando · {steps} passos"),
            },
            (State::Done, took) => format!("Terminou em {} s", took.unwrap_or_default()),
            (State::Failed(_), _) => "Parou".into(),
        };
        let text = match &side.state {
            State::Failed(reason) => reason.clone(),
            _ => side.doing.clone(),
        };
        let permission = side.permissions.first().map(|permission| {
            let options = permission.options.iter().enumerate().map(|(ix, option)| {
                let id = option.id.clone();
                Button::new(("duel-permission", lane * 100 + ix))
                    .outline()
                    .small()
                    .label(option.label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let waiting = &mut this.sides[lane].permissions;
                        if !waiting.is_empty() {
                            let _ = waiting.remove(0).reply.send(id.clone());
                        }
                        cx.notify();
                    }))
            });
            v_flex()
                .gap_3()
                .p_3()
                .rounded(cx.theme().radius_lg)
                .border_1()
                .border_color(cx.theme().input)
                .child(theme::section("Permissão", cx))
                .child(
                    div()
                        .id(("duel-action", lane))
                        .max_h(px(160.))
                        .overflow_y_scroll()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(cx.theme().mono_font_size)
                        .child(permission.action.clone()),
                )
                .child(h_flex().gap_2().flex_wrap().children(options))
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .p_5()
            .child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name(lane)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child(status),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(cx.theme().muted_foreground)
                    .child(text),
            )
            .children(permission)
    }

    fn render_running(&self, cx: &mut Context<Self>) -> AnyElement {
        let over = self
            .sides
            .iter()
            .all(|side| matches!(side.state, State::Failed(_)));
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .child(self.render_side(0, cx))
                    .child(div().w(px(1.)).bg(cx.theme().border))
                    .child(self.render_side(1, cx)),
            )
            .child(
                h_flex()
                    .p_4()
                    .gap_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("duel-stop")
                            .outline()
                            .label(match over {
                                true => "Voltar",
                                false => "Parar o duelo",
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                    ),
            )
            .into_any_element()
    }

    /// One mark per piece: full where both agree, a half for each side alone, hollow where they
    /// disagree. What is taken is bright.
    fn render_strip(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let marks = self.pieces.iter().enumerate().map(|(ix, (piece, choice))| {
            let color = match choice {
                Some(_) => cx.theme().primary,
                None => cx.theme().muted_foreground.opacity(0.45),
            };
            let mark = div().w_full().h(px(28.)).rounded(px(1.5));
            let mark = match piece.agreement() {
                Agreement::Both => mark.bg(color),
                Agreement::Only(0) => mark.child(div().h(px(12.)).rounded(px(1.5)).bg(color)),
                Agreement::Only(_) => mark
                    .pt(px(16.))
                    .child(div().h(px(12.)).rounded(px(1.5)).bg(color)),
                Agreement::Conflict => mark.border_1().border_color(color),
            };
            div()
                .id(("duel-mark", ix))
                .flex_1()
                .min_w(px(1.))
                .max_w(px(12.))
                .cursor_pointer()
                .child(mark)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.list.scroll_to_reveal_item(ix);
                    cx.notify();
                }))
        });
        h_flex().w_full().gap(px(2.)).children(marks)
    }

    fn render_piece(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some((piece, choice)) = self.pieces.get(ix) else {
            return div().into_any_element();
        };
        let agreement = piece.agreement();
        let place = match &piece.lines {
            Some(lines) => format!("{}:{}", piece.path.display(), lines.start + 1),
            None => piece.path.display().to_string(),
        };
        let verdict = match agreement {
            Agreement::Both => "Os dois fizeram igual".to_string(),
            Agreement::Only(lane) => format!("Só {}", self.name(lane)),
            Agreement::Conflict => "Discordam".into(),
        };
        let lanes: &[usize] = match agreement {
            Agreement::Both => &[0],
            Agreement::Only(0) => &[0],
            Agreement::Only(_) => &[1],
            Agreement::Conflict => &[0, 1],
        };
        let option = |label: SharedString, value: Option<usize>, id: usize| {
            let button = Button::new(("duel-choice", ix * 4 + id))
                .xsmall()
                .label(label);
            let button = match *choice == value {
                true => button.primary(),
                false => button.outline(),
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                if let Some((_, choice)) = this.pieces.get_mut(ix) {
                    *choice = value;
                    cx.notify();
                }
            }))
        };
        let mut options = vec![option("Deixar como era".into(), None, 0)];
        for lane in lanes {
            let label = match agreement {
                Agreement::Both => "Usar".into(),
                _ => format!("Usar {}", self.name(*lane)).into(),
            };
            options.push(option(label, Some(*lane), lane + 1));
        }

        let theme = cx.theme();
        let (red, green) = (theme.red, theme.green);
        let block = |text: &str, sign: &'static str, color: Hsla| {
            const MOST: usize = 60;
            let count = text.lines().count();
            let mut lines: Vec<_> = text
                .lines()
                .take(MOST)
                .map(|line| format!("{sign} {line}"))
                .collect();
            if count > MOST {
                lines.push(format!("… mais {} linhas", count - MOST));
            }
            div()
                .px_3()
                .py_1()
                .bg(color.opacity(0.1))
                .child(lines.join("\n"))
        };
        let versions = lanes.iter().map(|lane| {
            let version = match &piece.after[*lane] {
                Version::Text(text) if text.is_empty() => div()
                    .px_3()
                    .py_1()
                    .text_color(theme.muted_foreground)
                    .child("(apaga estas linhas)"),
                Version::Text(text) => block(text, "+", green),
                Version::Binary(bytes) => div()
                    .px_3()
                    .py_1()
                    .child(format!("arquivo binário, {} bytes", bytes.len())),
                Version::Deleted => div().px_3().py_1().child("(apaga o arquivo)"),
                Version::Same => div(),
            };
            v_flex()
                .children((agreement == Agreement::Conflict).then(|| {
                    div()
                        .px_3()
                        .pt_2()
                        .text_size(px(11.))
                        .font_family(theme.font_family.clone())
                        .text_color(theme.muted_foreground)
                        .child(self.name(*lane))
                }))
                .child(version)
        });
        div()
            .px_5()
            .pb_4()
            .child(
                v_flex()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .gap_3()
                            .px_3()
                            .py_2()
                            .text_size(px(12.))
                            .child(div().child(place))
                            .child(
                                div()
                                    .flex_1()
                                    .text_color(theme.muted_foreground)
                                    .child(verdict),
                            )
                            .child(h_flex().gap_1().children(options)),
                    )
                    .child(
                        v_flex()
                            .border_t_1()
                            .border_color(theme.border)
                            .font_family(theme.mono_font_family.clone())
                            .text_size(theme.mono_font_size)
                            .children(
                                (!piece.before.is_empty()).then(|| block(&piece.before, "−", red)),
                            )
                            .children(versions),
                    ),
            )
            .into_any_element()
    }

    fn render_map(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = |wanted: fn(Agreement) -> bool| {
            self.pieces
                .iter()
                .filter(|(piece, _)| wanted(piece.agreement()))
                .count()
        };
        let both = count(|agreement| agreement == Agreement::Both);
        let first = count(|agreement| agreement == Agreement::Only(0));
        let second = count(|agreement| agreement == Agreement::Only(1));
        let conflicts = count(|agreement| agreement == Agreement::Conflict);
        let mut notes = vec![
            format!("{both} em comum"),
            format!("{first} só {}", self.name(0)),
            format!("{second} só {}", self.name(1)),
            match conflicts {
                1 => "1 discordância".into(),
                _ => format!("{conflicts} discordâncias"),
            },
        ];
        if self.left_out > 0 {
            notes.push(format!("{} acima de 8 MB fora do mapa", self.left_out));
        }
        for lane in [0, 1] {
            if matches!(self.sides[lane].state, State::Failed(_)) {
                notes.push(format!("{} não terminou", self.name(lane)));
            }
        }
        let taken = self.taken();
        let busy = matches!(self.stage, Stage::Applying);
        let sides = [0, 1].map(|lane| {
            Button::new(("duel-all", lane))
                .outline()
                .small()
                .label(format!("Tudo do {}", self.name(lane)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.choose(
                        |piece| (piece.after[lane] != Version::Same).then_some(lane),
                        cx,
                    );
                }))
        });
        if self.pieces.is_empty() {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_4()
                .child("Nenhum dos dois mudou arquivos.")
                .child(
                    Button::new("duel-again")
                        .outline()
                        .label("Voltar")
                        .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                )
                .into_any_element();
        }
        v_flex()
            .size_full()
            .child(
                v_flex().gap_3().p_5().child(self.render_strip(cx)).child(
                    div()
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(notes.join(" · ")),
                ),
            )
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, _, cx| this.render_piece(ix, cx)),
                )
                .flex_1(),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .p_4()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("duel-agreed")
                            .outline()
                            .small()
                            .label("Só o que concordam")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.choose(
                                    |piece| (piece.agreement() == Agreement::Both).then_some(0),
                                    cx,
                                );
                            })),
                    )
                    .children(sides)
                    .child(div().flex_1())
                    .child(
                        Button::new("duel-reset")
                            .ghost()
                            .small()
                            .label("Descartar")
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
                    )
                    .child(
                        Button::new("duel-apply")
                            .primary()
                            .small()
                            .label(match taken {
                                1 => "Aplicar 1 trecho".to_string(),
                                _ => format!("Aplicar {taken} trechos"),
                            })
                            .disabled(busy || taken == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Arena {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, content) = match self.stage {
            Stage::Setup => ("duel-setup", self.render_setup(cx)),
            Stage::Copying => ("duel-copying", waiting("Copiando a pasta…", cx)),
            Stage::Running => ("duel-running", self.render_running(cx)),
            Stage::Comparing => ("duel-comparing", waiting("Comparando as respostas…", cx)),
            Stage::Map | Stage::Applying => ("duel-map", self.render_map(cx)),
        };
        div()
            .size_full()
            .text_size(px(14.))
            .child(motion::rise(id, div().size_full().child(content)))
    }
}

fn waiting(text: &'static str, cx: &App) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}
