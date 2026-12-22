//! Parts that dialogs share. Each keeps its own state and is drawn by the
//! dialog that owns it.
mod ask;
mod confirm;
mod finder;
mod list;
mod text;

pub use ask::Ask;
pub use confirm::Confirm;
#[allow(unused_imports)] // No dialog searches rows of its own yet.
pub use finder::{Finder, Reply};
pub use finder::{Query, highlight};
pub use list::List;
pub use text::{Edit, Refused, TextField};
