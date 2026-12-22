//! Issues and pull requests of the service that hosts a project. The crate
//! `subline_forge` reads them with the user's `gh` and `glab`. Here is what
//! the window and the commands keep about them.
pub mod compose;
pub mod drafts;
pub mod issues;
pub mod links;
pub mod propose;
pub mod pulls;
pub mod requests;
pub mod start;

use crate::{add, overlay::Flow, settings, tasks};
use std::{
    io,
    path::{Path, PathBuf},
};
use subline_forge::{Client, Problem, Programs, Reference};

pub const PULLS: settings::Setting = settings::Setting {
    key: "pull_requests",
    name: "Pull request marks",
    description: "Checks and reviews beside worktrees, read with gh or glab",
    kind: settings::Kind::Switch,
    default: 1,
};

/// What the window knows, by project.
#[derive(Default)]
pub struct Forge {
    pub pulls: pulls::Pulls,
    pub issues: issues::Issues,
    pub requests: requests::Requests,
}

impl Forge {
    /// Ask again for everything on screen.
    pub fn refresh(&mut self) {
        self.pulls.refresh();
        self.issues.refresh();
        self.requests.refresh();
    }
}

pub fn client(root: &Path) -> Result<Client, Problem> {
    Client::open(root, &Programs::default())
}

/// Where the last known states are kept for other windows and the next start.
pub fn state() -> io::Result<PathBuf> {
    let dir = tasks::state_dir().map_err(io::Error::other)?;
    Ok(dir.join("forge"))
}

/// From the form for a new worktree: find out what a reference stands for,
/// then return to the form with everything filled in.
pub fn prepare(form: add::Form, reference: Reference) -> Flow {
    Flow::then(move |app| {
        app.overlay.open(start::Prepare::new(form, true, reference));
        Ok(true)
    })
}
