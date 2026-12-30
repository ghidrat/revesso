//! A skill in full, before it goes in or out. An agent obeys this text, so the user sees all of
//! it as it is, without formatting that could hide a part.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme, Disableable, WindowExt, h_flex, v_flex};
use gpui_kit::*;
use skills::{Author, Problem, Text};

use crate::preferences::Preferences;
use crate::{motion, net, project, theme};

/// Longer addresses are cut by some browsers on the way from another program.
const LONGEST_ADDRESS: usize = 1900;

/// The skill was installed.
pub struct Installed;

impl EventEmitter<Installed> for Preview {}

#[derive(Clone)]
pub struct Offer {
    pub name: String,
    pub files: Text,
    /// Known only for skills from the shelf, where the signature was checked.
    pub author: Option<Author>,
    /// Going out to the shelf, instead of coming in.
    pub publish: bool,
}

pub struct Preview {
    offer: Offer,
    /// Already on the shelf, so publishing changes it.
    known: bool,
    project: Option<PathBuf>,
    problems: Vec<Problem>,
    addresses: Vec<String>,
    lines: Vec<(SharedString, bool)>,
    list: ListState,
    for_claude: bool,
}

impl Preview {
    pub fn new(offer: Offer, known: bool, project: Option<PathBuf>) -> Self {
        let mut lines = Vec::new();
        let mut addresses: Vec<String> = Vec::new();
        for (file, text) in &offer.files {
            lines.push((SharedString::from(file.clone()), true));
            lines.extend(text.lines().map(|line| (line.to_string().into(), false)));
            for word in text.split(|char: char| char.is_whitespace() || "<>()[]\"'`".contains(char))
            {
                let known = addresses.iter().any(|known| known == word);
                if word.contains("://") && !known {
                    addresses.push(word.into());
                }
            }
        }
        Self {
            problems: skills::check(&offer.name, &offer.files),
            list: ListState::new(lines.len(), ListAlignment::Top, px(400.)),
            for_claude: agents::Provider::Claude.is_installed(project.as_deref()),
            offer,
            known,
            project,
            addresses,
            lines,
        }
    }

    fn install(&mut self, everywhere: bool, window: &mut Window, cx: &mut Context<Self>) {
        let project = self.project.as_deref().filter(|_| !everywhere);
        let Offer { name, files, .. } = &self.offer;
        match skills::install(files, project, name, self.for_claude) {
            Ok(_) => {
                window.push_notification(format!("{name} instalada."), cx);
                cx.emit(Installed);
            }
            Err(error) => window.push_notification(format!("Não instalou: {error}"), cx),
        }
    }

    fn publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let account = Preferences::read(cx).account();
        let text = self.offer.files.get("SKILL.md");
        let signed = account
            .zip(text)
            .and_then(|(author, text)| skills::sign(text, &author));
        if let Some(text) = signed {
            let file = format!("skills/{}/SKILL.md", self.offer.name);
            send(&file, text, self.known, window, cx);
        }
    }

    fn render_line(&self, ix: usize, cx: &App) -> AnyElement {
        let Some((line, heading)) = self.lines.get(ix) else {
            return div().into_any_element();
        };
        let row = div().px_6().child(line.clone());
        match heading {
            true => row
                .pt_4()
                .pb_1()
                .font_family(cx.theme().font_family.clone())
                .text_size(px(12.))
                .text_color(theme::faint(cx)),
            false => row
                .min_h(px(20.))
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(cx.theme().mono_font_size),
        }
        .into_any_element()
    }
}

/// Opens GitHub's page for proposing `file` to the shelf, or a new version of it if it is
/// `known` there. The user reads and sends it there.
pub fn send(file: &str, text: String, known: bool, window: &mut Window, cx: &mut App) {
    let Some(repository) = project::repository() else {
        return;
    };
    let (page, filled) = address(&repository, file, &text, known);
    cx.write_to_clipboard(ClipboardItem::new_string(text));
    cx.open_url(&page);
    if filled {
        window.push_notification("Confira e envie na página do GitHub que abriu.", cx);
    } else {
        window.push_notification(
            "Texto copiado. Cole na página do GitHub que abriu e envie.",
            cx,
        );
    }
}

/// The page for proposing `file`, and whether the text is already in it.
fn address(repository: &str, file: &str, text: &str, known: bool) -> (String, bool) {
    if known {
        let page = format!("{repository}/edit/main/comunidade/{file}");
        return (project::github(&page), false);
    }
    let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
    let page = project::github(&format!(
        "{repository}/new/main/comunidade/{folder}?filename={}",
        net::encode(name)
    ));
    let filled = format!("{page}&value={}", net::encode(text));
    match filled.len() <= LONGEST_ADDRESS {
        true => (filled, true),
        false => (page, false),
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let account = Preferences::read(cx).account();
        let origin = match (&self.offer.author, self.offer.publish, &account) {
            (_, true, Some(author)) => format!("Vai para a vitrine assinada por {}", author.login),
            (_, true, None) => "Para publicar, vincule sua conta do GitHub no Perfil.".into(),
            (Some(author), ..) => format!("De {} na vitrine", author.login),
            (None, ..) => "De uma pasta do seu computador".into(),
        };
        let warning = |text: String, cx: &App| {
            div()
                .text_size(px(12.))
                .text_color(cx.theme().red)
                .child(text)
        };
        let single = self.offer.files.len() == 1;
        let actions = match self.offer.publish {
            true => h_flex()
                .gap_3()
                .child(
                    Button::new("skill-publish")
                        .primary()
                        .label("Enviar pelo GitHub")
                        .disabled(
                            account.is_none()
                                || !self.problems.is_empty()
                                || !single
                                || project::repository().is_none(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.publish(window, cx))),
                )
                .child(div().text_size(px(12.)).text_color(theme::faint(cx)).child(
                    match (project::repository(), single) {
                        (None, _) => "A vitrine abre quando o projeto estiver no GitHub.",
                        (_, false) => "Skill com mais de um arquivo precisa ir pelo git.",
                        _ => "Abre o navegador com o texto pronto. Você confere e envia.",
                    },
                )),
            false => h_flex()
                .gap_3()
                .children(self.project.is_some().then(|| {
                    Button::new("skill-here")
                        .primary()
                        .label("Instalar neste projeto")
                        .disabled(!self.problems.is_empty())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.install(false, window, cx)),
                        )
                }))
                .child(
                    Button::new("skill-everywhere")
                        .outline()
                        .label("Instalar para todos")
                        .disabled(!self.problems.is_empty())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.install(true, window, cx)),
                        ),
                )
                .child(
                    Checkbox::new("skill-claude")
                        .label("Também no Claude Code")
                        .checked(self.for_claude)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.for_claude = *checked;
                            cx.notify();
                        })),
                ),
        };
        let head = v_flex()
            .gap_2()
            .p_6()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_size(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.offer.name.clone()),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(origin))
            .children((!self.offer.publish).then(|| {
                div()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child("O agente vai obedecer este texto. Leia antes de instalar.")
            }))
            .children((!self.addresses.is_empty()).then(|| {
                div()
                    .text_size(px(12.))
                    .child(format!("Endereços citados: {}", self.addresses.join(", ")))
            }))
            .children(
                self.problems
                    .iter()
                    .take(8)
                    .map(|problem| warning(format!("Recusada. {problem}"), cx)),
            );
        div().size_full().text_size(px(14.)).child(motion::rise(
            "skill",
            v_flex()
                .size_full()
                .child(head)
                .child(
                    list(
                        self.list.clone(),
                        cx.processor(|this, ix, _, cx| this.render_line(ix, cx)),
                    )
                    .flex_1(),
                )
                .child(
                    div()
                        .p_4()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(actions),
                ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn long_texts_stay_out_of_the_address() {
        let page = "https://github.com/a/b/new/main/comunidade/skills/x?filename=SKILL.md";
        let file = "skills/x/SKILL.md";
        assert_eq!(
            address("a/b", file, "oi & tchau", false),
            (format!("{page}&value=oi%20%26%20tchau"), true)
        );
        assert_eq!(
            address("a/b", file, &"é".repeat(2000), false),
            (page.into(), false)
        );
        let (page, filled) = address("a/b", file, "oi", true);
        assert!(page.ends_with("/a/b/edit/main/comunidade/skills/x/SKILL.md") && !filled);
    }
}
