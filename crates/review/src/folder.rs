//! Reading a project folder: which files count, and how to tell them apart cheaply.

use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use files::{Revision, SaveError};
use ignore::WalkBuilder;

use crate::Error;

/// Files above this are neither copied nor compared line by line.
pub(crate) const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;
/// Past this the folder is no project, and copying it would take minutes.
const MAX_FILES: usize = 100_000;
/// Never worth copying, even where no `.gitignore` says so.
const SKIPPED: [&str; 4] = [".git", "node_modules", "__pycache__", ".venv"];

/// Tells a file apart from its earlier self without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    fn of(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }

    pub(crate) fn size(self) -> u64 {
        self.size
    }

    /// Matches no file on disk, whatever its content.
    pub(crate) fn unlike_any(self) -> Self {
        Self {
            modified: None,
            ..self
        }
    }
}

/// Every file of the project, by path relative to `root`. It follows `.gitignore`.
pub(crate) fn walk(root: &Path) -> io::Result<HashMap<PathBuf, Stamp>> {
    let entries = WalkBuilder::new(root)
        .hidden(false)
        .ignore(false)
        .require_git(false)
        .filter_entry(|entry| {
            !entry
                .file_name()
                .to_str()
                .is_some_and(|name| SKIPPED.contains(&name))
        })
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()));
    let mut files = HashMap::new();
    for entry in entries {
        if files.len() == MAX_FILES {
            return Err(io::Error::other("a pasta tem mais de 100 mil arquivos"));
        }
        if let (Ok(path), Ok(metadata)) = (entry.path().strip_prefix(root), entry.metadata()) {
            files.insert(path.to_path_buf(), Stamp::of(&metadata));
        }
    }
    Ok(files)
}

/// `None` unless `path` is a regular file.
pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    fs::symlink_metadata(path)
        .ok()
        .filter(Metadata::is_file)
        .map(|metadata| Stamp::of(&metadata))
}

/// The file on disk, or `None` if it is too big.
pub(crate) fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_SIZE + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_FILE_SIZE).then_some(bytes))
}

/// Makes `path` hold `bytes`, or not exist, if it is still what `expected` says.
pub(crate) fn put(
    root: &Path,
    path: &Path,
    bytes: Option<&[u8]>,
    expected: Option<Revision>,
) -> Result<Option<Revision>, Error> {
    let full = root.join(path);
    let changed = || Error::Changed(path.to_path_buf());
    let parent = full.parent().unwrap_or(root);
    if bytes.is_some() {
        fs::create_dir_all(parent)?;
    }
    // A folder swapped for a link would send the write somewhere else.
    if let Ok(parent) = fs::canonicalize(parent)
        && !parent.starts_with(fs::canonicalize(root)?)
    {
        return Err(changed());
    }
    if expected.is_none() && fs::symlink_metadata(&full).is_ok() {
        return Err(changed());
    }
    match bytes {
        Some(bytes) => match files::replace(&full, bytes, expected) {
            Ok(revision) => Ok(Some(revision)),
            Err(SaveError::Changed) => Err(changed()),
            Err(SaveError::Io(error)) => Err(error.into()),
        },
        None => {
            if let Some(expected) = expected {
                if Revision::of(&fs::read(&full)?) != expected {
                    return Err(changed());
                }
                fs::remove_file(&full)?;
            }
            Ok(None)
        }
    }
}
