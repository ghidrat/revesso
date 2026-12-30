use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use files::Revision;

use crate::Kind;
use crate::diff::{Contents, Diff, Hunk, splice};
use crate::folder::{self, Stamp};

/// Copies stop here; files past it can be reviewed but not put back.
const MAX_COPIES: u64 = 1024 * 1024 * 1024;

/// Where a file's bytes are in the copies.
#[derive(Clone, Copy, Debug)]
struct Copy {
    start: u64,
    size: u64,
}

#[derive(Clone, Copy, Debug)]
struct Known {
    stamp: Stamp,
    /// `None` when the file was too big to keep.
    copy: Option<Copy>,
}

/// A file that is not what the user last agreed to.
#[derive(Clone, Debug)]
pub struct Change {
    /// Relative to the folder.
    pub path: PathBuf,
    pub kind: Kind,
    pub diff: Diff,
    /// Whether the earlier file can be put back.
    pub reversible: bool,
    /// The file as compared, `None` when it does not exist.
    seen: Option<Seen>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Bytes(Revision),
    /// Too big to read.
    Stamp(Stamp),
}

impl PartialEq for Change {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path && self.seen == other.seen && self.diff == other.diff
    }
}

/// How much of a change to decide on.
#[derive(Clone, Debug)]
pub enum Part {
    All,
    Hunk(Hunk),
}

#[derive(Debug)]
pub enum Error {
    /// The file is no longer the one the user saw.
    Changed(PathBuf),
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed(path) => write!(
                f,
                "{} mudou depois de mostrado. Confira de novo.",
                path.display()
            ),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// What one decision replaced.
struct Undo {
    path: PathBuf,
    known: Option<Known>,
    /// The file before and after a rejection. An acceptance leaves the disk alone.
    disk: Option<(Option<Copy>, Option<Revision>)>,
}

/// A copy of the folder as the user last agreed to it.
///
/// It follows `.gitignore` and leaves the folder itself, `.git` included, untouched.
/// The copies are in one unnamed temporary file that ends with the process.
pub struct Baseline {
    root: PathBuf,
    copies: File,
    size: u64,
    files: HashMap<PathBuf, Known>,
    /// Paths changed by the agent and not decided yet.
    pending: BTreeSet<PathBuf>,
    /// When the latest turn began.
    began: SystemTime,
    undo: Vec<Undo>,
}

impl Baseline {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        Ok(Self {
            root,
            copies: tempfile::tempfile()?,
            size: 0,
            files: HashMap::new(),
            pending: BTreeSet::new(),
            began: SystemTime::now(),
            undo: Vec::new(),
        })
    }

    /// Agrees to everything except undecided changes. Call it before the agent acts.
    pub fn begin(&mut self) -> io::Result<()> {
        self.began = SystemTime::now();
        let found = folder::walk(&self.root)?;
        self.files
            .retain(|path, _| found.contains_key(path) || self.pending.contains(path));
        for (path, stamp) in found {
            let same = self
                .files
                .get(&path)
                .is_some_and(|known| known.stamp == stamp);
            if same || self.pending.contains(&path) {
                continue;
            }
            let copy = match folder::read(&self.root.join(&path)) {
                Ok(Some(bytes)) => self.keep(&bytes)?,
                // Gone, too big or locked by another program.
                _ => None,
            };
            self.files.insert(path, Known { stamp, copy });
        }
        Ok(())
    }

    /// Finds what changed since [`Self::begin`]. Call it when the agent is done.
    pub fn end(&mut self) -> io::Result<Vec<Change>> {
        let found = folder::walk(&self.root)?;
        let differs = |(path, stamp): (&PathBuf, &Stamp)| {
            self.files
                .get(path)
                .is_none_or(|known| known.stamp != *stamp)
                .then(|| path.clone())
        };
        let mut suspects: Vec<_> = found.iter().filter_map(differs).collect();
        // With new ignore rules a file can come into view without being new. Rejecting it
        // would delete something the agent never made.
        if suspects
            .iter()
            .any(|path| path.file_name().is_some_and(|name| name == ".gitignore"))
            || self
                .files
                .keys()
                .any(|path| path.ends_with(".gitignore") && !found.contains_key(path))
        {
            suspects.retain(|path| {
                self.files.contains_key(path)
                    || fs::metadata(self.root.join(path))
                        .and_then(|metadata| metadata.created())
                        .is_ok_and(|created| created >= self.began)
            });
        }
        suspects.extend(
            self.files
                .keys()
                .filter(|path| !found.contains_key(*path))
                .cloned(),
        );
        self.pending.extend(suspects);
        self.pending()
    }

    /// Compares the undecided files again. Those back to what they were are dropped.
    pub fn pending(&mut self) -> io::Result<Vec<Change>> {
        let mut changes = Vec::new();
        for path in self.pending.clone() {
            match self.compare(&path)? {
                Some(change) => changes.push(change),
                None => {
                    self.pending.remove(&path);
                }
            }
        }
        Ok(changes)
    }

    fn compare(&mut self, path: &Path) -> io::Result<Option<Change>> {
        let known = self.files.get(path).copied();
        let stamp = folder::stamp(&self.root.join(path));
        let kind = match (known, stamp) {
            (None, None) => return Ok(None),
            (None, Some(_)) => Kind::Created,
            (Some(_), None) => Kind::Deleted,
            (Some(known), Some(stamp)) if known.stamp == stamp => return Ok(None),
            (Some(_), Some(_)) => Kind::Modified,
        };
        let old = match known {
            Some(known) => self.copy(known.copy)?,
            None => Some(Vec::new()),
        };
        let new = match stamp {
            // Another program may hold the file; its change still has to show.
            Some(_) => folder::read(&self.root.join(path)).unwrap_or_default(),
            None => Some(Vec::new()),
        };
        let seen = stamp.map(|stamp| match &new {
            Some(bytes) => Seen::Bytes(Revision::of(bytes)),
            None => Seen::Stamp(stamp),
        });
        let diff = match (&old, &new) {
            (Some(old), Some(new)) => {
                if kind == Kind::Modified && old == new {
                    if let (Some(known), Some(stamp)) = (self.files.get_mut(path), stamp) {
                        known.stamp = stamp;
                    }
                    return Ok(None);
                }
                Diff::new(&path.to_string_lossy(), old, new)
            }
            _ => Diff::without_lines(Contents::TooBig),
        };
        Ok(Some(Change {
            path: path.to_path_buf(),
            kind,
            diff,
            reversible: old.is_some() && new.is_some(),
            seen,
        }))
    }

    /// Agrees to a change as the user saw it.
    pub fn accept(&mut self, change: &Change, part: Part) -> Result<(), Error> {
        self.undo.clear();
        self.accept_one(change, part)
    }

    pub fn accept_all(&mut self, changes: &[Change]) -> Result<(), Error> {
        self.undo.clear();
        changes
            .iter()
            .try_for_each(|change| self.accept_one(change, Part::All))
    }

    fn accept_one(&mut self, change: &Change, part: Part) -> Result<(), Error> {
        let path = &change.path;
        let new = self.unchanged(change)?;
        let before = self.files.get(path).copied();
        let known = match (part, folder::stamp(&self.root.join(path))) {
            (_, None) => None,
            (Part::All, Some(stamp)) => Some(Known {
                stamp,
                copy: match new {
                    Some(bytes) => self.keep(&bytes)?,
                    None => None,
                },
            }),
            (Part::Hunk(hunk), Some(stamp)) => {
                let (Some(old), Some(new)) = (self.saved(path)?, new) else {
                    return Err(Error::Changed(path.clone()));
                };
                let merged = splice(&old, &hunk.old, &new, &hunk.new);
                Some(Known {
                    // Another file than the one on disk, so its stamp must not match.
                    stamp: stamp.unlike_any(),
                    copy: self.keep(&merged)?,
                })
            }
        };
        match known {
            Some(known) => self.files.insert(path.clone(), known),
            None => self.files.remove(path),
        };
        self.undo.push(Undo {
            path: path.clone(),
            known: before,
            disk: None,
        });
        Ok(())
    }

    /// Puts back what the user had before a change they saw.
    pub fn reject(&mut self, change: &Change, part: Part) -> Result<(), Error> {
        self.undo.clear();
        self.reject_one(change, part)
    }

    /// Rejects what can be put back and leaves the rest pending.
    pub fn reject_all(&mut self, changes: &[Change]) -> Result<(), Error> {
        self.undo.clear();
        changes
            .iter()
            .filter(|change| change.reversible)
            .try_for_each(|change| self.reject_one(change, Part::All))
    }

    fn reject_one(&mut self, change: &Change, part: Part) -> Result<(), Error> {
        let path = &change.path;
        let new = self.unchanged(change)?;
        let old = match self.files.contains_key(path) {
            true => Some(self.saved(path)?.ok_or_else(too_big)?),
            false => None,
        };
        let result = match (part, &old, &new) {
            (Part::Hunk(hunk), Some(old), Some(new)) => {
                Some(splice(new, &hunk.new, old, &hunk.old))
            }
            _ => old,
        };
        let kept = match &new {
            // Without a copy there would be no way back from a mistaken click.
            Some(bytes) => Some(self.keep(bytes)?.ok_or_else(too_big)?),
            None if change.seen.is_some() => return Err(too_big().into()),
            None => None,
        };
        let expected = new.as_deref().map(Revision::of);
        let after = folder::put(&self.root, path, result.as_deref(), expected)?;
        let known = self.files.get(path).copied();
        self.undo.push(Undo {
            path: path.clone(),
            known,
            disk: Some((kept, after)),
        });
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Takes back the latest decision. Files changed since then stay as they are.
    pub fn undo(&mut self) -> Result<(), Error> {
        let mut result = Ok(());
        for undo in std::mem::take(&mut self.undo) {
            if let Some((before, after)) = undo.disk {
                let bytes = self.copy(before)?;
                if let Err(error) = folder::put(&self.root, &undo.path, bytes.as_deref(), after) {
                    result = Err(error);
                    continue;
                }
            }
            match undo.known {
                Some(known) => self.files.insert(undo.path.clone(), known),
                None => self.files.remove(&undo.path),
            };
            self.pending.insert(undo.path);
        }
        result
    }

    /// The user saved a file. If nobody else had changed it, that is no change to review.
    pub fn saved_by_user(&mut self, path: &Path, before: Revision) -> io::Result<()> {
        let Ok(path) = path.strip_prefix(&self.root).map(Path::to_path_buf) else {
            return Ok(());
        };
        let same = self
            .saved(&path)?
            .is_some_and(|bytes| Revision::of(&bytes) == before);
        if same
            && let Some(stamp) = folder::stamp(&self.root.join(&path))
            && let Some(bytes) = folder::read(&self.root.join(&path))?
        {
            let copy = self.keep(&bytes)?;
            self.files.insert(path, Known { stamp, copy });
        }
        Ok(())
    }

    /// The file on disk, if it is still the one in `change`.
    fn unchanged(&self, change: &Change) -> Result<Option<Vec<u8>>, Error> {
        let changed = || Error::Changed(change.path.clone());
        let stamp = folder::stamp(&self.root.join(&change.path));
        match (change.seen, stamp) {
            (None, None) => Ok(None),
            (Some(Seen::Stamp(seen)), Some(stamp)) if seen == stamp => Ok(None),
            (Some(Seen::Bytes(seen)), Some(_)) => {
                match folder::read(&self.root.join(&change.path))? {
                    Some(bytes) if Revision::of(&bytes) == seen => Ok(Some(bytes)),
                    _ => Err(changed()),
                }
            }
            _ => Err(changed()),
        }
    }

    /// Appends to the copies, or returns `None` when they are full.
    fn keep(&mut self, bytes: &[u8]) -> io::Result<Option<Copy>> {
        let size = bytes.len() as u64;
        if self.size + size > MAX_COPIES {
            return Ok(None);
        }
        let start = self.size;
        self.copies.seek(SeekFrom::Start(start))?;
        self.copies.write_all(bytes)?;
        self.size += size;
        Ok(Some(Copy { start, size }))
    }

    fn copy(&mut self, copy: Option<Copy>) -> io::Result<Option<Vec<u8>>> {
        let Some(copy) = copy else {
            return Ok(None);
        };
        let mut bytes = vec![0; copy.size as usize];
        self.copies.seek(SeekFrom::Start(copy.start))?;
        self.copies.read_exact(&mut bytes)?;
        Ok(Some(bytes))
    }

    /// The agreed version of a file, if it was kept.
    fn saved(&mut self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        let copy = self.files.get(path).and_then(|known| known.copy);
        self.copy(copy)
    }
}

fn too_big() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "o arquivo é grande demais para desfazer pela IDE",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::MAX_FILE_SIZE;

    struct Folder {
        dir: tempfile::TempDir,
        baseline: Baseline,
    }

    impl Folder {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let baseline = Baseline::new(dir.path().to_path_buf()).unwrap();
            let mut folder = Self { dir, baseline };
            files
                .iter()
                .for_each(|(path, text)| folder.write(path, text));
            folder.baseline.begin().unwrap();
            folder
        }

        fn write(&mut self, path: &str, text: &str) {
            let path = self.dir.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn remove(&self, path: &str) {
            fs::remove_file(self.dir.path().join(path)).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.dir.path().join(path)).ok()
        }

        fn end(&mut self) -> Vec<Change> {
            self.baseline.end().unwrap()
        }
    }

    fn kinds(changes: &[Change]) -> Vec<(&str, Kind)> {
        changes
            .iter()
            .map(|change| (change.path.to_str().unwrap(), change.kind))
            .collect()
    }

    fn lines(edit: impl Fn(usize) -> String) -> String {
        (0..40).map(edit).collect()
    }

    #[test]
    fn rejecting_everything_restores_exact_bytes_and_undo_brings_it_back() {
        let mut folder = Folder::new(&[
            ("a.txt", "\u{feff}um\r\ndois\n"),
            ("sub/b.txt", "b"),
            ("igual.txt", "x"),
        ]);
        folder.write("a.txt", "um\n");
        folder.remove("sub/b.txt");
        fs::remove_dir(folder.dir.path().join("sub")).unwrap();
        folder.write("novo/c.txt", "c");
        let changes = folder.end();
        let new = Path::new("novo").join("c.txt");
        let gone = Path::new("sub").join("b.txt");
        assert_eq!(
            kinds(&changes),
            [
                ("a.txt", Kind::Modified),
                (new.to_str().unwrap(), Kind::Created),
                (gone.to_str().unwrap(), Kind::Deleted),
            ]
        );

        folder.baseline.reject_all(&changes).unwrap();
        assert_eq!(folder.read("a.txt").unwrap(), "\u{feff}um\r\ndois\n");
        assert_eq!(folder.read("sub/b.txt").unwrap(), "b");
        assert_eq!(folder.read("novo/c.txt"), None);
        assert!(folder.baseline.pending().unwrap().is_empty());

        folder.baseline.undo().unwrap();
        assert_eq!(folder.read("a.txt").unwrap(), "um\n");
        assert_eq!(folder.read("sub/b.txt"), None);
        assert_eq!(folder.read("novo/c.txt").unwrap(), "c");
        assert_eq!(folder.baseline.pending().unwrap(), changes);
    }

    #[test]
    fn accepted_changes_become_the_new_baseline() {
        let mut folder = Folder::new(&[("a.txt", "1")]);
        folder.write("a.txt", "2");
        let changes = folder.end();
        folder.baseline.accept_all(&changes).unwrap();
        assert!(folder.baseline.pending().unwrap().is_empty());

        folder.baseline.begin().unwrap();
        folder.write("a.txt", "3");
        let changes = folder.end();
        folder.baseline.reject_all(&changes).unwrap();
        assert_eq!(folder.read("a.txt").unwrap(), "2");
    }

    #[test]
    fn hunks_are_decided_one_by_one() {
        let original = lines(|n| format!("{n}\r\n"));
        let edited = lines(|n| match n {
            2 | 20 | 38 => format!("agente {n}\r\n"),
            _ => format!("{n}\r\n"),
        });
        let mut folder = Folder::new(&[("a.txt", &original)]);
        folder.write("a.txt", &edited);
        let change = folder.end().remove(0);
        assert_eq!(change.diff.hunks.len(), 3);

        let part = Part::Hunk(change.diff.hunks[1].clone());
        folder.baseline.reject(&change, part).unwrap();
        let change = folder.baseline.pending().unwrap().remove(0);
        assert_eq!(change.diff.hunks.len(), 2);

        let part = Part::Hunk(change.diff.hunks[0].clone());
        folder.baseline.accept(&change, part).unwrap();
        let change = folder.baseline.pending().unwrap().remove(0);
        assert_eq!(change.diff.hunks.len(), 1);

        folder.baseline.reject(&change, Part::All).unwrap();
        assert!(folder.baseline.pending().unwrap().is_empty());
        let expected = lines(|n| match n {
            2 => "agente 2\r\n".into(),
            _ => format!("{n}\r\n"),
        });
        assert_eq!(folder.read("a.txt").unwrap(), expected);
    }

    #[test]
    fn a_file_changed_after_it_was_shown_is_left_alone() {
        let mut folder = Folder::new(&[("a.txt", "1")]);
        folder.write("a.txt", "2");
        folder.write("novo.txt", "n");
        let changes = folder.end();
        folder.write("a.txt", "meu");
        folder.write("novo.txt", "meu também");
        for change in &changes {
            let rejected = folder.baseline.reject(change, Part::All);
            assert!(matches!(rejected, Err(Error::Changed(_))));
            let accepted = folder.baseline.accept(change, Part::All);
            assert!(matches!(accepted, Err(Error::Changed(_))));
        }
        assert_eq!(folder.read("a.txt").unwrap(), "meu");
        assert_eq!(folder.read("novo.txt").unwrap(), "meu também");
        assert_eq!(folder.baseline.pending().unwrap().len(), 2);
    }

    #[test]
    fn undecided_changes_survive_the_next_turn_and_user_edits_are_not_the_agents() {
        let mut folder = Folder::new(&[("a.txt", "1"), ("meu.txt", "1"), ("salvo.txt", "1")]);
        folder.write("a.txt", "2");
        folder.end();
        folder.write("meu.txt", "editado entre turnos");
        folder.baseline.begin().unwrap();
        folder.write("a.txt", "22");
        folder.write("salvo.txt", "salvo durante o turno");
        let path = folder.dir.path().join("salvo.txt");
        folder
            .baseline
            .saved_by_user(&path, Revision::of(b"1"))
            .unwrap();
        let changes = folder.end();
        assert_eq!(kinds(&changes), [("a.txt", Kind::Modified)]);
        folder.baseline.reject_all(&changes).unwrap();
        assert_eq!(folder.read("a.txt").unwrap(), "1");
    }

    #[test]
    fn new_ignore_rules_neither_delete_nor_hide_files() {
        let mut folder = Folder::new(&[
            (".gitignore", "segredo.txt\n"),
            ("segredo.txt", "do usuário"),
            ("visto.txt", "1"),
        ]);
        std::thread::sleep(std::time::Duration::from_millis(30));
        folder.baseline.begin().unwrap();
        folder.write(".gitignore", "visto.txt\n");
        folder.write("visto.txt", "22");
        folder.write("novo.txt", "n");
        let changes = folder.end();
        assert_eq!(
            kinds(&changes),
            [
                (".gitignore", Kind::Modified),
                ("novo.txt", Kind::Created),
                ("visto.txt", Kind::Modified),
            ]
        );
        folder.baseline.reject_all(&changes).unwrap();
        assert_eq!(folder.read("segredo.txt").unwrap(), "do usuário");
        assert_eq!(folder.read("visto.txt").unwrap(), "1");
    }

    #[test]
    fn a_file_too_big_to_keep_is_shown_but_never_lost() {
        let big = "x".repeat(MAX_FILE_SIZE as usize + 1);
        let mut folder = Folder::new(&[("grande.txt", &big)]);
        folder.write("grande.txt", "pequeno");
        folder.write("novo.txt", &big);
        let changes = folder.end();
        assert!(changes.iter().all(|change| !change.reversible));
        assert_eq!(changes.len(), 2);
        folder.baseline.reject_all(&changes).unwrap();
        for change in &changes {
            assert!(folder.baseline.reject(change, Part::All).is_err());
        }
        assert_eq!(folder.read("grande.txt").unwrap(), "pequeno");
        assert!(folder.read("novo.txt").is_some());
        folder.baseline.accept_all(&changes).unwrap();
        assert!(folder.baseline.pending().unwrap().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_file_stays_under_review() {
        use std::os::windows::fs::OpenOptionsExt;
        let mut folder = Folder::new(&[("a.txt", "1"), ("b.txt", "1")]);
        folder.write("a.txt", "22");
        folder.write("b.txt", "22");
        let path = folder.dir.path().join("a.txt");
        let lock = File::options().read(true).share_mode(0).open(path).unwrap();
        let changes = folder.end();
        assert_eq!(changes.len(), 2);
        assert!(!changes[0].reversible);
        drop(lock);
        let changes = folder.baseline.pending().unwrap();
        folder.baseline.reject_all(&changes).unwrap();
        assert_eq!(folder.read("a.txt").unwrap(), "1");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_swapped_for_a_link_is_not_followed() {
        let outside = tempfile::tempdir().unwrap();
        let mut folder = Folder::new(&[("sub/a.txt", "1")]);
        let sub = folder.dir.path().join("sub");
        fs::remove_dir_all(&sub).unwrap();
        let linked = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&sub)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(linked.status.success());
        let changes = folder.end();
        assert_eq!(changes[0].kind, Kind::Deleted);
        assert!(folder.baseline.reject(&changes[0], Part::All).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        fs::remove_dir(&sub).unwrap();
    }
}
