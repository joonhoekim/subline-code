//! Parts that dialogs share. Each keeps its own state and is drawn by the
//! dialog that owns it.
mod confirm;
mod finder;
mod list;
mod text;

pub use confirm::Confirm;
pub use finder::{Finder, Reply};
pub use list::List;
pub use text::{Edit, Refused, TextField};
