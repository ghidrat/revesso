//! Who the user is: name, mark, badges and the rest of the community.

use std::fmt::Write as _;
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use skills::{Person, Profile, Shelf};

use crate::community::{Community, Fetch, Link};
use crate::preferences::Preferences;
use crate::stitch::{self, Face, SIDE};
use crate::trophies::{BADGES, Badge, Source};
use crate::{brand, motion, preview, project, theme};

pub struct ProfilePage {
    community: Entity<Community>,
    name: Entity<InputState>,
    bio: Entity<InputState>,
    /// Whether the user is stitching their mark.
    stitching: bool,
    _subscriptions: [Subscription; 3],
}

/// The user's mark, or one made up for them.
fn mark(profile: &Profile, account: Option<u64>) -> u64 {
    match profile.mark {
        0 => stitch::made_up(account.unwrap_or_default()),
        mark => mark,
    }
}

impl ProfilePage {
    pub fn new(community: Entity<Community>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profile = Preferences::read(cx).profile();
        let mut input = |text: String, hint: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let name = input(profile.name, "Seu nome");
        let bio = input(profile.bio, "Uma frase sobre você");
        let keep = |this: &mut Self, _, event: &InputEvent, cx: &mut Context<Self>| match event {
            InputEvent::Blur | InputEvent::PressEnter { .. } => this.keep(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        };
        let _subscriptions = [
            cx.subscribe(&name, keep),
            cx.subscribe(&bio, keep),
            cx.observe(&community, |_, _, cx| cx.notify()),
        ];
        Self {
            community,
            name,
            bio,
            stitching: false,
            _subscriptions,
        }
    }

    /// The profile as it is on screen.
    fn profile(&self, cx: &App) -> Profile {
        Profile {
            name: self.name.read(cx).value().trim().into(),
            bio: self.bio.read(cx).value().trim().into(),
            mark: Preferences::read(cx).profile().mark,
        }
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        let profile = self.profile(cx);
        Preferences::update(cx, |preferences| preferences.set_profile(&profile));
        cx.notify();
    }

    fn set_mark(&mut self, mark: u64, cx: &mut Context<Self>) {
        let profile = Profile {
            mark,
            ..self.profile(cx)
        };
        Preferences::update(cx, |preferences| preferences.set_profile(&profile));
        cx.notify();
    }

    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep(cx);
        let Some(author) = Preferences::read(cx).account() else {
            return;
        };
        let mut profile = self.profile(cx);
        profile.mark = mark(&profile, Some(author.id));
        if let Some(problem) = profile.problem() {
            return window.push_notification(format!("Não dá para publicar: {problem}."), cx);
        }
        let known = self.community.read(cx).shelf();
        let known = known.is_some_and(|shelf| shelf.person(author.id).is_some());
        let file = format!("pessoas/{}.md", author.login.to_lowercase());
        preview::send(&file, profile.to_text(&author), known, window, cx);
    }

    fn save_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keep(cx);
        let account = Preferences::read(cx).account();
        let id = account.as_ref().map(|account| account.id);
        let shelf = self.community.read(cx).shelf().cloned();
        let earned: Vec<_> = BADGES
            .iter()
            .filter(|badge| {
                let (count, needed) = badge.progress(id, shelf.as_deref(), cx);
                count >= needed
            })
            .collect();
        let profile = self.profile(cx);
        let mark = mark(&profile, id);
        let accent = cx.theme().primary;
        let card = card(&profile, mark, &earned, accent.to_rgb());
        let renderer = cx.svg_renderer();
        let folder = std::env::home_dir().unwrap_or_default();
        let picked = cx.prompt_for_new_path(&folder, Some("cartao.png"));
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let saved = cx
                .background_spawn(async move { save_picture(&renderer, &card, &path) })
                .await;
            let _ = cx.update(|window, cx| match saved {
                Ok(()) => window.push_notification("Cartão salvo.", cx),
                Err(error) => window.push_notification(format!("Não salvou: {error}"), cx),
            });
        })
        .detach();
    }

    fn render_stitching(&self, mark: u64, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let cell = px(20.);
        let color = cx.theme().primary;
        let line = cx.theme().border;
        let rows = (0..SIDE).map(|y| {
            let cells = (0..SIDE).map(|x| {
                let on = mark & stitch::bit(x, y) != 0;
                Button::new(("stitch", y * SIDE + x))
                    .ghost()
                    .size(cell)
                    .p_0()
                    .rounded(px(0.))
                    .border_1()
                    .border_color(line)
                    .accessibility_label(format!("Ponto {} da linha {}", x + 1, y + 1))
                    .children(on.then(|| {
                        // One stitch as big as a whole cloth, cut to its first cell.
                        div()
                            .size(cell - px(2.))
                            .overflow_hidden()
                            .child(div().flex_none().child(stitch::stitched(
                                stitch::bit(0, 0),
                                Face::Front,
                                (cell - px(2.)) * SIDE as f32,
                                color,
                            )))
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_mark(mark ^ stitch::bit(x, y), cx);
                    }))
            });
            h_flex().children(cells)
        });
        v_flex().gap_2().child(v_flex().children(rows)).child(
            h_flex()
                .gap_1()
                .child(
                    Button::new("mark-new")
                        .outline()
                        .xsmall()
                        .label("Sortear")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_mark(stitch::made_up(mark), cx);
                        })),
                )
                .child(
                    Button::new("mark-done")
                        .primary()
                        .xsmall()
                        .label("Pronto")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.stitching = false;
                            cx.notify();
                        })),
                ),
        )
    }

    fn render_account(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let quiet = |text: SharedString, cx: &App| {
            div()
                .text_size(px(12.))
                .text_color(theme::faint(cx))
                .child(text)
        };
        let row = h_flex().gap_3().flex_wrap();
        if let Some(account) = Preferences::read(cx).account() {
            let open = project::repository().is_some();
            return row
                .child(
                    Button::new("profile-publish")
                        .primary()
                        .small()
                        .label("Publicar perfil")
                        .disabled(!open)
                        .on_click(cx.listener(|this, _, window, cx| this.publish(window, cx))),
                )
                .child(quiet(format!("GitHub: {}", account.login).into(), cx))
                .child(
                    Button::new("unlink")
                        .ghost()
                        .xsmall()
                        .label("Desvincular")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.community
                                .update(cx, |community, cx| community.unlink(cx));
                        })),
                );
        }
        let link = |label: &'static str, cx: &mut Context<Self>| {
            Button::new("link")
                .primary()
                .small()
                .label(label)
                .disabled(project::github_client().is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.community
                        .update(cx, |community, cx| community.link(cx));
                }))
        };
        match &self.community.read(cx).link {
            Link::Off if project::github_client().is_none() => {
                row.child(link("Vincular GitHub", cx)).child(quiet(
                    "Falta o client id do app no GitHub. O README diz como criar.".into(),
                    cx,
                ))
            }
            Link::Off => row.child(link("Vincular GitHub", cx)).child(quiet(
                "Só confirma quem você é. Não pede nenhuma permissão.".into(),
                cx,
            )),
            Link::Asking => row.child(quiet("Falando com o GitHub…".into(), cx)),
            Link::Failed(error) => {
                let error = error.clone();
                row.child(link("Tentar de novo", cx))
                    .child(quiet(error, cx))
            }
            Link::Waiting { code, page } => {
                let (code, page) = (code.clone(), page.clone());
                row.child(
                    div()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(code.clone()),
                )
                .child(
                    Button::new("link-open")
                        .primary()
                        .small()
                        .label("Copiar e abrir o GitHub")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(code.to_string()));
                            cx.open_url(&page);
                        }),
                )
                .child(
                    Button::new("link-stop")
                        .ghost()
                        .small()
                        .label("Cancelar")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.community
                                .update(cx, |community, cx| community.cancel_link(cx));
                        })),
                )
                .child(quiet("Digite o código na página e confirme.".into(), cx))
            }
        }
    }

    fn render_badges(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let account = Preferences::read(cx).account().map(|account| account.id);
        let shelf = self.community.read(cx).shelf().cloned();
        let color = cx.theme().primary;
        let back = theme::faint(cx).opacity(0.6);
        let group = |title: &'static str, note: &'static str, wanted: fn(&Source) -> bool| {
            let badges = BADGES
                .iter()
                .enumerate()
                .filter(|(_, badge)| wanted(&badge.source))
                .map(|(ix, badge)| {
                    let (count, needed) = badge.progress(account, shelf.as_deref(), cx);
                    let earned = count >= needed;
                    let art = match earned {
                        true => stitch::embroider(("badge", ix), badge.art, px(56.), color)
                            .into_any_element(),
                        false => stitch::stitched(badge.art, Face::Back, px(56.), back)
                            .into_any_element(),
                    };
                    let below = match earned || needed == 1 {
                        true => badge.how.to_string(),
                        false => format!("{} ({count} de {needed})", badge.how),
                    };
                    v_flex()
                        .w(px(132.))
                        .gap_2()
                        .child(art)
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(match earned {
                                    true => cx.theme().foreground,
                                    false => cx.theme().muted_foreground,
                                })
                                .child(badge.name),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::faint(cx))
                                .child(below),
                        )
                });
            v_flex()
                .gap_4()
                .child(
                    h_flex().gap_3().child(theme::section(title, cx)).child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::faint(cx))
                            .child(note),
                    ),
                )
                .child(h_flex().flex_wrap().items_start().gap_5().children(badges))
        };
        v_flex()
            .gap_8()
            .child(group(
                "Do seu jeito de trabalhar",
                "Contadas neste computador, só para você.",
                |source| matches!(source, Source::Here(..)),
            ))
            .child(group(
                "Da comunidade",
                "Saem da vitrine pública, qualquer um confere.",
                |source| !matches!(source, Source::Here(..)),
            ))
    }

    fn render_people(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        project::repository()?;
        let community = self.community.read(cx);
        let busy = matches!(community.fetch, Fetch::Busy);
        let shelf = community.shelf().cloned();
        let status = match (&community.fetch, &shelf) {
            (Fetch::Busy, _) => Some("Buscando…".into()),
            (Fetch::Failed(error), _) => Some(error.clone()),
            (_, Some(shelf)) if shelf.people.is_empty() => Some("Ninguém ainda.".into()),
            (_, None) => Some("Quem mais usa e publica.".into()),
            _ => None,
        };
        let label = if shelf.is_some() {
            "Atualizar"
        } else {
            "Buscar"
        };
        let people = shelf.iter().flat_map(|shelf| {
            shelf
                .people
                .iter()
                .take(200)
                .map(|person| render_person(person, shelf, cx))
        });
        Some(
            v_flex()
                .gap_3()
                .child(
                    h_flex().gap_3().child(theme::section("Pessoas", cx)).child(
                        Button::new("people-fetch")
                            .ghost()
                            .xsmall()
                            .label(label)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.community
                                    .update(cx, |community, cx| community.fetch(cx));
                            })),
                    ),
                )
                .children(status.map(|text: SharedString| {
                    div()
                        .text_size(px(12.))
                        .text_color(theme::faint(cx))
                        .child(text)
                }))
                .child(v_flex().children(people)),
        )
    }
}

fn render_person(person: &Person, shelf: &Shelf, cx: &App) -> impl IntoElement + use<> {
    let id = person.author.id;
    let page = project::github(&person.author.login);
    let skills = match shelf.skills_by(id) {
        0 => String::new(),
        1 => "1 skill".into(),
        skills => format!("{skills} skills"),
    };
    let badges = BADGES
        .iter()
        .enumerate()
        .filter(|(_, badge)| badge.is_public_for(id, shelf))
        .map(|(ix, badge)| {
            let name = badge.name;
            div()
                .id(("person-badge", ix))
                .child(stitch::stitched(
                    badge.art,
                    Face::Front,
                    px(20.),
                    cx.theme().muted_foreground,
                ))
                .tooltip(move |window, cx| Tooltip::new(name).build(window, cx))
        });
    let content = h_flex()
        .w_full()
        .gap_4()
        .text_color(cx.theme().foreground)
        .child(stitch::stitched(
            person.mark,
            Face::Front,
            px(36.),
            cx.theme().primary,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .child(
                    h_flex().gap_2().child(person.name.clone()).child(
                        div()
                            .text_color(theme::faint(cx))
                            .child(person.author.login.clone()),
                    ),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(cx.theme().muted_foreground)
                        .child(person.bio.clone()),
                ),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme::faint(cx))
                .child(skills),
        )
        .child(h_flex().gap_2().children(badges));
    theme::row(
        ("person", id as usize),
        format!("Abrir o GitHub de {}", person.name),
        content,
    )
    .on_click(move |_, _, cx| cx.open_url(&page))
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn stitches(pattern: u64, face: Face, (x, y): (f32, f32), side: f32, color: &str) -> String {
    let mut path = String::new();
    for [(x1, y1), (x2, y2)] in stitch::lines(pattern, face, side) {
        let _ = write!(path, "M{} {}L{} {}", x + x1, y + y1, x + x2, y + y2);
    }
    let width = side / SIDE as f32 * 0.2;
    format!("<path d=\"{path}\" stroke=\"{color}\" stroke-width=\"{width}\" fill=\"none\"/>")
}

/// A picture of the profile to share, in the size social networks ask for.
fn card(profile: &Profile, mark: u64, badges: &[&Badge], accent: Rgba) -> String {
    let channel = |value: f32| (value * 255.).round() as u8;
    let accent = format!(
        "#{:02x}{:02x}{:02x}",
        channel(accent.r),
        channel(accent.g),
        channel(accent.b)
    );
    let mut picture = String::from(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1200\" height=\"630\" \
         font-family=\"Inter, 'Segoe UI', sans-serif\"><rect width=\"1200\" height=\"630\" \
         fill=\"#0a0a0a\"/>",
    );
    picture += &stitches(mark, Face::Front, (80., 88.), 256., &accent);
    let name = match profile.name.is_empty() {
        true => "Sem nome",
        false => &profile.name,
    };
    let _ = write!(
        picture,
        "<text x=\"400\" y=\"190\" font-size=\"64\" font-weight=\"600\" fill=\"#fafafa\">{}</text>",
        escaped(name)
    );
    // SVG text does not wrap by itself.
    let mut lines = vec![String::new()];
    for word in profile.bio.split_whitespace() {
        let last = lines.last_mut().expect("there is always a line");
        if last.chars().count() + word.chars().count() > 44 {
            lines.push(word.into());
        } else {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(word);
        }
    }
    for (ix, line) in lines.iter().take(4).enumerate() {
        let _ = write!(
            picture,
            "<text x=\"400\" y=\"{}\" font-size=\"30\" fill=\"#a3a3a3\">{}</text>",
            246 + ix * 42,
            escaped(line)
        );
    }
    for (ix, badge) in badges.iter().take(8).enumerate() {
        let x = 80. + ix as f32 * 100.;
        picture += &stitches(badge.art, Face::Front, (x, 462.), 72., "#fafafa");
    }
    for piece in brand::PIECES {
        let points: Vec<_> = piece
            .iter()
            .map(|(x, y)| format!("{},{}", 960. + x * 0.75, 474. + y * 0.75))
            .collect();
        let _ = write!(
            picture,
            "<polygon points=\"{}\" fill=\"#fafafa\"/>",
            points.join(" ")
        );
    }
    let _ = write!(
        picture,
        "<text x=\"1020\" y=\"511\" font-size=\"36\" font-weight=\"600\" fill=\"#fafafa\">{}</text>",
        brand::NAME
    );
    picture + "</svg>"
}

fn save_picture(renderer: &SvgRenderer, card: &str, path: &Path) -> std::io::Result<()> {
    let drawn = renderer
        .render_single_frame(card.as_bytes(), 1.)
        .map_err(std::io::Error::other)?;
    let size = drawn.size(0);
    let mut pixels = drawn.as_bytes(0).unwrap_or_default().to_vec();
    // The screen takes blue first, pictures take red first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::save_buffer_with_format(
        path,
        &pixels,
        size.width.0 as u32,
        size.height.0 as u32,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(std::io::Error::other)
}

impl Render for ProfilePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let account = Preferences::read(cx).account().map(|account| account.id);
        let mark = mark(&Preferences::read(cx).profile(), account);
        let emblem = match self.stitching {
            true => self.render_stitching(mark, cx).into_any_element(),
            false => Button::new("mark")
                .ghost()
                .size(px(160.))
                .p_0()
                .rounded(px(0.))
                .tooltip("Bordar sua marca")
                .child(stitch::embroider(
                    "mark-art",
                    mark,
                    px(160.),
                    cx.theme().primary,
                ))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stitching = true;
                    // From here on it is theirs, even if they keep it as it is.
                    this.set_mark(mark, cx);
                }))
                .into_any_element(),
        };
        let head = h_flex().items_start().gap_8().child(emblem).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .child(Input::new(&self.name).large().aria_label("Nome"))
                .child(Input::new(&self.bio).aria_label("Frase"))
                .child(self.render_account(cx))
                .child(
                    h_flex().child(
                        Button::new("card")
                            .outline()
                            .small()
                            .label("Salvar cartão")
                            .tooltip("Uma imagem do perfil para postar")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_card(window, cx)),
                            ),
                    ),
                ),
        );
        div()
            .id("profile")
            .size_full()
            .overflow_y_scroll()
            .text_size(px(14.))
            .child(motion::rise(
                "profile-content",
                v_flex()
                    .w_full()
                    .max_w(px(820.))
                    .mx_auto()
                    .p_8()
                    .gap_10()
                    .child(head)
                    .child(self.render_badges(cx))
                    .children(self.render_people(cx)),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[core::prelude::v1::test]
    fn the_card_becomes_a_picture() {
        let profile = Profile {
            name: "Ana <&> Bia".into(),
            bio: "Faço jogos pequenos e gosto de código que dá para ler em voz alta.".into(),
            mark: 0,
        };
        let badges: Vec<_> = BADGES.iter().collect();
        let accent = rgb(0xf5a524);
        let card = card(&profile, stitch::made_up(8), &badges, accent);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("cartao.png");
        save_picture(&SvgRenderer::new(Arc::new(theme::Assets)), &card, &path).unwrap();
        let picture = image::open(&path).unwrap().to_rgb8();
        // Twice the size of the drawing, to stay sharp.
        assert_eq!(picture.dimensions(), (2400, 1260));
        assert_eq!(picture.get_pixel(2, 2).0, [10, 10, 10]);
        // The mark is in the accent color, with red where red belongs.
        assert!(picture.pixels().any(|pixel| pixel.0 == [0xf5, 0xa5, 0x24]));
        if let Some(kept) = std::env::var_os("KEEP_CARD") {
            std::fs::copy(&path, kept).unwrap();
        }
    }
}
