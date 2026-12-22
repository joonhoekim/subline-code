//! A branch and its remotes: where it stands, what a push or a pull would
//! move, the merge or rebase that waits, and the Git commands that change
//! this. Nothing here runs on the input thread, and only `task` and the timed
//! fetch reach a remote.
pub mod command;
pub mod config;
pub mod conflict;
pub mod explain;
pub mod fetch;
pub mod inspect;
pub mod list;
pub mod operation;
pub mod status;
pub mod task;

pub use crate::changes::base::short;
pub use inspect::{Snapshot, inspect};

/// A branch on a remote.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub remote: String,
    pub name: String,
    /// The local copy of it, such as refs/remotes/origin/topic, if the remote
    /// has one configured.
    pub tracking: Option<String>,
    /// Its commit as of the last fetch. None when it is new or unknown.
    pub tip: Option<String>,
}

impl Target {
    pub fn label(&self) -> String {
        format!("{}/{}", self.remote, self.name)
    }
}

/// Where a push goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
    /// Why there is none.
    None(&'static str),
    /// The configuration does not say, so the user does.
    Choose(Vec<Target>),
    To(Target),
}

/// How a commit that only the remote branch has relates to this branch.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fate {
    #[default]
    Unknown,
    /// This branch has the same change in another commit.
    Same,
    /// It was part of this branch here before.
    Earlier,
    /// It never was. Somebody else made it.
    Foreign,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub id: String,
    pub short: String,
    pub author: String,
    pub subject: String,
    pub merge: bool,
    pub fate: Fate,
}

/// The commits one side has and the other does not, the latest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Range {
    pub count: usize,
    /// Up to `inspect::LISTED` of them.
    pub commits: Vec<Commit>,
    from: String,
    to: String,
}

impl Range {
    /// A number of commits that nobody listed.
    pub fn counted(count: usize) -> Self {
        Self {
            count,
            ..Self::default()
        }
    }
}

pub fn commits(count: usize) -> String {
    if count == 1 {
        "1 commit".into()
    } else {
        format!("{count} commits")
    }
}

#[cfg(test)]
pub mod tests;
