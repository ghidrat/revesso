//! Two agents answer the same request, each in its own copy of the folder. Their answers are
//! then laid over each other: what both did, what only one did, and where they disagree.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use files::Revision;
use similar::{Algorithm, DiffTag};
use tempfile::TempDir;

use crate::Error;
use crate::folder::{self, Stamp};

/// For one copy; a duel makes three.
const MAX_SIZE: u64 = 1024 * 1024 * 1024;
/// Tells the copies apart from other temporary folders.
const PREFIX: &str = "duelo-";
/// Copies this old were left by an IDE that ended in the middle of a duel.
const STALE: Duration = Duration::from_secs(24 * 60 * 60);
const TIME_LIMIT: Duration = Duration::from_millis(500);

/// A temporary copy of a project folder, without what `.gitignore` names.
struct Copy {
    folder: Option<TempDir>,
    root: PathBuf,
}

impl Copy {
    fn new(root: &Path, files: &HashMap<PathBuf, Stamp>) -> io::Result<Self> {
        let folder = tempfile::Builder::new().prefix(PREFIX).tempdir()?;
        // Agents show the name of the folder they work in.
        let copy = folder
            .path()
            .join(root.file_name().unwrap_or("projeto".as_ref()));
        fs::create_dir_all(&copy)?;
        for path in files.keys() {
            let target = copy.join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            match fs::copy(root.join(path), target) {
                // Gone since the listing.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => drop(result?),
            }
        }
        Ok(Self {
            folder: Some(folder),
            root: copy,
        })
    }
}

/// Removes the copies of duels that never got to end.
fn sweep() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > STALE));
        if old && entry.file_name().to_string_lossy().starts_with(PREFIX) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        let Some(folder) = self.folder.take() else {
            return;
        };
        let path = folder.keep();
        // An agent that is still closing holds its folder for a moment.
        let remove = move || {
            for _ in 0..40 {
                if fs::remove_dir_all(&path).is_ok() || !path.exists() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        };
        let _ = std::thread::Builder::new()
            .name("duel-cleanup".into())
            .spawn(remove);
    }
}

pub struct Duel {
    root: PathBuf,
    before: Copy,
    lanes: [Copy; 2],
}

/// What one agent made of a [`Piece`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Version {
    /// Left as it was.
    Same,
    Text(String),
    /// Something that is not text.
    Binary(Vec<u8>),
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agreement {
    Both,
    /// Only the first or the second agent touched it.
    Only(usize),
    Conflict,
}

/// A place where at least one of the agents changed something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub path: PathBuf,
    /// The lines of the original it replaces, or `None` for the whole file.
    pub lines: Option<Range<usize>>,
    /// The original text there. Empty for a new file.
    pub before: String,
    pub after: [Version; 2],
}

impl Piece {
    pub fn agreement(&self) -> Agreement {
        match &self.after {
            [Version::Same, _] => Agreement::Only(1),
            [_, Version::Same] => Agreement::Only(0),
            [one, two] if alike(one, two) => Agreement::Both,
            _ => Agreement::Conflict,
        }
    }
}

/// Spacing alone is no disagreement.
fn alike(one: &Version, two: &Version) -> bool {
    match (one, two) {
        (Version::Text(one), Version::Text(two)) => {
            let words = |text: &str| -> Vec<String> {
                text.split_whitespace().map(str::to_string).collect()
            };
            words(one) == words(two)
        }
        _ => one == two,
    }
}

impl Duel {
    /// Copies `root` for each agent, and once more to compare with.
    pub fn new(root: &Path) -> io::Result<Self> {
        sweep();
        let files = folder::walk(root)?;
        if files.values().map(|stamp| stamp.size()).sum::<u64>() > MAX_SIZE {
            return Err(io::Error::other("a pasta tem mais de 1 GB"));
        }
        let (before, lanes) = std::thread::scope(|scope| {
            let copy = || Copy::new(root, &files);
            let lanes = [scope.spawn(copy), scope.spawn(copy)];
            let before = copy();
            (before, lanes.map(|lane| lane.join()))
        });
        let [one, two] = lanes
            .map(|lane| lane.unwrap_or_else(|_| Err(io::Error::other("a cópia da pasta falhou"))));
        Ok(Self {
            root: root.to_path_buf(),
            before: before?,
            lanes: [one?, two?],
        })
    }

    /// Where agent `lane` works.
    pub fn folder(&self, lane: usize) -> &Path {
        &self.lanes[lane].root
    }

    /// Lays the answers over each other. Files too big to read are left out and named.
    pub fn compare(&self) -> io::Result<(Vec<Piece>, Vec<PathBuf>)> {
        let roots = [&self.before.root, &self.lanes[0].root, &self.lanes[1].root];
        let mut found = Vec::new();
        for root in roots {
            found.push(folder::walk(root)?);
        }
        let paths: BTreeSet<_> = found.iter().flat_map(|files| files.keys()).collect();
        let mut pieces = Vec::new();
        let mut left_out = Vec::new();
        for path in paths {
            let stamps = [0, 1, 2].map(|ix| found[ix].get(path));
            if stamps[0].is_some() && stamps[0] == stamps[1] && stamps[0] == stamps[2] {
                continue;
            }
            let mut contents = [None, None, None];
            let mut big = false;
            for ix in 0..3 {
                if stamps[ix].is_some() {
                    contents[ix] = folder::read(&roots[ix].join(path))?;
                    big |= contents[ix].is_none();
                }
            }
            if big {
                left_out.push(path.clone());
                continue;
            }
            let [before, one, two] = contents;
            pieces.extend(lay_over(path, before.as_deref(), [one, two]));
        }
        Ok((pieces, left_out))
    }

    /// Writes the chosen version of each piece into the real folder. `None` keeps the original.
    ///
    /// Nothing is written if one of the files is no longer what the agents started from.
    pub fn apply(&self, choices: &[(Piece, Option<usize>)]) -> Result<(), Error> {
        let mut files: BTreeMap<&Path, Vec<(&Piece, usize)>> = BTreeMap::new();
        for (piece, choice) in choices {
            if let Some(lane) = choice
                && piece.after[*lane] != Version::Same
            {
                files.entry(&piece.path).or_default().push((piece, *lane));
            }
        }
        let mut writes = Vec::new();
        for (path, chosen) in files {
            let before = read(&self.before.root.join(path))?;
            if read(&self.root.join(path))? != before {
                return Err(Error::Changed(path.to_path_buf()));
            }
            let after = assemble(before.as_deref().unwrap_or_default(), chosen);
            writes.push((path, after, before.map(|bytes| Revision::of(&bytes))));
        }
        for (path, after, expected) in writes {
            folder::put(&self.root, path, after.as_deref(), expected)?;
        }
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
}

fn lay_over(path: &Path, before: Option<&[u8]>, after: [Option<Vec<u8>>; 2]) -> Vec<Piece> {
    if after.iter().all(|after| after.as_deref() == before) {
        return Vec::new();
    }
    if let (Some(before), [Some(one), Some(two)]) = (before, &after)
        && let (Some(before), Some(one), Some(two)) = (text(before), text(one), text(two))
    {
        return lay_lines_over(path, before, [one, two]);
    }
    let version = |after: Option<Vec<u8>>| match after {
        after if after.as_deref() == before => Version::Same,
        None => Version::Deleted,
        Some(bytes) => match text(&bytes) {
            Some(text) => Version::Text(text.to_string()),
            None => Version::Binary(bytes),
        },
    };
    vec![Piece {
        path: path.to_path_buf(),
        lines: None,
        before: before.and_then(text).unwrap_or_default().to_string(),
        after: after.map(version),
    }]
}

/// Lines of the original and what replaces them.
type Edit = (Range<usize>, String);

fn edits(before: &[&str], after: &str) -> Vec<Edit> {
    let after: Vec<&str> = after.split_inclusive('\n').collect();
    let deadline = Some(Instant::now() + TIME_LIMIT);
    similar::capture_diff_slices_deadline(Algorithm::Myers, before, &after, deadline)
        .into_iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .map(|op| (op.old_range(), after[op.new_range()].concat()))
        .fold(Vec::new(), |mut edits: Vec<Edit>, (lines, text)| {
            // A removal and an insertion side by side are one replacement.
            match edits.last_mut() {
                Some((last, before)) if last.end == lines.start => {
                    last.end = lines.end;
                    before.push_str(&text);
                }
                _ => edits.push((lines, text)),
            }
            edits
        })
}

fn lay_lines_over(path: &Path, before: &str, after: [&str; 2]) -> Vec<Piece> {
    let before: Vec<&str> = before.split_inclusive('\n').collect();
    let edits = after.map(|after| edits(&before, after));
    let mut order: Vec<(usize, &Edit)> = Vec::new();
    for (lane, edits) in edits.iter().enumerate() {
        order.extend(edits.iter().map(|edit| (lane, edit)));
    }
    order.sort_by_key(|(_, (lines, _))| (lines.start, lines.end));

    // Edits that touch the same lines have to be decided together.
    let mut groups: Vec<(Range<usize>, [Vec<&Edit>; 2])> = Vec::new();
    for (lane, edit) in order {
        let lines = &edit.0;
        match groups.last_mut() {
            Some((region, group)) if lines.start < region.end || lines.start == region.start => {
                region.end = region.end.max(lines.end);
                group[lane].push(edit);
            }
            _ => {
                let mut group = [Vec::new(), Vec::new()];
                group[lane].push(edit);
                groups.push((lines.clone(), group));
            }
        }
    }
    groups
        .into_iter()
        .map(|(region, group)| Piece {
            path: path.to_path_buf(),
            before: before[region.clone()].concat(),
            after: group.map(|edits| match edits.is_empty() {
                true => Version::Same,
                false => Version::Text(rewrite(&before, &region, &edits)),
            }),
            lines: Some(region),
        })
        .collect()
}

/// The lines `region` of the original with `edits` made.
fn rewrite(before: &[&str], region: &Range<usize>, edits: &[&Edit]) -> String {
    let mut text = String::new();
    let mut line = region.start;
    for (lines, new) in edits {
        text.push_str(&before[line..lines.start].concat());
        text.push_str(new);
        line = lines.end;
    }
    text.push_str(&before[line..region.end].concat());
    text
}

/// The file with the chosen pieces, or `None` if it goes away.
fn assemble(before: &[u8], mut chosen: Vec<(&Piece, usize)>) -> Option<Vec<u8>> {
    let mut lines: Vec<&[u8]> = before.split_inclusive(|byte| *byte == b'\n').collect();
    // From the end, so that earlier line numbers stay right.
    chosen.sort_by_key(|(piece, _)| {
        let start = piece.lines.as_ref().map_or(0, |lines| lines.start);
        let end = piece.lines.as_ref().map_or(0, |lines| lines.end);
        std::cmp::Reverse((start, end))
    });
    for (piece, lane) in chosen {
        let new: &[u8] = match &piece.after[lane] {
            Version::Same => continue,
            Version::Deleted => return None,
            Version::Text(text) => text.as_bytes(),
            Version::Binary(bytes) => bytes,
        };
        let region = piece.lines.clone().unwrap_or(0..lines.len());
        lines.splice(region, [new]);
    }
    Some(lines.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Test {
        folder: TempDir,
        duel: Duel,
    }

    impl Test {
        fn new(files: &[(&str, &str)]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            for (path, text) in files {
                fs::write(folder.path().join(path), text).unwrap();
            }
            let duel = Duel::new(folder.path()).unwrap();
            Self { folder, duel }
        }

        fn edit(&self, lane: usize, path: &str, text: &str) {
            fs::write(self.duel.folder(lane).join(path), text).unwrap();
        }

        fn pieces(&self) -> Vec<Piece> {
            self.duel.compare().unwrap().0
        }

        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.folder.path().join(path)).ok()
        }
    }

    fn agreements(pieces: &[Piece]) -> Vec<Agreement> {
        pieces.iter().map(Piece::agreement).collect()
    }

    const TEXT: &str = "a\nb\nc\nd\ne\nf\ng\nh\n";

    #[test]
    fn maps_agreement_and_applies_a_mix() {
        let test = Test::new(&[("x.txt", TEXT)]);
        test.edit(0, "x.txt", "a\nB\nc\nD1\ne\nf\ng\nh\nfim\n");
        test.edit(1, "x.txt", "a\n  B\nc\nD2\ne\nf\nG\nh\n");
        let pieces = test.pieces();
        use Agreement::{Both, Conflict, Only};
        assert_eq!(
            agreements(&pieces),
            [Both, Conflict, Only(1), Only(0)],
            "{pieces:#?}"
        );

        let choices = [Some(0), Some(1), None, Some(0)];
        let chosen: Vec<_> = pieces.into_iter().zip(choices).collect();
        test.duel.apply(&chosen).unwrap();
        assert_eq!(
            test.read("x.txt").unwrap(),
            "a\nB\nc\nD2\ne\nf\ng\nh\nfim\n"
        );
    }

    #[test]
    fn creates_deletes_and_leaves_ignored_files_home() {
        let test = Test::new(&[
            ("velho.txt", "x\n"),
            (".gitignore", ".env\n"),
            (".env", "s"),
        ]);
        assert!(!test.duel.folder(0).join(".env").exists());
        test.edit(0, "novo.txt", "um\n");
        test.edit(1, "novo.txt", "dois\n");
        fs::remove_file(test.duel.folder(1).join("velho.txt")).unwrap();
        let pieces = test.pieces();
        assert_eq!(
            agreements(&pieces),
            [Agreement::Conflict, Agreement::Only(1)]
        );
        let chosen: Vec<_> = pieces.into_iter().map(|piece| (piece, Some(1))).collect();
        test.duel.apply(&chosen).unwrap();
        assert_eq!(test.read("novo.txt").unwrap(), "dois\n");
        assert_eq!(test.read("velho.txt"), None);
    }

    #[test]
    fn writes_nothing_over_newer_work() {
        let test = Test::new(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
        test.edit(0, "a.txt", "2\n");
        test.edit(0, "b.txt", "2\n");
        fs::write(test.folder.path().join("b.txt"), "meu\n").unwrap();
        let chosen: Vec<_> = test
            .pieces()
            .into_iter()
            .map(|piece| (piece, Some(0)))
            .collect();
        assert!(matches!(test.duel.apply(&chosen), Err(Error::Changed(_))));
        assert_eq!(test.read("a.txt").unwrap(), "1\n");
        assert_eq!(test.read("b.txt").unwrap(), "meu\n");
    }

    #[test]
    fn neighboring_edits_stay_separate_and_overlapping_ones_join() {
        let test = Test::new(&[("x.txt", TEXT)]);
        test.edit(0, "x.txt", "a\nB\nc\nd\ne\nf\nG\nH\n");
        test.edit(1, "x.txt", "a\nb\nC\nd\ne\nf\ng\nH!\n");
        let pieces = test.pieces();
        use Agreement::{Conflict, Only};
        assert_eq!(agreements(&pieces), [Only(0), Only(1), Conflict]);
        let all = |lane| pieces.iter().cloned().map(move |piece| (piece, Some(lane)));
        test.duel.apply(&all(1).collect::<Vec<_>>()).unwrap();
        assert_eq!(test.read("x.txt").unwrap(), "a\nb\nC\nd\ne\nf\ng\nH!\n");
    }

    #[test]
    fn removes_its_copies() {
        let test = Test::new(&[("x.txt", TEXT)]);
        let lane = test.duel.folder(0).to_path_buf();
        drop(test);
        let begin = Instant::now();
        while lane.exists() && begin.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!lane.exists());
    }
}
