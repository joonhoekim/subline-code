//! Work that starts at set times. A definition is a file of the user's. The
//! rest is kept in the private state directory, in a folder for each one.
mod definition;
pub mod schedule;
mod store;

pub use definition::{Changes, Definition, Program};
pub use store::Store;
