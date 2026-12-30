use std::fmt::Write;
use std::ops::Range;
use std::time::{Duration, Instant};

use similar::{Algorithm, DiffOp, DiffTag};

const CONTEXT: usize = 3;
/// Past this the diff is still right, only longer than it could be.
const TIME_LIMIT: Duration = Duration::from_millis(500);

/// A run of changes with the lines around it. Lines count from zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old: Range<usize>,
    pub new: Range<usize>,
    /// The last changed line and whether it is on the new side.
    pub last_change: (usize, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Contents {
    /// A unified patch.
    Text(String),
    Binary,
    TooBig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    pub added: usize,
    pub removed: usize,
    pub hunks: Vec<Hunk>,
    pub contents: Contents,
}

impl Diff {
    pub(crate) fn without_lines(contents: Contents) -> Self {
        Self {
            added: 0,
            removed: 0,
            hunks: Vec::new(),
            contents,
        }
    }

    /// Compares two texts line by line. `path` only names them in the patch.
    pub fn new(path: &str, old: &[u8], new: &[u8]) -> Self {
        if old.contains(&0) || new.contains(&0) {
            return Self::without_lines(Contents::Binary);
        }
        let (Ok(old), Ok(new)) = (std::str::from_utf8(old), std::str::from_utf8(new)) else {
            return Self::without_lines(Contents::Binary);
        };
        let old: Vec<&str> = old.split_inclusive('\n').collect();
        let new: Vec<&str> = new.split_inclusive('\n').collect();
        let ops = similar::capture_diff_slices_deadline(
            Algorithm::Myers,
            &old,
            &new,
            Some(Instant::now() + TIME_LIMIT),
        );

        // A line break in a file name would end the header early.
        let path = path.replace(['\n', '\r'], " ");
        let mut diff = Self::without_lines(Contents::Binary);
        let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
        for group in similar::group_diff_ops(ops, CONTEXT) {
            diff.push(&mut patch, &group, &old, &new);
        }
        diff.contents = Contents::Text(patch);
        diff
    }

    fn push(&mut self, patch: &mut String, group: &[DiffOp], old: &[&str], new: &[&str]) {
        let (Some(first), Some(last)) = (group.first(), group.last()) else {
            return;
        };
        let mut hunk = Hunk {
            old: first.old_range().start..last.old_range().end,
            new: first.new_range().start..last.new_range().end,
            last_change: (0, true),
        };
        let _ = writeln!(patch, "@@ -{} +{} @@", span(&hunk.old), span(&hunk.new));
        for op in group {
            if op.tag() == DiffTag::Equal {
                op.old_range().for_each(|ix| line(patch, ' ', old[ix]));
                continue;
            }
            for ix in op.old_range() {
                line(patch, '-', old[ix]);
                hunk.last_change = (ix, false);
            }
            for ix in op.new_range() {
                line(patch, '+', new[ix]);
                hunk.last_change = (ix, true);
            }
            self.removed += op.old_range().len();
            self.added += op.new_range().len();
        }
        self.hunks.push(hunk);
    }
}

fn span(lines: &Range<usize>) -> String {
    // An empty range names the line before it.
    let start = if lines.is_empty() {
        lines.start
    } else {
        lines.start + 1
    };
    format!("{start},{}", lines.len())
}

fn line(patch: &mut String, sign: char, text: &str) {
    patch.push(sign);
    match text.strip_suffix('\n') {
        Some(text) => patch.push_str(text.strip_suffix('\r').unwrap_or(text)),
        None => {
            patch.push_str(text);
            patch.push_str("\n\\ No newline at end of file");
        }
    }
    patch.push('\n');
}

/// `into` with its lines `at` replaced by the lines `taken` of `from`.
pub(crate) fn splice(into: &[u8], at: &Range<usize>, from: &[u8], taken: &Range<usize>) -> Vec<u8> {
    let into: Vec<&[u8]> = into.split_inclusive(|byte| *byte == b'\n').collect();
    let from: Vec<&[u8]> = from.split_inclusive(|byte| *byte == b'\n').collect();
    [&into[..at.start], &from[taken.clone()], &into[at.end..]]
        .concat()
        .concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_has_numbered_hunks_and_marks_a_missing_line_break() {
        let diff = Diff::new("a", b"1\r\n2\r\n", b"1\r\n3");
        let Contents::Text(patch) = &diff.contents else {
            panic!()
        };
        assert!(
            patch.ends_with("@@ -1,2 +1,2 @@\n 1\n-2\n+3\n\\ No newline at end of file\n"),
            "{patch}"
        );
        assert_eq!((diff.added, diff.removed), (1, 1));
        assert_eq!(diff.hunks[0].last_change, (1, true));

        let created = Diff::new("a", b"", b"x\n");
        assert!(
            matches!(created.contents, Contents::Text(patch) if patch.contains("@@ -0,0 +1,1 @@"))
        );
    }

    #[test]
    fn splicing_every_hunk_gives_the_other_side() {
        let old: Vec<u8> = (0..60)
            .flat_map(|n| format!("{n}\r\n").into_bytes())
            .collect();
        let text = String::from_utf8(old.clone()).unwrap();
        let new = text
            .replace("5\r\n6\r\n", "")
            .replace("30\r\n", "30\r\nnova\n")
            .replace("59\r\n", "fim");
        let diff = Diff::new("a", &old, new.as_bytes());
        assert_eq!(diff.hunks.len(), 3);
        let mut result = old;
        for hunk in diff.hunks.iter().rev() {
            result = splice(&result, &hunk.old, new.as_bytes(), &hunk.new);
        }
        assert_eq!(result, new.as_bytes());
    }

    #[test]
    fn refuses_what_is_not_text() {
        assert_eq!(Diff::new("a", b"a\0", b"b").contents, Contents::Binary);
        assert_eq!(Diff::new("a", b"a", b"\xff").contents, Contents::Binary);
    }
}
