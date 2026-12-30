//! The user's repository, through their own `git`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use crate::Kind;
use crate::diff::{Contents, Diff};
use crate::folder::MAX_FILE_SIZE;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Relative to the folder, not to the repository.
    pub path: PathBuf,
    pub kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: String,
    /// Everything that differs from the last commit, staged or not.
    pub files: Vec<File>,
}

fn git(folder: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        // A repository can name a program here, and looking at one must not run it.
        .args(["-c", "core.fsmonitor=false"])
        .args(args)
        .current_dir(folder)
        // Looking must not hold the lock another git command needs.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LITERAL_PATHSPECS", "1")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn failure(output: &Output) -> io::Error {
    let text = [&output.stderr, &output.stdout]
        .into_iter()
        .map(|bytes| String::from_utf8_lossy(bytes).trim().to_string())
        .find(|text| !text.is_empty());
    io::Error::other(text.unwrap_or_else(|| "o git falhou sem dizer por quê".into()))
}

/// `None` when the folder is in no repository.
pub fn status(folder: &Path) -> io::Result<Option<Status>> {
    let prefix = git(folder, &["rev-parse", "--show-prefix"]).output()?;
    if !prefix.status.success() {
        let error = failure(&prefix);
        return match error.to_string().contains("not a git repository") {
            true => Ok(None),
            false => Err(error),
        };
    }
    let prefix = String::from_utf8_lossy(&prefix.stdout);
    let output = git(
        folder,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
            "--no-renames",
            "--",
            ".",
        ],
    )
    .output()?;
    if !output.status.success() {
        return Err(failure(&output));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(Some(parse(&text, prefix.trim_end(), |path| {
        folder.join(path).exists()
    })))
}

fn parse(text: &str, prefix: &str, exists: impl Fn(&Path) -> bool) -> Status {
    let mut status = Status::default();
    for record in text.split('\0') {
        // Fields before the path, for each type of record.
        let fields = match record.split(' ').next() {
            Some("#") => {
                if let Some(branch) = record.strip_prefix("# branch.head ") {
                    status.branch = branch.to_string();
                }
                continue;
            }
            Some("1") => 8,
            Some("u") => 10,
            Some("?") => 1,
            _ => continue,
        };
        let Some(path) = record.splitn(fields + 1, ' ').nth(fields) else {
            continue;
        };
        let path = PathBuf::from(path.strip_prefix(prefix).unwrap_or(path));
        let staged = record.as_bytes().get(2).copied();
        let kind = if !exists(&path) {
            Kind::Deleted
        } else if fields == 1 || staged == Some(b'A') {
            Kind::Created
        } else {
            Kind::Modified
        };
        status.files.push(File { path, kind });
    }
    status.files.sort_by(|one, other| one.path.cmp(&other.path));
    // A file removed from the index but still on disk comes twice.
    status.files.dedup_by(|one, other| one.path == other.path);
    status
}

/// Compares a file with the last commit.
pub fn diff(folder: &Path, path: &Path) -> io::Result<Diff> {
    let name = path.to_string_lossy().replace('\\', "/");
    let full = folder.join(path);
    if fs::metadata(&full).is_ok_and(|metadata| metadata.len() > MAX_FILE_SIZE) {
        return Ok(Diff::without_lines(Contents::TooBig));
    }
    let new = match fs::read(&full) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    let committed = git(folder, &["cat-file", "blob", &format!("HEAD:./{name}")]).output()?;
    // New files, and any file before the first commit, have no committed version.
    let old = match committed.status.success() {
        true => committed.stdout,
        false => Vec::new(),
    };
    // Git may store other line endings than it checks out.
    Ok(Diff::new(&name, &unix(old), &unix(new)))
}

fn unix(bytes: Vec<u8>) -> Vec<u8> {
    match String::from_utf8(bytes) {
        Ok(text) => text.replace("\r\n", "\n").into_bytes(),
        Err(error) => error.into_bytes(),
    }
}

/// Commits the files as they are on disk. Whatever else is staged stays staged.
pub fn commit(folder: &Path, paths: &[PathBuf], message: &str) -> io::Result<()> {
    let list: Vec<u8> = paths
        .iter()
        .flat_map(|path| {
            let mut path = path.to_string_lossy().replace('\\', "/").into_bytes();
            path.push(0);
            path
        })
        .collect();
    // A commit only takes files git already knows.
    with_paths(folder, &["add", "--all"], &list)?;
    with_paths(
        folder,
        &["commit", "--quiet", "--only", "-m", message],
        &list,
    )
}

fn with_paths(folder: &Path, args: &[&str], paths: &[u8]) -> io::Result<()> {
    let mut child = git(folder, args)
        .args(["--pathspec-from-file=-", "--pathspec-file-nul"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut stdin| stdin.write_all(paths));
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(failure(&output));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(folder: &Path, args: &[&str]) -> String {
        let output = git(folder, args).output().unwrap();
        assert!(output.status.success(), "{}", failure(&output));
        String::from_utf8(output.stdout).unwrap()
    }

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run(dir.path(), &["init", "--quiet", "-b", "principal"]);
        for (key, value) in [
            ("user.name", "Teste"),
            ("user.email", "teste@example.invalid"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "true"),
            ("core.hooksPath", "nenhum"),
        ] {
            run(dir.path(), &["config", key, value]);
        }
        dir
    }

    #[test]
    fn commits_only_the_chosen_files_and_keeps_the_index() {
        let dir = repository();
        let folder = dir.path().join("sub pasta");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("ação [1].txt"), "a\r\nb\r\n").unwrap();
        fs::write(folder.join("some.txt"), "x").unwrap();
        fs::write(folder.join("outro.txt"), "x").unwrap();
        fs::write(dir.path().join("fora.txt"), "x").unwrap();
        let status = super::status(&folder).unwrap().unwrap();
        assert_eq!(status.branch, "principal");
        assert_eq!(status.files.len(), 3);
        assert!(status.files.iter().all(|file| file.kind == Kind::Created));

        let first = ["ação [1].txt", "some.txt"].map(PathBuf::from);
        commit(&folder, &first, "primeiro\n\ncorpo \"com aspas\"").unwrap();
        let log = run(dir.path(), &["log", "-1", "--format=%B"]);
        assert_eq!(log.trim(), "primeiro\n\ncorpo \"com aspas\"");

        fs::write(folder.join("ação [1].txt"), "a\r\nB\r\n").unwrap();
        fs::remove_file(folder.join("some.txt")).unwrap();
        run(&folder, &["add", "outro.txt"]);
        let status = super::status(&folder).unwrap().unwrap();
        let kinds: Vec<_> = status.files.iter().map(|file| file.kind).collect();
        assert_eq!(kinds, [Kind::Modified, Kind::Created, Kind::Deleted]);
        let diff = diff(&folder, Path::new("ação [1].txt")).unwrap();
        assert_eq!((diff.added, diff.removed), (1, 1));

        commit(&folder, &first, "segundo").unwrap();
        let status = super::status(&folder).unwrap().unwrap();
        assert_eq!(status.files.len(), 1);
        let staged = run(dir.path(), &["diff", "--cached", "--name-only"]);
        assert_eq!(staged.trim(), "sub pasta/outro.txt");
    }

    #[test]
    fn looking_runs_no_program_named_by_the_repository() {
        let dir = repository();
        fs::write(dir.path().join("a.txt"), "x").unwrap();
        run(
            dir.path(),
            &["config", "core.fsmonitor", "echo > invadido; false"],
        );
        run(dir.path(), &["config", "diff.external", "echo > invadido"]);
        status(dir.path()).unwrap();
        diff(dir.path(), Path::new("a.txt")).unwrap();
        assert!(!dir.path().join("invadido").exists());
    }

    #[test]
    fn a_folder_outside_any_repository_has_no_status() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(status(dir.path()).unwrap(), None);
    }

    #[test]
    fn a_refused_commit_says_why() {
        let dir = repository();
        fs::write(dir.path().join("a.txt"), "x").unwrap();
        let hooks = dir.path().join("nenhum");
        fs::create_dir(&hooks).unwrap();
        fs::write(
            hooks.join("pre-commit"),
            "#!/bin/sh\necho sem testes >&2\nexit 1\n",
        )
        .unwrap();
        let error = commit(dir.path(), &["a.txt".into()], "x").unwrap_err();
        assert_eq!(error.to_string(), "sem testes");
    }
}
