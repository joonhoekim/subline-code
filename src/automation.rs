//! Work that starts at set times. A definition is a file of the user's. The
//! rest is kept in the private state directory, in a folder for each one.
mod definition;
pub mod page;
mod push;
pub mod runner;
pub mod runs;
pub mod schedule;
pub mod scheduler;
mod store;
pub mod supervise;

pub use definition::{Changes, Definition, Overlap, Program};
pub use store::Store;

pub const SERVICE: crate::service::Job = crate::service::Job {
    name: "auto",
    word: "tick",
    about: "Start the slc automations that are due",
    instead: "slc auto serve",
    timer: Some("Look for slc automations every minute"),
};
