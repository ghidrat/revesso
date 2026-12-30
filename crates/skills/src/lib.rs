//! Agent skills: folders with a `SKILL.md` that agents read by themselves. This finds the ones
//! installed, checks those from strangers and installs them where the agents look.
//!
//! The same checks guard the public shelf, so what the shelf takes is what the IDE installs.

mod check;
mod person;
mod shelf;
mod skill;

pub use check::{Problem, check};
pub use person::Profile;
pub use shelf::{Entry, Person, Shelf, collect, foreign_changes};
pub use skill::{Author, Place, Skill, Text, author, create, find, install, read, remove, sign};
