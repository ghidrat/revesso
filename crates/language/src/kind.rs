//! The languages the editor understands, and the official programs that explain them.

use std::path::{Path, PathBuf};

use programs::{Invocation, Search};
use serde_json::{Value, json};

use crate::place;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    TypeScript,
    Python,
}

/// What this PC has for a language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Ready(Invocation),
    Missing,
    /// Too old to talk to an editor.
    Old(String),
}

impl Language {
    pub fn of(path: &Path) -> Option<Self> {
        match extension(path).as_str() {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some(Self::TypeScript),
            "py" | "pyi" | "pyw" => Some(Self::Python),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::TypeScript => "TypeScript",
            Self::Python => "Python",
        }
    }

    /// The command that installs the server, from its own page.
    pub fn install(self) -> &'static str {
        match self {
            Self::TypeScript => "npm install -g typescript@latest",
            Self::Python => "uv tool install ty@latest",
        }
    }

    pub fn install_page(self) -> &'static str {
        match self {
            Self::TypeScript => "https://www.typescriptlang.org/download/",
            Self::Python => "https://docs.astral.sh/ty/installation/",
        }
    }

    /// Looks for the server on this PC. A program inside `root` never counts: it came with the
    /// project, and opening a folder must not run what is in it.
    pub fn find(self, root: &Path) -> Found {
        match self {
            Self::TypeScript => {
                let npm = std::env::var_os("APPDATA").map(|folder| Path::new(&folder).join("npm"));
                typescript(&Search::new(npm, Some(root)))
            }
            Self::Python => {
                let uv = std::env::home_dir().map(|home| home.join(".local").join("bin"));
                match Search::new(uv, Some(root)).find("ty") {
                    Some(mut program) => {
                        program.args.push("server".into());
                        Found::Ready(program)
                    }
                    None => Found::Missing,
                }
            }
        }
    }

    /// The folder a server should take as the project of `file`, inside the open `folder`.
    pub fn root(self, file: &Path, folder: &Path) -> PathBuf {
        let marks: &[&str] = match self {
            // It finds the right tsconfig for each file by itself.
            Self::TypeScript => &[],
            // It reads only the settings and the environment at its root.
            Self::Python => &["pyproject.toml", "ty.toml", ".venv"],
        };
        file.ancestors()
            .skip(1)
            .take_while(|ancestor| ancestor.starts_with(folder))
            .find(|ancestor| marks.iter().any(|mark| ancestor.join(mark).exists()))
            .unwrap_or(folder)
            .into()
    }

    /// The version of TypeScript the project itself installed, which may judge differently.
    pub fn project_version(self, root: &Path) -> Option<String> {
        match self {
            Self::TypeScript => version(&root.join("node_modules").join("typescript")),
            Self::Python => None,
        }
    }

    /// Variables that would point the server at another project.
    pub(crate) fn hidden(self, root: &Path) -> &'static [&'static str] {
        match self {
            // It wins over the project's own environment.
            Self::Python if root.join(".venv").exists() => &["VIRTUAL_ENV", "CONDA_PREFIX"],
            _ => &[],
        }
    }

    pub(crate) fn settings(self) -> Value {
        match self {
            // Otherwise opening a file starts npm to download types.
            Self::TypeScript => {
                let quiet = json!({
                    "tsserver": { "automaticTypeAcquisition": { "enabled": false } },
                    "disableAutomaticTypeAcquisition": true,
                });
                json!({ "js/ts": quiet, "typescript": quiet, "javascript": quiet })
            }
            Self::Python => json!({}),
        }
    }
}

/// The name the protocol has for the language of a file.
pub(crate) fn id(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "py" | "pyi" | "pyw" => "python",
        _ => "plaintext",
    }
}

fn extension(path: &Path) -> String {
    let extension = path.extension().unwrap_or_default();
    extension.to_string_lossy().to_ascii_lowercase()
}

/// TypeScript 7 is a program of its own. npm keeps it in a package beside the main one.
fn typescript(search: &Search) -> Found {
    let mut best = Found::Missing;
    // Another package manager may keep an old one that comes first.
    for package in search.packages("typescript", "tsc") {
        let Some(version) = version(&package) else {
            continue;
        };
        let mut numbers = version.split('.').map_while(|number| number.parse().ok());
        // 7.0 never let go of the memory of closed projects.
        if (numbers.next(), numbers.next()) < (Some(7), Some(1)) {
            if best == Found::Missing {
                best = Found::Old(version);
            }
        } else if let Some(program) = native(package) {
            return Found::Ready(Invocation {
                program,
                args: vec!["--lsp".into(), "--stdio".into()],
            });
        }
    }
    best
}

/// The program that goes with `package`.
fn native(package: PathBuf) -> Option<PathBuf> {
    let system = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let machine = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let program = Path::new("node_modules")
        .join("@typescript")
        .join(format!("typescript-{system}-{machine}"))
        .join("lib")
        .join(format!("tsc{}", std::env::consts::EXE_SUFFIX));
    // Some package managers link to the real folder, and keep the program beside that one.
    let real = std::fs::canonicalize(&package).map(place::plain);
    [Some(package), real.ok()]
        .iter()
        .flatten()
        .flat_map(|package| package.ancestors())
        .map(|folder| folder.join(&program))
        .find(|program| program.is_file())
}

fn version(package: &Path) -> Option<String> {
    let text = std::fs::read(package.join("package.json")).ok()?;
    let package: Value = serde_json::from_slice(&text).ok()?;
    Some(package["version"].as_str()?.into())
}

#[cfg(all(test, windows))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn finds_the_native_typescript_and_refuses_an_old_one() {
        let folder = tempfile::tempdir().unwrap();
        let npm = folder.path().to_path_buf();
        let package = npm.join("node_modules\\typescript");
        let native = npm.join("node_modules\\@typescript\\typescript-win32-x64\\lib");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            npm.join("tsc.cmd"),
            "\"%dp0%\\node_modules\\typescript\\bin\\tsc\" %*",
        )
        .unwrap();
        let install = |version: &str| {
            let text = format!("{{ \"version\": \"{version}\" }}");
            fs::write(package.join("package.json"), text).unwrap();
            typescript(&Search::of(vec![npm.clone()], None))
        };

        let nowhere = Search::of(vec![npm.join("nada")], None);
        assert_eq!(typescript(&nowhere), Found::Missing);
        assert_eq!(install("5.9.3"), Found::Old("5.9.3".into()));
        assert_eq!(install("7.0.2"), Found::Old("7.0.2".into()));
        assert_eq!(install("7.1.2"), Found::Missing);
        // As npm sometimes nests it, and as it usually lies.
        let nested = package.join("node_modules\\@typescript\\typescript-win32-x64\\lib");
        if cfg!(target_arch = "x86_64") {
            for lib in [native, nested] {
                fs::create_dir_all(&lib).unwrap();
                fs::write(lib.join("tsc.exe"), "").unwrap();
                let Found::Ready(program) = install("10.0.0-beta.1") else {
                    panic!("not found in {}", lib.display());
                };
                assert_eq!(program.program, lib.join("tsc.exe"));
                assert_eq!(program.args, ["--lsp", "--stdio"]);
                // An old one that comes first does not hide it.
                let old = tempfile::tempdir().unwrap();
                let folder = old.path().join("node_modules\\typescript");
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("package.json"), "{ \"version\": \"5.9.3\" }").unwrap();
                fs::copy(npm.join("tsc.cmd"), old.path().join("tsc.cmd")).unwrap();
                let both = Search::of(vec![old.path().into(), npm.clone()], None);
                assert_eq!(typescript(&both), Found::Ready(program));
                fs::remove_file(lib.join("tsc.exe")).unwrap();
            }
        }
    }

    #[test]
    fn python_takes_the_nearest_project() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let api = folder.join("servicos\\api");
        fs::create_dir_all(api.join("src")).unwrap();
        fs::write(api.join("pyproject.toml"), "").unwrap();
        let file = api.join("src\\a.py");
        assert_eq!(Language::Python.root(&file, folder), api);
        assert_eq!(Language::Python.root(&folder.join("b.py"), folder), folder);
        assert_eq!(Language::TypeScript.root(&file, folder), folder);
        // Never above the folder the user opened.
        assert_eq!(
            Language::Python.root(&file, &api.join("src")),
            api.join("src")
        );
    }
}
