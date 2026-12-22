//! All conversations of the agents on this machine: which one has some words,
//! and what tokens they took. The records stay with the agents. An index in a
//! private folder answers, and it grows only while someone asks.
pub mod files;
pub mod price;
pub mod query;
pub mod scan;
pub mod state;
pub mod store;
pub mod update;

use crate::settings::{Kind, Setting};
use anyhow::Result;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};

pub const WORDS: Setting = Setting {
    key: "search_conversations",
    name: "Search conversations",
    description: "Index the words of past conversations on this computer once you search them. Turning it off deletes the index.",
    kind: Kind::Switch,
    default: 1,
};

/// The folder of the index.
pub fn dir() -> Result<PathBuf> {
    Ok(crate::tasks::state_dir()?.join("conversations"))
}

/// Not for secrets: equal things have equal numbers from run to run.
fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests;
