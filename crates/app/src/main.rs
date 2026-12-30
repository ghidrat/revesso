#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

extern crate gpui_kit as gpui;

mod appearance;
mod assist;
mod brand;
mod chat;
mod check;
mod community;
mod comparison;
mod duel;
mod explorer;
mod languages;
mod library;
mod look;
mod metrics;
mod motion;
mod net;
mod preferences;
mod preview;
mod problems;
mod profile;
mod project;
mod review;
mod stitch;
mod terminal;
mod theme;
mod trophies;
mod updates;
mod workspace;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use workspace::Workspace;

fn main() {
    metrics::start();

    let (folder, files) = asked(std::env::args_os().skip(1).collect());

    // Windows looks for programs and libraries in the current folder, which may be the project.
    if let Ok(program) = std::env::current_exe()
        && let Some(folder) = program.parent()
    {
        let _ = std::env::set_current_dir(folder);
    }

    gpui_kit::application()
        .with_assets(theme::Assets)
        .run(move |cx| {
            metrics::mark("plataforma pronta");
            gpui_kit::init(cx);
            gpui_kit::component::set_locale("pt-BR");
            cx.set_global(preferences::Preferences::load());
            theme::init(cx);
            workspace::bind_keys(cx);
            terminal::bind_keys(cx);
            metrics::mark("componentes prontos");
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            let display = test_display(cx);
            let bounds = Bounds::centered(display, size(px(1280.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id: display,
                focus: !cfg!(feature = "driver"),
                titlebar: Some(TitlebarOptions {
                    title: Some("Revesso".into()),
                    ..TitleBar::title_bar_options()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                metrics::next_frame("abertura", window);
                let workspace = cx.new(|cx| Workspace::new(window, cx));
                // Notifications need the window's root, which exists only after this closure.
                let opening = workspace.clone();
                window.defer(cx, move |window, cx| {
                    opening.update(cx, |workspace, cx| {
                        if let Some(folder) = folder {
                            workspace.open_folder(folder, window, cx);
                        }
                        for file in files {
                            workspace.open_file(file, window, cx);
                        }
                    });
                });
                workspace
            })
            .detach_and_log_err(cx);
        });
}

/// Says that no folder was open, for a restart.
pub const NO_FOLDER: &str = "--sem-pasta";

/// `revesso <folder> <file>…` opens the files over the folder; without a folder, over the one the
/// first file is in.
fn asked(mut args: Vec<OsString>) -> (Option<PathBuf>, Vec<PathBuf>) {
    let alone = args.first().is_some_and(|arg| arg == NO_FOLDER);
    if alone {
        args.remove(0);
    }
    let paths = args
        .into_iter()
        .filter_map(|path| std::path::absolute(path).ok());
    // Going through the parts drops a bar at the end, which would make it another folder.
    let mut files: Vec<PathBuf> = paths.map(|path| path.components().collect()).collect();
    let folder = match files.first() {
        _ if alone => None,
        Some(path) if path.is_dir() => Some(files.remove(0)),
        Some(path) if path.is_file() => path.parent().map(Path::to_path_buf),
        _ => None,
    };
    (folder, files)
}

/// Tests open their windows beside the main monitor, where someone may be doing something else.
/// `None` is the main one, for everyone else.
fn test_display(cx: &App) -> Option<DisplayId> {
    if !cfg!(feature = "driver") {
        return None;
    }
    let main = cx.primary_display()?.id();
    let mut displays = cx.displays().into_iter().map(|display| display.id());
    displays.find(|display| *display != main)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn tells_the_folder_from_the_files() {
        let temporary = tempfile::tempdir().unwrap();
        let folder: PathBuf = temporary.path().components().collect();
        let file = folder.join("a.py");
        std::fs::write(&file, "").unwrap();
        let ask = |args: &[&str]| asked(args.iter().map(OsString::from).collect());
        let (text, name) = (folder.to_str().unwrap(), file.to_str().unwrap());

        let known = (Some(folder.clone()), vec![file.clone()]);
        assert_eq!(ask(&[text, name]), known);
        assert_eq!(ask(&[name]), known);
        assert_eq!(ask(&[NO_FOLDER, name]), (None, vec![file.clone()]));
        // What the menu of the folders and the completion of the terminal give.
        for end in ["\\.", "\\"] {
            let (found, _) = ask(&[&format!("{text}{end}")]);
            assert_eq!(found.unwrap().as_os_str(), folder.as_os_str());
        }
        // A folder that is gone does not open the one above it.
        assert_eq!(ask(&[folder.join("x").to_str().unwrap(), name]).0, None);
        assert_eq!(ask(&[]), (None, vec![]));
    }
}
