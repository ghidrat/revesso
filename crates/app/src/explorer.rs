use std::collections::HashSet;
use std::path::{Path, PathBuf};

use files::Entry;
use gpui_kit::base::actions::Confirm;
use gpui_kit::component::list::ListItem;
use gpui_kit::component::tree::{TreeEvent, TreeItem, TreeState, tree};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, h_flex, v_flex};
use gpui_kit::*;

use crate::theme;

/// A file the user picked in the tree.
pub struct OpenFile(pub PathBuf);

pub struct Explorer {
    root: PathBuf,
    tree: Entity<TreeState>,
    /// Folders open in the tree. Only these are read from disk.
    expanded: HashSet<PathBuf>,
    _refresh: Task<()>,
    _subscription: Subscription,
}

impl EventEmitter<OpenFile> for Explorer {}

impl Explorer {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let _subscription = cx.subscribe(&tree, |this, _, event, cx| match event {
            TreeEvent::Expanded(id) => {
                this.expanded.insert(PathBuf::from(id.as_str()));
                this.refresh(cx);
            }
            TreeEvent::Collapsed(id) => {
                this.expanded.remove(Path::new(id.as_str()));
            }
        });
        let mut this = Self {
            root,
            tree,
            expanded: HashSet::new(),
            _refresh: Task::ready(()),
            _subscription,
        };
        this.refresh(cx);
        this
    }

    /// Whether a change to `path` alters a folder on screen.
    pub fn shows(&self, path: &Path) -> bool {
        path.parent()
            .is_some_and(|parent| parent == self.root || self.expanded.contains(parent))
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let expanded = self.expanded.clone();
        let listing = cx.background_spawn(async move { read(&root, &expanded) });
        self._refresh = cx.spawn(async move |this, cx| {
            let nodes = listing.await;
            let _ = this.update(cx, |this, cx| {
                this.tree.update(cx, |tree, cx| {
                    let selected = tree.selected_item().map(|item| item.id.clone());
                    tree.set_items(items(nodes), cx);
                    if let Some(ix) = selected.and_then(|id| tree.index_of(&id)) {
                        tree.set_selected_index(Some(ix), cx);
                    }
                });
            });
        });
    }
}

struct Node {
    entry: Entry,
    /// `None` for files and closed folders.
    children: Option<Vec<Node>>,
}

fn read(folder: &Path, expanded: &HashSet<PathBuf>) -> Vec<Node> {
    // A folder that cannot be read, or was just removed, shows as empty.
    files::list(folder)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| Node {
            children: (entry.is_dir && expanded.contains(&entry.path))
                .then(|| read(&entry.path, expanded)),
            entry,
        })
        .collect()
}

fn items(nodes: Vec<Node>) -> Vec<TreeItem> {
    nodes
        .into_iter()
        .map(|node| {
            TreeItem::new(
                node.entry.path.to_string_lossy().into_owned(),
                node.entry.name,
            )
            .folder(node.entry.is_dir)
            .expanded(node.children.is_some())
            .children(items(node.children.unwrap_or_default()))
        })
        .collect()
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let keyboard = cx.entity();
        let state = self.tree.clone();
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            // The tree only handles Enter on folders, so take it first for files.
            .capture_action(move |_: &Confirm, _, cx| {
                if let Some(item) = state.read(cx).selected_item()
                    && !item.is_folder()
                {
                    let path = PathBuf::from(item.id.as_str());
                    keyboard.update(cx, |_, cx| cx.emit(OpenFile(path)));
                    cx.stop_propagation();
                }
            })
            .child(theme::section("Arquivos", cx).px_4().pt_3().pb_2())
            .child(
                tree(&self.tree, move |ix, entry, selected, _, cx| {
                    let item = entry.item().clone();
                    let icon = if !entry.is_folder() {
                        IconName::File
                    } else if entry.is_expanded() {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    };
                    let is_folder = entry.is_folder();
                    let this = this.clone();
                    ListItem::new(ix)
                        .selected(selected)
                        .rounded(cx.theme().radius)
                        .h(px(28.))
                        .py_0()
                        .px_2()
                        .pl(px(14.) * entry.depth() + px(8.))
                        .text_color(if selected {
                            cx.theme().foreground
                        } else {
                            cx.theme().sidebar_foreground
                        })
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Icon::new(icon).small().text_color(theme::faint(cx)))
                                .child(div().truncate().child(item.label.clone())),
                        )
                        .on_click(move |_, _, cx| {
                            if !is_folder {
                                let path = PathBuf::from(item.id.as_str());
                                this.update(cx, |_, cx| cx.emit(OpenFile(path)));
                            }
                        })
                })
                .flex_1()
                .min_h_0()
                .px_2()
                .text_size(px(13.)),
            )
    }
}
