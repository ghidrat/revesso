//! What changed in a folder: by the agent since the user last agreed, and since the last commit.

mod baseline;
mod diff;
pub mod duel;
mod folder;
pub mod git;
pub mod proof;

pub use baseline::{Baseline, Change, Error, Part};
pub use diff::{Contents, Diff, Hunk};
pub use folder::Stamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Created,
    Modified,
    Deleted,
}
