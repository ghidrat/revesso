//! Speaks the Language Server Protocol with the official TypeScript and Python servers.
//! Nothing in here knows about windows.

mod completion;
mod kind;
mod place;
mod server;
mod session;
mod text;
mod watch;
mod wire;

pub use completion::{Typed, inserted, is_word, rank};
pub use kind::{Found, Language};
pub use place::{is_near, to_path};
pub use server::{Error, Event, Reply};
pub use session::{MAX_TEXT, Session, Starting};
pub use text::Encoding;
