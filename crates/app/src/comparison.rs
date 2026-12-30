//! One file before and after, with the decisions it still needs.

use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff as DiffElement, DiffAnnotation, DiffFile, DiffHunkSeparator, DiffLinePosition, DiffSide,
    DiffState,
};
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::*;
use review::{Change, Contents, Diff, Hunk, Kind, Part, git};

use crate::review::{Review, Source, counts, sign};
use crate::theme;

pub enum ComparisonEvent {
    /// There is nothing left to compare.
    Settled,
    Open(PathBuf),
}

pub struct Comparison {
    path: PathBuf,
    source: Option<Source>,
    review: Entity<Review>,
    kind: Kind,
    diff: Option<Diff>,
    /// The agent's change on screen, which decisions apply to.
    change: Option<Change>,
    /// The reading of the repository on screen.
    reading: Option<usize>,
    state: Entity<DiffState>,
    _load: Task<()>,
    _subscription: Subscription,
}

impl EventEmitter<ComparisonEvent> for Comparison {}

impl Focusable for Comparison {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.state.focus_handle(cx)
    }
}

impl Comparison {
    fn empty(path: PathBuf, review: Entity<Review>, cx: &mut Context<Self>) -> Self {
        Self {
            path,
            source: None,
            kind: Kind::Modified,
            diff: None,
            change: None,
            reading: None,
            state: cx.new(|cx| DiffState::new([], cx)),
            _load: Task::ready(()),
            _subscription: cx.observe(&review, |this, _, cx| this.update(cx)),
            review,
        }
    }

    pub fn new(source: Source, review: Entity<Review>, cx: &mut Context<Self>) -> Self {
        let (Source::Agent(path) | Source::Git(path)) = &source;
        let mut this = Self::empty(path.clone(), review, cx);
        this.source = Some(source);
        this.update(cx);
        this
    }

    /// What an agent asks permission to write, as it describes it.
    pub fn proposed(edit: &agents::Edit, review: Entity<Review>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(edit.path.clone(), review, cx);
        if edit.old.is_none() {
            this.kind = Kind::Created;
        }
        let old = edit.old.as_deref().unwrap_or_default();
        let diff = Diff::new(
            &edit.path.to_string_lossy(),
            old.as_bytes(),
            edit.new.as_bytes(),
        );
        this.show(diff, cx);
        this
    }

    pub fn source(&self) -> Option<&Source> {
        self.source.as_ref()
    }

    pub fn title(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        format!("{} (diff)", name.to_string_lossy())
    }

    /// Follows the review. What is on screen stays until there is something newer.
    fn update(&mut self, cx: &mut Context<Self>) {
        let review = self.review.read(cx);
        match &self.source {
            None => {}
            Some(Source::Agent(path)) => match review.change(path).cloned() {
                None => cx.emit(ComparisonEvent::Settled),
                Some(change) => {
                    if self.change.as_ref() != Some(&change) {
                        self.kind = change.kind;
                        self.show(change.diff.clone(), cx);
                        self.change = Some(change);
                    }
                }
            },
            Some(Source::Git(path)) => match review.git_reading(path) {
                None => cx.emit(ComparisonEvent::Settled),
                Some(reading) if self.reading == Some(reading) => {}
                Some(reading) => {
                    self.reading = Some(reading);
                    let (root, path) = (review.root().to_path_buf(), path.clone());
                    let diff = cx.background_spawn(async move { git::diff(&root, &path) });
                    self._load = cx.spawn(async move |this, cx| {
                        let diff = diff.await;
                        let _ = this.update(cx, |this, cx| {
                            // A file that vanished meanwhile shows up in the next reading.
                            if let Ok(diff) = diff
                                && this.diff.as_ref() != Some(&diff)
                            {
                                this.show(diff, cx);
                            }
                        });
                    });
                }
            },
        }
        cx.notify();
    }

    fn show(&mut self, diff: Diff, cx: &mut Context<Self>) {
        if let Contents::Text(patch) = &diff.contents {
            let files = DiffFile::parse(patch).unwrap_or_default();
            self.state
                .update(cx, |state, cx| state.set_files(files, cx));
        }
        self.diff = Some(diff);
        cx.notify();
    }

    fn decide(&self, accept: bool, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(change) = self.change.clone() {
            self.review.update(cx, |review, cx| match accept {
                true => review.accept(change, part, window, cx),
                false => review.reject(change, part, window, cx),
            });
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let review = self.review.read(cx);
        let locked = review.locked();
        let path = self.path.strip_prefix(review.root()).unwrap_or(&self.path);
        let full = review.root().join(&self.path);
        let (added, removed) = self
            .diff
            .as_ref()
            .map_or((0, 0), |diff| (diff.added, diff.removed));
        let decisions = self.change.as_ref().map(|change| {
            h_flex()
                .gap_2()
                .child(
                    Button::new("reject")
                        .outline()
                        .small()
                        .label("Rejeitar")
                        .tooltip(match change.reversible {
                            true => "Voltar o arquivo ao que era",
                            false => "Sem cópia do arquivo anterior para voltar",
                        })
                        .disabled(locked || !change.reversible)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.decide(false, Part::All, window, cx);
                        })),
                )
                .child(
                    Button::new("accept")
                        .primary()
                        .small()
                        .label("Aceitar")
                        .disabled(locked)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.decide(true, Part::All, window, cx);
                        })),
                )
        });
        h_flex()
            .h(px(44.))
            .flex_shrink_0()
            .px_4()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .text_size(px(13.))
            .child(sign(self.kind, cx))
            .child(div().min_w_0().truncate().child(shown(path)))
            .child(counts(added, removed, cx))
            .child(div().flex_1())
            .children(
                (self.kind != Kind::Deleted && self.source.is_some()).then(|| {
                    Button::new("open-file")
                        .ghost()
                        .small()
                        .label("Abrir arquivo")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ComparisonEvent::Open(full.clone()));
                        }))
                }),
            )
            .children(decisions)
    }

    /// Where each part can be decided on its own: beneath its last changed line.
    fn parts(&self, diff: &Diff, cx: &App) -> Vec<(DiffAnnotation, Hunk)> {
        let decidable = self
            .change
            .as_ref()
            .is_some_and(|change| change.kind == Kind::Modified && change.reversible);
        // With a single part, the buttons for the file already do.
        if !decidable || diff.hunks.len() < 2 {
            return Vec::new();
        }
        let state = self.state.read(cx);
        let Some(file) = state.files().first() else {
            return Vec::new();
        };
        diff.hunks
            .iter()
            .enumerate()
            .map(|(ix, hunk)| {
                let (line, new) = hunk.last_change;
                let side = match new {
                    true => DiffSide::Modified,
                    false => DiffSide::Original,
                };
                let position = DiffLinePosition::new(file.path().clone(), side, line + 1);
                (DiffAnnotation::line(("part", ix), position), hunk.clone())
            })
            .collect()
    }

    fn render_lines(&self, diff: &Diff, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (annotations, hunks): (Vec<_>, Vec<_>) = self.parts(diff, cx).into_iter().unzip();
        let ids: Vec<_> = annotations
            .iter()
            .map(|annotation| annotation.id().clone())
            .collect();
        let locked = self.review.read(cx).locked();
        let this = cx.entity();
        DiffElement::new(&self.state)
            .header_visible(false)
            .hunk_separator(DiffHunkSeparator::Simple)
            .annotations(annotations)
            .render_annotation(move |annotation, _, _| {
                let part = ids.iter().position(|id| id == annotation.id());
                let button = |id: &'static str, label: &'static str, accept: bool| {
                    let ix = part.unwrap_or_default();
                    let (this, hunk) = (this.clone(), hunks.get(ix).cloned());
                    Button::new((id, ix))
                        .outline()
                        .xsmall()
                        .label(label)
                        .disabled(locked)
                        .on_click(move |_, window, cx| {
                            if let Some(hunk) = hunk.clone() {
                                this.update(cx, |this, cx| {
                                    this.decide(accept, Part::Hunk(hunk), window, cx);
                                });
                            }
                        })
                };
                h_flex()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .child(button("reject-part", "Rejeitar trecho", false))
                    .child(button("accept-part", "Aceitar trecho", true))
            })
            .size_full()
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

impl Render for Comparison {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = |text: &'static str| {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(theme::faint(cx))
                .child(text)
                .into_any_element()
        };
        let body = match self.diff.clone() {
            None => div().into_any_element(),
            Some(diff) => match diff.contents {
                Contents::Binary => message("Arquivo binário: não dá para comparar linha a linha."),
                Contents::TooBig => {
                    message("Arquivo grande demais ou sem cópia: não dá para comparar.")
                }
                Contents::Text(_) if diff.hunks.is_empty() => {
                    message("Nenhuma linha diferente: arquivo vazio ou só fim de linha.")
                }
                Contents::Text(_) => self.render_lines(&diff, cx).into_any_element(),
            },
        };
        v_flex()
            .size_full()
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}
