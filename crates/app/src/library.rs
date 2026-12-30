//! The side panel with the skills: those the agents see here, and those on the public shelf.

use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Sizable, WindowExt, h_flex, v_flex,
};
use gpui_kit::*;
use skills::{Place, Skill};

use crate::community::{Community, Fetch};
use crate::preferences;
use crate::preview::Offer;
use crate::trophies::{self, Deed};
use crate::{project, theme};

pub enum LibraryEvent {
    Edit(PathBuf),
    Preview(Offer),
}

impl EventEmitter<LibraryEvent> for Library {}

pub struct Library {
    project: Option<PathBuf>,
    community: Entity<Community>,
    skills: Vec<Skill>,
    /// Present while the user names a new skill.
    new: Option<(Entity<InputState>, Subscription)>,
    search: Entity<InputState>,
    reading: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl Library {
    pub fn new(
        project: Option<PathBuf>,
        community: Entity<Community>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Procurar na vitrine"));
        let _subscriptions = [
            cx.subscribe(&search, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe(&community, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            project,
            community,
            skills: Vec::new(),
            new: None,
            search,
            reading: Task::ready(()),
            _subscriptions,
        };
        this.refresh(cx);
        this
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let project = self.project.clone();
        let found = cx.background_spawn(async move { skills::find(project.as_deref()) });
        self.reading = cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if this.skills != found {
                    this.skills = found;
                    cx.notify();
                }
            });
        });
    }

    fn start_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("nome-da-skill"));
        let subscription =
            cx.subscribe_in(&name, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.create(window, cx),
                InputEvent::Blur => {
                    this.new = None;
                    cx.notify();
                }
                _ => {}
            });
        name.focus_handle(cx).focus(window, cx);
        self.new = Some((name, subscription));
        cx.notify();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, _)) = &self.new else {
            return;
        };
        let name = name.read(cx).value().trim().to_string();
        match skills::create(self.project.as_deref(), &name) {
            Ok(path) => {
                self.new = None;
                self.refresh(cx);
                trophies::record(Deed::Taught, window, cx);
                cx.emit(LibraryEvent::Edit(path));
                cx.notify();
            }
            Err(error) => window.push_notification(format!("Não criou: {error}"), cx),
        }
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Importar skill".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update_in(cx, |this, window, cx| this.show(path, false, window, cx));
            }
        })
        .detach();
    }

    fn show(&mut self, path: PathBuf, publish: bool, window: &mut Window, cx: &mut Context<Self>) {
        match skills::read(&path) {
            Ok(files) => cx.emit(LibraryEvent::Preview(Offer {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                files,
                author: None,
                publish,
            })),
            Err(error) => window.push_notification(format!("Não abriu: {error}"), cx),
        }
    }

    fn remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((skill, folder)) = self.skills.get(ix).zip(preferences::folder()) else {
            return;
        };
        match skills::remove(skill, &folder.join("skills-removidas")) {
            Ok(kept) => window.push_notification(
                format!("{} saiu. A cópia está em {}", skill.name, kept.display()),
                cx,
            ),
            Err(error) => window.push_notification(format!("Não removeu: {error}"), cx),
        }
        self.refresh(cx);
    }

    fn render_skill(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let skill = &self.skills[ix];
        let folder = skill.folders[0].clone();
        let file = folder.join("SKILL.md");
        let name = skill.name.clone();
        let small = |id: &'static str, icon: Icon, hint: String| {
            Button::new((id, ix))
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(hint)
        };
        let row = row(("skill", ix), &skill.name, &skill.description, None, cx)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(LibraryEvent::Edit(file.clone()))));
        div().relative().child(row).child(
            h_flex()
                .absolute()
                .top_1()
                .right_1()
                .child(
                    small(
                        "skill-send",
                        Icon::new(Lucide::Upload),
                        format!("Publicar {name}"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show(folder.clone(), true, window, cx);
                    })),
                )
                .child(
                    small(
                        "skill-remove",
                        Icon::new(IconName::Close),
                        format!("Remover {name}"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove(ix, window, cx);
                    })),
                ),
        )
    }

    fn render_shelf(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let community = self.community.read(cx);
        let busy = matches!(community.fetch, Fetch::Busy);
        let note = |text: SharedString| {
            div()
                .px_2()
                .text_size(px(12.))
                .text_color(theme::faint(cx))
                .child(text)
        };
        let open = project::repository().is_some();
        let status = match (&community.fetch, open) {
            (_, false) => Some("A vitrine abre quando o projeto estiver no GitHub.".into()),
            (Fetch::Busy, _) => Some("Buscando…".into()),
            (Fetch::Failed(error), _) => Some(error.clone()),
            (Fetch::Idle, _) => match community.shelf() {
                None => Some("Skills que outras pessoas publicaram.".into()),
                Some(shelf) if shelf.skills.is_empty() => Some("Ninguém publicou ainda.".into()),
                Some(_) => None,
            },
        };
        let wanted = self.search.read(cx).value().to_lowercase();
        let shelf = community.shelf().cloned();
        let has_skills = shelf.as_ref().is_some_and(|shelf| !shelf.skills.is_empty());
        let entries: Vec<_> = shelf
            .iter()
            .flat_map(|shelf| shelf.skills.iter().enumerate())
            .filter(|(_, entry)| {
                [&entry.name, &entry.description, &entry.author.login]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&wanted))
            })
            .take(100)
            .map(|(ix, entry)| {
                let here = self.skills.iter().any(|skill| skill.name == entry.name);
                let by = match here {
                    true => format!("{} · instalada", entry.author.login),
                    false => entry.author.login.clone(),
                };
                let offer = Offer {
                    name: entry.name.clone(),
                    files: entry.files.clone(),
                    author: Some(entry.author.clone()),
                    publish: false,
                };
                row(("shelf", ix), &entry.name, &entry.description, Some(by), cx).on_click(
                    cx.listener(move |_, _, _, cx| {
                        cx.emit(LibraryEvent::Preview(offer.clone()));
                    }),
                )
            })
            .collect();
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .h(px(32.))
                    .px_2()
                    .justify_between()
                    .child(theme::section("Vitrine", cx))
                    .children(open.then(|| {
                        Button::new("shelf-fetch")
                            .ghost()
                            .xsmall()
                            .label(match shelf.is_some() {
                                true => "Atualizar",
                                false => "Buscar",
                            })
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.community
                                    .update(cx, |community, cx| community.fetch(cx));
                            }))
                    })),
            )
            .children(has_skills.then(|| {
                div().px_1().pb_1().child(
                    Input::new(&self.search)
                        .small()
                        .aria_label("Procurar na vitrine"),
                )
            }))
            .children(status.map(note))
            .children(entries)
    }
}

/// A skill in the list: its name, what it is for and who made it.
fn row(id: impl Into<ElementId>, name: &str, about: &str, by: Option<String>, cx: &App) -> Button {
    let content = v_flex()
        .w_full()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(
            div()
                .truncate()
                .pr(px(44.))
                .text_size(px(13.))
                .text_color(cx.theme().foreground)
                .child(name.to_string()),
        )
        .child(div().line_clamp(2).child(about.to_string()))
        .children(by.map(|by| div().text_color(theme::faint(cx)).child(by)));
    theme::row(id, format!("Abrir {name}"), content)
}

impl Render for Library {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let group = |place: Place, title: &'static str, cx: &mut Context<Self>| {
            let rows: Vec<_> = (0..self.skills.len())
                .filter(|ix| self.skills[*ix].place == place)
                .map(|ix| self.render_skill(ix, cx))
                .collect();
            (!rows.is_empty()).then(|| {
                v_flex()
                    .gap_0p5()
                    .child(theme::section(title, cx).px_2().pb_1())
                    .children(rows)
            })
        };
        let here = group(Place::Project, "Neste projeto", cx);
        let everywhere = group(Place::Everywhere, "Em todos", cx);
        v_flex()
            .id("library")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().sidebar)
            .text_size(px(13.))
            .p_2()
            .gap_4()
            .child(
                h_flex()
                    .px_2()
                    .pt_1()
                    .child(theme::section("Skills", cx).flex_1())
                    .child(
                        Button::new("skill-import")
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Lucide::FolderInput))
                            .tooltip("Importar skill de uma pasta")
                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                    )
                    .child(
                        Button::new("skill-new")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .tooltip("Criar skill")
                            .on_click(cx.listener(|this, _, window, cx| this.start_new(window, cx))),
                    ),
            )
            .children(self.new.as_ref().map(|(name, _)| {
                div()
                    .px_1()
                    .child(Input::new(name).small().aria_label("Nome da skill"))
            }))
            .children(self.skills.is_empty().then(|| {
                div()
                    .px_2()
                    .text_size(px(12.))
                    .text_color(theme::faint(cx))
                    .child("Uma skill ensina ao agente um jeito de fazer. Ele lê sozinho quando precisa.")
            }))
            .children(here)
            .children(everywhere)
            .child(self.render_shelf(cx))
    }
}
