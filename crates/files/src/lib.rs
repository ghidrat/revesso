//! Disk access for the editor: folders, text files and change notifications.

use std::collections::HashSet;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use futures::channel::mpsc::UnboundedSender;
use notify::{EventKind, RecursiveMode, Watcher};

const MAX_FILE_SIZE: u64 = 64 * 1024 * 1024;
const BOM: &str = "\u{feff}";

/// Identifies the exact bytes a file had on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revision(u64);

impl Revision {
    pub fn of(bytes: &[u8]) -> Self {
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        Self(hasher.finish())
    }
}

/// What the editor does not show but a save has to put back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Format {
    bom: bool,
    crlf: bool,
}

#[derive(Debug)]
pub struct Loaded {
    pub text: String,
    pub format: Format,
    pub revision: Revision,
}

#[derive(Debug)]
pub enum SaveError {
    /// The file on disk is not the one that was loaded.
    Changed,
    Io(io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("o arquivo mudou no disco"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Loads a UTF-8 text file. Anything else is refused, because saving it back would corrupt it.
pub fn load(path: &Path) -> io::Result<Loaded> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidData, message);
    if std::fs::metadata(path)?.len() > MAX_FILE_SIZE {
        return Err(invalid("arquivo maior que 64 MB"));
    }
    let bytes = std::fs::read(path)?;
    let revision = Revision::of(&bytes);
    if bytes.contains(&0) {
        return Err(invalid("arquivo binário"));
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid("o arquivo não é UTF-8"))?;

    let (bom, text) = match text.strip_prefix(BOM) {
        Some(rest) => (true, rest.to_string()),
        None => (false, text),
    };
    // Mixed line endings stay in the text as they are, so a save changes only what was edited.
    let pairs = text.matches("\r\n").count();
    let crlf = pairs > 0 && pairs == text.matches('\n').count();
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    Ok(Loaded {
        text,
        format: Format { bom, crlf },
        revision,
    })
}

/// Writes the whole file or leaves the old one intact. With `expected`, refuses to replace
/// a file that is no longer the one loaded.
pub fn save(
    path: &Path,
    text: &str,
    format: Format,
    expected: Option<Revision>,
) -> Result<Revision, SaveError> {
    let mut bytes = Vec::with_capacity(text.len() + 3);
    if format.bom {
        bytes.extend_from_slice(BOM.as_bytes());
    }
    if format.crlf {
        bytes.extend_from_slice(text.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
    } else {
        bytes.extend_from_slice(text.as_bytes());
    }
    replace(path, &bytes, expected)
}

/// [`save`] for exact bytes.
pub fn replace(
    path: &Path,
    bytes: &[u8],
    expected: Option<Revision>,
) -> Result<Revision, SaveError> {
    // Replace the file a link points to, not the link.
    let path = match std::fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_path_buf(),
        Err(error) => return Err(error.into()),
    };
    if let Some(expected) = expected {
        match std::fs::read(&path) {
            Ok(bytes) if Revision::of(&bytes) == expected => {}
            Ok(_) => return Err(SaveError::Changed),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(SaveError::Changed);
            }
            Err(error) => return Err(error.into()),
        }
    }

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let written = write_and_replace(&temporary, &path, bytes);
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written?;
    Ok(Revision::of(bytes))
}

fn write_and_replace(temporary: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(temporary)?;
    file.write_all(bytes)?;
    if let Ok(metadata) = std::fs::metadata(path) {
        file.set_permissions(metadata.permissions())?;
    }
    file.sync_all()?;
    drop(file);
    std::fs::rename(temporary, path)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// Lists one folder: folders first, then files, by name.
pub fn list(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut entries: Vec<Entry> = std::fs::read_dir(folder)?
        .flatten()
        .filter(|entry| entry.file_name() != ".git")
        .map(|entry| {
            let path = entry.path();
            Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                is_dir: path.is_dir(),
                path,
            }
        })
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.is_dir, entry.name.to_lowercase()));
    Ok(entries)
}

/// Keeps notifications coming until dropped.
pub struct Watch {
    _watcher: notify::RecommendedWatcher,
}

/// Reports paths created, changed or removed anywhere under `folder`.
pub fn watch(folder: &Path, changes: UnboundedSender<HashSet<PathBuf>>) -> io::Result<Watch> {
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !matches!(event.kind, EventKind::Access(_))
        {
            let _ = changes.unbounded_send(event.paths.into_iter().collect());
        }
    })
    .map_err(io::Error::other)?;
    watcher
        .watch(folder, RecursiveMode::Recursive)
        .map_err(io::Error::other)?;
    Ok(Watch { _watcher: watcher })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(original: &[u8], edit: impl Fn(&str) -> String) -> Vec<u8> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        std::fs::write(&path, original).unwrap();
        let file = load(&path).unwrap();
        save(&path, &edit(&file.text), file.format, Some(file.revision)).unwrap();
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
        std::fs::read(&path).unwrap()
    }

    #[test]
    fn keeps_bom_and_crlf() {
        let saved = round_trip(b"\xef\xbb\xbfa\r\nb\r\n", |text| {
            assert_eq!(text, "a\nb\n");
            format!("{text}c\n")
        });
        assert_eq!(saved, b"\xef\xbb\xbfa\r\nb\r\nc\r\n");
    }

    #[test]
    fn keeps_mixed_line_endings() {
        let original = b"a\r\nb\nc\r\n";
        assert_eq!(round_trip(original, str::to_string), original);
    }

    #[test]
    fn refuses_to_replace_a_changed_or_removed_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        std::fs::write(&path, "um").unwrap();
        let file = load(&path).unwrap();

        std::fs::write(&path, "agente").unwrap();
        let result = save(&path, "meu", file.format, Some(file.revision));
        assert!(matches!(result, Err(SaveError::Changed)));
        assert_eq!(std::fs::read(&path).unwrap(), b"agente");

        std::fs::remove_file(&path).unwrap();
        let result = save(&path, "meu", file.format, Some(file.revision));
        assert!(matches!(result, Err(SaveError::Changed)));

        save(&path, "meu", file.format, None).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"meu");
    }

    #[test]
    fn failed_save_keeps_the_file_and_leaves_no_temporary() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.txt");
        std::fs::create_dir(&path).unwrap();
        assert!(save(&path, "x", Format::default(), None).is_err());
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn refuses_files_it_could_corrupt() {
        let folder = tempfile::tempdir().unwrap();
        for bytes in [&b"a\0b"[..], &b"caf\xe9"[..]] {
            let path = folder.path().join("a");
            std::fs::write(&path, bytes).unwrap();
            assert!(load(&path).is_err());
        }
    }

    #[test]
    fn lists_folders_first() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.txt"), "").unwrap();
        std::fs::write(folder.path().join("B.txt"), "").unwrap();
        std::fs::create_dir(folder.path().join("z")).unwrap();
        std::fs::create_dir(folder.path().join(".git")).unwrap();
        let names: Vec<_> = list(folder.path())
            .unwrap()
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, ["z", "a.txt", "B.txt"]);
    }
}
