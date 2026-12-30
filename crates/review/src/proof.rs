//! Runs the project's own check and ties the result to the exact files it ran on.

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use files::Revision;

use crate::folder::{self, Stamp};

/// The end of the output says what went wrong, so the rest may go.
const MAX_OUTPUT: usize = 64 * 1024;

/// The result of a check.
#[derive(Debug)]
pub struct Proof {
    pub command: String,
    /// `None` when the check was stopped or crashed.
    pub code: Option<i32>,
    pub took: Duration,
    /// How many tests passed, when the output says so.
    pub tests: Option<usize>,
    pub output: String,
    state: State,
}

/// Stops a check from another thread.
#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Proof {
    /// Runs `command` in the system shell and waits for it.
    pub fn run(root: &Path, command: &str, stop: &Stop) -> io::Result<Self> {
        // Whatever changes while the check runs makes the proof old from the start.
        let state = State::read(root)?;
        let begin = Instant::now();
        let mut child = shell(command)
            .current_dir(root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let output = Arc::new(Mutex::new(Vec::new()));
        if let Some(pipe) = child.stdout.take() {
            collect(pipe, output.clone());
        }
        if let Some(pipe) = child.stderr.take() {
            collect(pipe, output.clone());
        }
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if stop.0.load(Ordering::Relaxed) {
                kill(&mut child);
                child.wait()?;
                return Err(io::Error::new(io::ErrorKind::Interrupted, "parado"));
            }
            std::thread::sleep(Duration::from_millis(30));
        };
        let took = begin.elapsed();
        // The readers end with the pipes, unless something the check started holds them open.
        let deadline = Instant::now() + Duration::from_secs(1);
        while Arc::strong_count(&output) > 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let output = output.lock().unwrap_or_else(|error| error.into_inner());
        let output = plain(&String::from_utf8_lossy(&output));
        Ok(Self {
            command: command.into(),
            code: status.code(),
            took,
            tests: count_passed(&output),
            output,
            state,
        })
    }

    pub fn passed(&self) -> bool {
        self.code == Some(0)
    }

    /// Whether the files are still the ones the check ran on.
    pub fn holds(&mut self, root: &Path) -> io::Result<bool> {
        self.state.matches(root)
    }
}

/// What every file held.
#[derive(Debug)]
struct State(HashMap<PathBuf, (Stamp, Option<Revision>)>);

impl State {
    fn read(root: &Path) -> io::Result<Self> {
        let files = folder::walk(root)?.into_iter().map(|(path, stamp)| {
            let revision = revision(&root.join(&path));
            (path, (stamp, revision))
        });
        Ok(Self(files.collect()))
    }

    fn matches(&mut self, root: &Path) -> io::Result<bool> {
        let found = folder::walk(root)?;
        if found.len() != self.0.len() {
            return Ok(false);
        }
        for (path, stamp) in found {
            let Some((known, before)) = self.0.get_mut(&path) else {
                return Ok(false);
            };
            if *known == stamp {
                continue;
            }
            // Written again, but perhaps with the same content.
            if before.is_none() || revision(&root.join(&path)) != *before {
                return Ok(false);
            }
            *known = stamp;
        }
        Ok(true)
    }
}

/// `None` for a file too big or locked, which then only its stamp can tell apart.
fn revision(path: &Path) -> Option<Revision> {
    let bytes = folder::read(path).ok()??;
    Some(Revision::of(&bytes))
}

fn collect(mut pipe: impl Read + Send + 'static, output: Arc<Mutex<Vec<u8>>>) {
    std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(count @ 1..) = pipe.read(&mut buffer) {
            let mut output = output.lock().unwrap_or_else(|error| error.into_inner());
            output.extend_from_slice(&buffer[..count]);
            if output.len() > 2 * MAX_OUTPUT {
                let extra = output.len() - MAX_OUTPUT;
                output.drain(..extra);
            }
        }
    });
}

#[cfg(windows)]
fn shell(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut shell = Command::new("cmd");
    // `/S` makes cmd strip only the outer quotes and take the rest as typed.
    shell
        .raw_arg(format!("/D /S /C \"{command}\""))
        .creation_flags(CREATE_NO_WINDOW);
    shell
}

#[cfg(not(windows))]
fn shell(command: &str) -> Command {
    use std::os::unix::process::CommandExt;
    let mut shell = Command::new("sh");
    shell.arg("-c").arg(command).process_group(0);
    shell
}

/// Ends the check and everything it started.
fn kill(child: &mut std::process::Child) {
    let id = child.id();
    let mut killer = if cfg!(windows) {
        shell(&format!("taskkill /T /F /PID {id}"))
    } else {
        shell(&format!("kill -KILL -{id}"))
    };
    let _ = killer.stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
}

/// The text without terminal colors and other control sequences.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(char) = chars.next() {
        match char {
            '\u{1b}' => {
                if chars.next() == Some('[') {
                    chars.by_ref().find(|char| ('@'..='~').contains(char));
                }
            }
            '\r' => {}
            _ => plain.push(char),
        }
    }
    plain
}

/// Adds up the passed tests in the output of the common test runners.
fn count_passed(output: &str) -> Option<usize> {
    let mut total = None;
    for line in output.lines() {
        // Jest and Vitest count files too.
        if line.contains("Test Files") || line.contains("Test Suites") {
            continue;
        }
        let words: Vec<_> = line
            .split(|char: char| char.is_whitespace() || ",;.()".contains(char))
            .filter(|word| !word.is_empty())
            .collect();
        for pair in words.windows(2) {
            let number = match pair {
                [number, "passed" | "passing"] | ["pass", number] => number.parse::<usize>(),
                _ => continue,
            };
            if let Ok(number) = number {
                *total.get_or_insert(0) += number;
            }
        }
    }
    total
}

/// The check a project of this kind usually has.
pub fn usual_check(root: &Path) -> Option<&'static str> {
    let has = |name: &str| root.join(name).is_file();
    if has("Cargo.toml") {
        return Some("cargo test");
    }
    if has("go.mod") {
        return Some("go test ./...");
    }
    if std::fs::read_to_string(root.join("package.json"))
        .is_ok_and(|text| text.contains("\"test\""))
    {
        return Some("npm test");
    }
    (has("pyproject.toml") || has("pytest.ini") || has("setup.py")).then_some("pytest")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn folder() -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("a.txt"), "um").unwrap();
        fs::write(folder.path().join(".gitignore"), "saida\n").unwrap();
        folder
    }

    #[test]
    fn a_proof_expires_only_when_content_changes() {
        let folder = folder();
        let root = folder.path();
        let mut proof = Proof::run(root, "echo 3 passed> saida", &Stop::default()).unwrap();
        assert!(proof.passed());
        assert!(proof.holds(root).unwrap(), "arquivo ignorado não conta");

        fs::write(root.join("a.txt"), "um").unwrap();
        assert!(proof.holds(root).unwrap(), "mesmo conteúdo");
        fs::write(root.join("a.txt"), "dois").unwrap();
        assert!(!proof.holds(root).unwrap());
        fs::write(root.join("a.txt"), "um").unwrap();
        assert!(proof.holds(root).unwrap(), "voltou a ser o mesmo");
        fs::write(root.join("b.txt"), "").unwrap();
        assert!(!proof.holds(root).unwrap());
    }

    #[test]
    fn a_check_that_edits_the_project_proves_nothing() {
        let folder = folder();
        let mut proof = Proof::run(folder.path(), "echo x> a.txt", &Stop::default()).unwrap();
        assert!(proof.passed());
        assert!(!proof.holds(folder.path()).unwrap());
    }

    #[test]
    fn keeps_exit_code_quotes_and_output_of_both_streams() {
        let folder = folder();
        let command = "echo \"a b\" && echo erro 1>&2 && exit 3";
        let proof = Proof::run(folder.path(), command, &Stop::default()).unwrap();
        assert_eq!(proof.code, Some(3));
        assert!(!proof.passed());
        assert!(proof.output.contains("a b"), "{}", proof.output);
        assert!(proof.output.contains("erro"));
    }

    #[test]
    fn stopping_ends_what_the_check_started() {
        let folder = folder();
        let stop = Stop::default();
        let begin = Instant::now();
        let from_outside = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            from_outside.stop();
        });
        let command = match cfg!(windows) {
            true => "ping -n 20 127.0.0.1 && echo x> fim.txt",
            false => "sleep 20 && echo x> fim.txt",
        };
        assert!(Proof::run(folder.path(), command, &stop).is_err());
        assert!(begin.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn counts_tests_of_the_common_runners() {
        let cases = [
            (
                "test result: ok. 34 passed; 0 failed;\ntest result: ok. 2 passed; 0 failed",
                36,
            ),
            ("===== 5 passed, 1 warning in 0.12s =====", 5),
            (" Test Files  3 passed (3)\n      Tests  12 passed (12)", 12),
            (
                "Test Suites: 1 passed, 1 total\nTests:       7 passed, 7 total",
                7,
            ),
            ("# tests 4\n# pass 4\n# fail 0", 4),
            ("test result: ok. 0 passed; 0 failed", 0),
        ];
        for (output, expected) in cases {
            assert_eq!(count_passed(output), Some(expected), "{output}");
        }
        assert_eq!(count_passed("ok  exemplo.com/a 0.3s"), None);
        assert_eq!(plain("\u{1b}[32m2 passed\u{1b}[0m\r\n"), "2 passed\n");
    }
}
