//! Finds command-line programs, without going through a shell.

use std::io;
use std::path::{Path, PathBuf};

/// A program and the arguments that run it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Where to look for programs.
pub struct Search {
    folders: Vec<PathBuf>,
    project: Option<PathBuf>,
}

impl Search {
    /// The folders of PATH, and then `extra`. Nothing inside `project` counts: opening a folder
    /// must not run what came with it.
    pub fn new(extra: Option<PathBuf>, project: Option<&Path>) -> Self {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let folders = std::env::split_paths(&path)
            // A relative entry would run whatever the current folder keeps under that name.
            .filter(|folder| folder.is_absolute())
            // VS Code puts a stand-in for `copilot` here, which only offers the real one.
            .filter(|folder| !folder.ends_with("copilot-shim"))
            .chain(extra)
            .collect();
        Self::of(folders, project)
    }

    pub fn of(folders: Vec<PathBuf>, project: Option<&Path>) -> Self {
        Self {
            folders,
            project: project.map(Path::to_path_buf),
        }
    }

    /// Whether `program` did not come with the project.
    fn trusts(&self, program: &Path) -> bool {
        let project = self.project.as_ref();
        !project.is_some_and(|project| is_inside(program, project))
    }

    /// Finds the real program behind `name`. npm installs a `.cmd` shim on Windows, and killing
    /// the shim would leave the program it launched running, so follow the shim to its target.
    pub fn find(&self, name: &str) -> Option<Invocation> {
        self.folders.iter().find_map(|folder| {
            let program = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if program.is_file() {
                return self.trusts(&program).then_some(Invocation {
                    program,
                    args: Vec::new(),
                });
            }
            let shim = std::fs::read_to_string(folder.join(format!("{name}.cmd"))).ok()?;
            let target = shim_target(&shim, folder)
                .filter(|target| target.is_file())
                .filter(|target| self.trusts(folder) && self.trusts(target))?;
            if target
                .extension()
                .is_some_and(|extension| extension == "exe")
            {
                return Some(Invocation {
                    program: target,
                    args: Vec::new(),
                });
            }
            // The rest are scripts for Node, which npm may keep beside the shim.
            let node = [folder]
                .into_iter()
                .chain(&self.folders)
                .map(|folder| folder.join("node.exe"))
                .find(|node| node.is_file() && self.trusts(node))?;
            Some(Invocation {
                program: node,
                args: vec![target.to_string_lossy().into_owned()],
            })
        })
    }

    /// Like [`Self::find`], with an error for the user.
    pub fn resolve(&self, name: &str) -> io::Result<Invocation> {
        self.find(name).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("`{name}` não está instalado"),
            )
        })
    }

    /// The folders of the npm package `name`, found through a `command` it installed.
    pub fn packages(&self, name: &str, command: &str) -> impl Iterator<Item = PathBuf> {
        self.folders
            .iter()
            .filter_map(move |folder| {
                let script = if cfg!(windows) {
                    let shim = std::fs::read_to_string(folder.join(format!("{command}.cmd")));
                    folder.join(relative_parts(&shim.ok()?).find(|part| part.contains(name))?)
                } else {
                    std::fs::canonicalize(folder.join(command)).ok()?
                };
                // Shims reach other folders with `..`, which has to go before looking at the
                // parts.
                let script = std::path::absolute(script).ok()?;
                script
                    .ancestors()
                    .find(|folder| folder.ends_with(name) && folder.join("package.json").is_file())
                    .map(Path::to_path_buf)
            })
            .filter(|package| self.trusts(package))
    }
}

/// Whether the user can run `name` in a terminal.
pub fn is_installed(name: &str) -> bool {
    let endings: &[&str] = match cfg!(windows) {
        true => &[".exe", ".cmd", ".bat"],
        false => &[""],
    };
    Search::new(None, None).folders.iter().any(|folder| {
        let mut files = endings
            .iter()
            .map(|end| folder.join(format!("{name}{end}")));
        files.any(|file| file.is_file())
    })
}

/// Whether `path` is `folder` or in it, whatever links and letter case they are written with.
pub fn is_inside(path: &Path, folder: &Path) -> bool {
    if let (Ok(path), Ok(folder)) = (path.canonicalize(), folder.canonicalize()) {
        return path.starts_with(folder);
    }
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    lower(path).starts_with(lower(folder))
}

/// The quoted paths of a shim that start at its own folder.
fn relative_parts(shim: &str) -> impl Iterator<Item = &str> {
    shim.split('"')
        .filter_map(|part| part.strip_prefix("%dp0%").or(part.strip_prefix("%~dp0")))
        .map(|relative| relative.trim_start_matches('\\'))
}

fn shim_target(shim: &str, folder: &Path) -> Option<PathBuf> {
    relative_parts(shim)
        .filter(|relative| *relative != "node.exe")
        .find(|relative| {
            [".exe", ".js", ".mjs", ".cjs"]
                .iter()
                .any(|extension| relative.ends_with(extension))
        })
        .map(|relative| folder.join(relative))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn follows_shims_to_programs_and_node_scripts() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        for file in ["real.exe", "cli.mjs", "node.exe"] {
            std::fs::write(folder.join(file), "").unwrap();
        }
        std::fs::write(folder.join("a.cmd"), "\"%dp0%\\real.exe\"   %*\r\n").unwrap();
        std::fs::write(
            folder.join("b.cmd"),
            "IF EXIST \"%dp0%\\node.exe\" (\r\n) \r\n\"%_prog%\"  \"%dp0%\\cli.mjs\" %*\r\n",
        )
        .unwrap();
        let search = Search::of(vec![folder.into()], None);

        let program = search.find("a").unwrap();
        assert_eq!(program.program, folder.join("real.exe"));
        assert!(program.args.is_empty());

        let script = search.find("b").unwrap();
        assert_eq!(script.program, folder.join("node.exe"));
        assert_eq!(script.args, [folder.join("cli.mjs").to_str().unwrap()]);

        assert_eq!(search.find("c"), None);

        // The same files are worth nothing when they came with the project, however it is
        // written.
        let other = folder.to_string_lossy().to_uppercase();
        for project in [folder, Path::new(&other), folder.parent().unwrap()] {
            let search = Search::of(vec![folder.into()], Some(project));
            assert_eq!(search.find("a"), None);
            assert_eq!(search.find("b"), None);
        }
    }

    #[test]
    fn finds_the_package_behind_a_command() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let (npm, pnpm) = (root.join("npm"), root.join("pnpm"));
        for folder in [&npm, &pnpm.join("global\\5")] {
            let package = folder.join("node_modules\\typescript");
            std::fs::create_dir_all(package.join("bin")).unwrap();
            std::fs::write(package.join("package.json"), "{}").unwrap();
        }
        std::fs::write(
            npm.join("tsc.cmd"),
            "\"%_prog%\"  \"%dp0%\\node_modules\\typescript\\bin\\tsc\" %*\r\n",
        )
        .unwrap();
        std::fs::create_dir(pnpm.join("bin")).unwrap();
        std::fs::write(
            pnpm.join("bin\\tsc.cmd"),
            "node  \"%~dp0\\..\\global\\5\\node_modules\\typescript\\bin\\tsc\" %*\r\n",
        )
        .unwrap();

        let search = Search::of(vec![root.into(), npm.clone(), pnpm.join("bin")], None);
        let found: Vec<_> = search.packages("typescript", "tsc").collect();
        let others = pnpm.join("global\\5\\node_modules\\typescript");
        assert_eq!(found, [npm.join("node_modules\\typescript"), others]);
    }
}
