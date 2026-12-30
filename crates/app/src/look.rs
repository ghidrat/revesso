//! The panel that changes the look. Every choice shows at once in the whole app.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::{
    ActiveTheme, Disableable, IndexPath, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::*;

use crate::appearance::{
    self, ACCENTS, Appearance, Color, Corners, GROUNDS, Motion, SIZES, Syntax,
};
use crate::preferences::Preferences;
use crate::theme;
use crate::updates::{self, Status, Updates};

const BEST_FONT: &str = "Automática";

pub struct Look {
    updates: Entity<Updates>,
    ground: Entity<ColorPickerState>,
    accent: Entity<ColorPickerState>,
    fonts: Entity<SelectState<SearchableVec<SharedString>>>,
    _subscriptions: [Subscription; 4],
}

impl Look {
    pub fn new(updates: Entity<Updates>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = appearance::current(cx).clone();
        let mut picker = |color: Color, cx: &mut Context<Self>| {
            cx.new(|cx| ColorPickerState::new(window, cx).default_value(color.hsla()))
        };
        let ground = picker(current.ground, cx);
        let accent = picker(current.accent(), cx);

        let mut names: Vec<SharedString> = vec![BEST_FONT.into()];
        names.extend(
            cx.text_system()
                .all_font_names()
                .into_iter()
                .filter(|name| looks_like_code(name))
                .map(SharedString::from),
        );
        let chosen = current.code_font.as_deref().unwrap_or(BEST_FONT);
        let selected = names
            .iter()
            .position(|name| name == chosen)
            .map(IndexPath::new);
        let fonts = cx.new(|cx| {
            SelectState::new(SearchableVec::new(names), selected, window, cx).searchable(true)
        });

        let _subscriptions = [
            cx.subscribe(&ground, |_, _, event, cx| {
                let ColorPickerEvent::Change(color) = event;
                if let Some(color) = color {
                    let color = Color::from(*color);
                    change(cx, |look| look.ground = color);
                }
            }),
            cx.subscribe(&accent, |_, _, event, cx| {
                let ColorPickerEvent::Change(color) = event;
                if let Some(color) = color {
                    let color = Color::from(*color);
                    change(cx, |look| look.accent = Some(color));
                }
            }),
            cx.subscribe(&fonts, |_, _, event, cx| {
                let SelectEvent::Confirm(Some(name)) = event else {
                    return;
                };
                let font = (name != BEST_FONT).then(|| name.to_string());
                change(cx, |look| look.code_font = font);
            }),
            cx.observe(&updates, |_, _, cx| cx.notify()),
        ];
        Self {
            updates,
            ground,
            accent,
            fonts,
            _subscriptions,
        }
    }

    /// Makes the controls that hold their own value follow the current look.
    fn sync(&self, window: &mut Window, cx: &mut Context<Self>) {
        let current = appearance::current(cx).clone();
        let (ground, accent) = (current.ground.hsla(), current.accent().hsla());
        self.ground
            .update(cx, |picker, cx| picker.set_value(ground, window, cx));
        self.accent
            .update(cx, |picker, cx| picker.set_value(accent, window, cx));
        let font = SharedString::from(current.code_font.unwrap_or_else(|| BEST_FONT.into()));
        self.fonts
            .update(cx, |fonts, cx| fonts.set_selected_value(&font, window, cx));
    }

    fn export(&self, window: &mut Window, cx: &mut Context<Self>) {
        let look = appearance::current(cx).clone();
        let folder = std::env::home_dir().unwrap_or_default();
        let picked = cx.prompt_for_new_path(&folder, Some("aparencia.json"));
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(path))) = picked.await
                && let Err(error) = look.export(&path)
            {
                let _ = cx.update(|window, cx| {
                    window.push_notification(format!("Não exportou: {error}"), cx);
                });
            }
        })
        .detach();
    }

    fn import(&self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Importar aparência".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match Appearance::import(&path) {
                Ok(look) => {
                    look.keep(cx);
                    this.sync(window, cx);
                }
                Err(error) => window.push_notification(format!("Não importou: {error}"), cx),
            });
        })
        .detach();
    }

    /// The version, and how the next one comes.
    fn render_version(&self, cx: &mut Context<Self>) -> Div {
        let version = field("Versão", cx).child(format!("Revesso {}", updates::current()));
        let quiet = |text: String, cx: &App| {
            div()
                .text_size(px(12.))
                .text_color(cx.theme().muted_foreground)
                .child(text)
        };
        if let Some(obstacle) = Updates::obstacle() {
            return version.child(quiet(obstacle.into(), cx));
        }
        let itself = Preferences::read(cx).updates_itself();
        let ways = [(true, "Automática"), (false, "Quando eu pedir")].map(|(way, name)| {
            option(name, name, itself == way).on_click(cx.listener(move |_, _, _, cx| {
                Preferences::update(cx, |preferences| preferences.set_updates_itself(way));
                cx.notify();
            }))
        });
        let updates = self.updates.read(cx);
        let status = match &updates.status {
            Status::Idle => None,
            Status::Looking => Some("Procurando versão nova.".into()),
            Status::Current => Some("É a mais nova.".into()),
            Status::Fetching(version) => Some(format!("Baixando a {version}.")),
            Status::Ready(version) => Some(format!(
                "A {version} já está instalada e entra quando o Revesso abrir de novo."
            )),
            Status::Failed(error) => Some(format!("Não atualizou: {error}")),
        };
        version
            .children(status.map(|text| quiet(text, cx)))
            .child(h_flex().flex_wrap().gap_1().children(ways))
            .child(
                h_flex().child(
                    Button::new("look-for-update")
                        .ghost()
                        .xsmall()
                        .label("Procurar e instalar agora")
                        .disabled(updates.is_busy())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.updates.update(cx, |updates, cx| updates.look(cx));
                        })),
                ),
            )
    }

    fn reset(&self, window: &mut Window, cx: &mut Context<Self>) {
        Appearance::default().keep(cx);
        self.sync(window, cx);
    }
}

fn change(cx: &mut App, change: impl FnOnce(&mut Appearance)) {
    let mut look = appearance::current(cx).clone();
    change(&mut look);
    if look != *appearance::current(cx) {
        look.keep(cx);
    }
}

/// The system does not say which fonts have a fixed width, so their names have to.
fn looks_like_code(name: &str) -> bool {
    let name = name.to_lowercase();
    let words = [
        "mono",
        "code",
        "consol",
        "courier",
        "hack",
        "fixed",
        "typewriter",
        "iosevka",
    ];
    words.iter().any(|word| name.contains(word)) && !name.contains("monotype")
}

fn field(label: &'static str, cx: &App) -> Div {
    v_flex().gap_2().child(
        div()
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(label),
    )
}

/// A round sample of a color; the current one wears a ring.
fn swatch(
    id: impl Into<ElementId>,
    name: &'static str,
    color: Hsla,
    chosen: bool,
    cx: &App,
) -> Button {
    let ring = match chosen {
        true => cx.theme().foreground,
        false => cx.theme().transparent,
    };
    Button::new(id)
        .ghost()
        .size(px(24.))
        .p(px(3.))
        .rounded_full()
        .border_1()
        .border_color(ring)
        .tooltip(name)
        .child(
            div()
                .size(px(16.))
                .rounded_full()
                .border_1()
                .border_color(cx.theme().input)
                .bg(color),
        )
}

fn option(id: impl Into<ElementId>, label: &'static str, chosen: bool) -> Button {
    let button = Button::new(id).small().label(label);
    match chosen {
        true => button.primary(),
        false => button.outline(),
    }
}

impl Render for Look {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = appearance::current(cx).clone();
        let custom_ground = !GROUNDS.iter().any(|(color, _)| *color == look.ground);
        let custom_accent = look
            .accent
            .is_some_and(|accent| !ACCENTS.iter().any(|(color, _)| *color == accent));

        let grounds = GROUNDS.iter().enumerate().map(|(ix, (color, name))| {
            swatch(
                ("ground", ix),
                name,
                color.hsla(),
                look.ground == *color,
                cx,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                change(cx, |look| look.ground = GROUNDS[ix].0);
                this.sync(window, cx);
            }))
        });
        let plain = swatch(
            "accent-plain",
            "Neutro",
            cx.theme().foreground,
            look.accent.is_none(),
            cx,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            change(cx, |look| look.accent = None);
            this.sync(window, cx);
        }));
        let accents = ACCENTS.iter().enumerate().map(|(ix, (color, name))| {
            let chosen = look.accent == Some(*color);
            swatch(("accent", ix), name, color.hsla(), chosen, cx).on_click(cx.listener(
                move |this, _, window, cx| {
                    change(cx, |look| look.accent = Some(ACCENTS[ix].0));
                    this.sync(window, cx);
                },
            ))
        });
        let palettes = Syntax::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, (syntax, name))| {
                let inks = syntax.inks(look.ground);
                option(("syntax", ix), "", false)
                    .ghost()
                    .w_full()
                    .px_2()
                    .accessibility_label(name)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(
                                div()
                                    .text_color(match look.syntax == syntax {
                                        true => cx.theme().foreground,
                                        false => cx.theme().muted_foreground,
                                    })
                                    .child(name),
                            )
                            .child(h_flex().gap_1().children(
                                inks.map(|ink| div().size(px(8.)).rounded_full().bg(ink.hsla())),
                            )),
                    )
                    .on_click(
                        cx.listener(move |_, _, _, cx| change(cx, |look| look.syntax = syntax)),
                    )
            });
        let corners = Corners::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, (corners, name))| {
                option(("corners", ix), name, look.corners == corners).on_click(
                    cx.listener(move |_, _, _, cx| change(cx, |look| look.corners = corners)),
                )
            });
        let motions = Motion::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, (motion, name))| {
                option(("motion", ix), name, look.motion == motion).on_click(
                    cx.listener(move |_, _, _, cx| change(cx, |look| look.motion = motion)),
                )
            });
        let size = look.code_size;

        v_flex()
            .id("look")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().sidebar)
            .text_size(px(13.))
            .p_4()
            .gap_5()
            .child(theme::section("Aparência", cx))
            .child(field("Fundo", cx).child(
                h_flex().gap(px(1.)).children(grounds).child(
                    ColorPicker::new(&self.ground).xsmall().accessibility_label(
                        match custom_ground {
                            true => "Outro fundo, em uso",
                            false => "Outro fundo",
                        },
                    ),
                ),
            ))
            .child(field("Destaque", cx).child(
                h_flex().gap(px(1.)).child(plain).children(accents).child(
                    ColorPicker::new(&self.accent).xsmall().accessibility_label(
                        match custom_accent {
                            true => "Outro destaque, em uso",
                            false => "Outro destaque",
                        },
                    ),
                ),
            ))
            .child(field("Cores do código", cx).child(v_flex().children(palettes)))
            .child(
                field("Fonte do código", cx)
                    .child(
                        Select::new(&self.fonts)
                            .small()
                            .accessibility_label("Fonte do código")
                            .search_placeholder("Buscar"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("smaller")
                                    .outline()
                                    .small()
                                    .label("−")
                                    .tooltip("Diminuir")
                                    .disabled(size <= *SIZES.start())
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        change(cx, |look| look.code_size -= 1);
                                    })),
                            )
                            .child(format!("{size} px"))
                            .child(
                                Button::new("larger")
                                    .outline()
                                    .small()
                                    .label("+")
                                    .tooltip("Aumentar")
                                    .disabled(size >= *SIZES.end())
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        change(cx, |look| look.code_size += 1);
                                    })),
                            ),
                    ),
            )
            .child(field("Cantos", cx).child(h_flex().flex_wrap().gap_1().children(corners)))
            .child(field("Animações", cx).child(h_flex().flex_wrap().gap_1().children(motions)))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new("export")
                            .ghost()
                            .xsmall()
                            .label("Exportar")
                            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                    )
                    .child(
                        Button::new("import")
                            .ghost()
                            .xsmall()
                            .label("Importar")
                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                    )
                    .child(
                        Button::new("reset")
                            .ghost()
                            .xsmall()
                            .label("Restaurar")
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
                    ),
            )
            .child(self.render_version(cx))
    }
}
