//! What is wrong in the project, as far as the servers know, and a way to hand it over.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::*;
use language::Language;
use lsp_types::DiagnosticSeverity;

use crate::languages::{Languages, Problem, Status, short};
use crate::theme;

/// More rows than this say nothing new.
const MAX_ROWS: usize = 200;
/// An agent does better with a handful at a time, too.
const MAX_ASKED: usize = 30;

pub enum ProblemsEvent {
    /// The user picked a problem, which starts at this byte.
    Open(PathBuf, usize),
    /// A request to correct them, for the user to send.
    Fix(String),
    /// The program of a language is missing, or too old.
    Install(Language, Option<String>),
}

pub struct Problems {
    languages: Entity<Languages>,
    _subscription: Subscription,
}

impl EventEmitter<ProblemsEvent> for Problems {}

impl Problems {
    pub fn new(languages: Entity<Languages>, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&languages, |_, _, cx| cx.notify());
        Self {
            languages,
            _subscription,
        }
    }

    fn fix(&self, cx: &mut Context<Self>) {
        let languages = self.languages.read(cx);
        let folder = languages.folder();
        let all = languages.problems().flat_map(|(path, problems)| {
            let place = place(path, folder);
            problems
                .into_iter()
                .map(move |problem| (place.clone(), problem))
        });
        let request = request(all);
        cx.emit(ProblemsEvent::Fix(request));
    }
}

/// Asks to correct `problems`, with where each one is.
fn request<'a>(problems: impl Iterator<Item = (String, &'a Problem)>) -> String {
    let mut lines = vec!["Corrija estes problemas:".to_string()];
    let mut left = 0;
    for (ix, (place, problem)) in problems.enumerate() {
        if ix >= MAX_ASKED {
            left += 1;
            continue;
        }
        let (line, column) = (problem.start.line + 1, problem.start.character + 1);
        let message = problem
            .message
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let code = problem.code.as_ref();
        let code = code.map(|code| format!(" ({code})")).unwrap_or_default();
        lines.push(format!(
            "- {place}:{line}:{column} {}{code}",
            short(&message, 500)
        ));
    }
    if left > 0 {
        lines.push(format!("E mais {left}, que aparecem depois destes."));
    }
    lines.join("\n")
}

fn place(path: &Path, folder: &Path) -> String {
    let place = path.strip_prefix(folder).unwrap_or(path);
    place.display().to_string().replace('\\', "/")
}

/// `1 erro`, `2 erros e 1 aviso`.
pub fn summary(errors: usize, warnings: usize) -> String {
    let count = |count: usize, one: &str, many: &str| match count {
        1 => format!("1 {one}"),
        _ => format!("{count} {many}"),
    };
    let errors = (errors > 0).then(|| count(errors, "erro", "erros"));
    let warnings = (warnings > 0).then(|| count(warnings, "aviso", "avisos"));
    let parts: Vec<_> = errors.into_iter().chain(warnings).collect();
    parts.join(" e ")
}

impl Problems {
    /// Says that nobody looked, so that an empty list is not taken for good news.
    fn render_unchecked(&self, language: Language, status: Status, cx: &Context<Self>) -> Div {
        let name = language.name();
        let button = Button::new(name).outline().xsmall();
        let install = |old: Option<String>| {
            cx.listener(move |_, _, _, cx| {
                cx.emit(ProblemsEvent::Install(language, old.clone()));
            })
        };
        let (text, button) = match status {
            Status::Starting | Status::Ready(..) => (format!("Conferindo {name}."), None),
            Status::Missing => (
                format!("{name} não foi conferido: falta um programa."),
                Some(button.label("Instalar").on_click(install(None))),
            ),
            Status::Old(version) => (
                format!("{name} não foi conferido: a versão {version} é antiga demais."),
                Some(button.label("Atualizar").on_click(install(Some(version)))),
            ),
            Status::Failed(error) => {
                let retry = cx.listener(move |this: &mut Self, _, _, cx| {
                    this.languages
                        .update(cx, |languages, cx| languages.restart(language, cx));
                });
                (
                    format!("{name} parou: {error}"),
                    Some(button.label("Tentar de novo").on_click(retry)),
                )
            }
        };
        h_flex()
            .px_4()
            .pb_2()
            .gap_2()
            .justify_between()
            .text_size(px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(div().flex_1().min_w_0().child(text))
            .children(button)
    }
}

impl Render for Problems {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let languages = self.languages.read(cx);
        let folder = languages.folder().to_path_buf();
        let (errors, warnings) = languages.count();
        let total = errors + warnings;
        let mut left = MAX_ROWS;
        let mut groups = Vec::new();
        for (path, problems) in languages.problems() {
            if left == 0 {
                break;
            }
            let shown: Vec<Problem> = problems.into_iter().take(left).cloned().collect();
            left -= shown.len();
            groups.push((path.to_path_buf(), shown));
        }
        let mut number = 0usize;
        let groups = groups.into_iter().map(|(path, problems)| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let place = place(path.parent().unwrap_or(&path), &folder);
            let heading = h_flex()
                .px_2()
                .pt_2()
                .pb_1()
                .gap_1p5()
                .child(
                    div()
                        .flex_shrink_0()
                        .font_semibold()
                        .child(name.into_owned()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme::faint(cx))
                        .child(place),
                );
            let rows: Vec<_> = problems
                .into_iter()
                .map(|problem| {
                    number += 1;
                    let (path, start) = (path.clone(), problem.range.start);
                    let label = format!("Ir para: {}", problem.message);
                    theme::row(("problem", number), label, line(&problem, cx)).on_click(
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(ProblemsEvent::Open(path.clone(), start));
                        }),
                    )
                })
                .collect();
            v_flex().child(heading).children(rows)
        });
        let groups: Vec<_> = groups.collect();
        let unchecked = languages.unchecked();
        let left_out = languages.left_out();
        let clean = total == 0 && unchecked.is_empty();
        let unchecked: Vec<_> = unchecked
            .into_iter()
            .map(|(language, status)| self.render_unchecked(language, status, cx))
            .collect();
        let quiet = |text: String| {
            div()
                .px_4()
                .pb_2()
                .text_size(px(12.))
                .text_color(theme::faint(cx))
                .child(text)
        };
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .text_size(px(13.))
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_shrink_0()
                    .px_4()
                    .justify_between()
                    .child(theme::section("Erros e avisos", cx))
                    .children((total > 0).then(|| {
                        Button::new("fix-problems")
                            .ghost()
                            .xsmall()
                            .label("Pedir correção")
                            .tooltip("Escreve o pedido para o agente. Você confere e envia.")
                            .on_click(cx.listener(|this, _, _, cx| this.fix(cx)))
                    })),
            )
            .children(clean.then(|| {
                quiet(
                    "Nenhum erro de TypeScript, JavaScript ou Python nos arquivos abertos nem no \
                     que o agente mudou."
                        .into(),
                )
            }))
            .children(unchecked)
            .children((left_out > 0).then(|| {
                quiet(format!(
                    "O agente mudou arquivos demais: {left_out} não foram conferidos."
                ))
            }))
            .child(
                v_flex()
                    .id("problems")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_3()
                    .children(groups)
                    .children((total > MAX_ROWS).then(|| {
                        div()
                            .px_2()
                            .pt_2()
                            .text_size(px(12.))
                            .text_color(theme::faint(cx))
                            .child(format!("E mais {}.", total - MAX_ROWS))
                    })),
            )
    }
}

fn line(problem: &Problem, cx: &App) -> Div {
    let error = problem.severity == DiagnosticSeverity::ERROR;
    let (icon, color) = match error {
        true => (Lucide::CircleX, cx.theme().red),
        false => (Lucide::TriangleAlert, cx.theme().yellow),
    };
    let (row, column) = (problem.start.line + 1, problem.start.character + 1);
    let place = match &problem.code {
        Some(code) => format!("{row}:{column}  {code}"),
        None => format!("{row}:{column}"),
    };
    // The first line says what is wrong; the rest is how the server found out.
    let message = problem.message.lines().next().unwrap_or_default();
    h_flex()
        .w_full()
        .items_start()
        .gap_2()
        .child(
            div()
                .pt(px(3.))
                .flex_shrink_0()
                .child(Icon::new(icon).with_size(px(13.)).text_color(color)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_color(cx.theme().foreground)
                        .line_clamp(3)
                        .child(message.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme::faint(cx))
                        .child(place),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::summary;

    #[test]
    fn counts_in_words() {
        assert_eq!(summary(1, 0), "1 erro");
        assert_eq!(summary(2, 1), "2 erros e 1 aviso");
        assert_eq!(summary(0, 3), "3 avisos");
        assert_eq!(summary(0, 0), "");
    }
}
