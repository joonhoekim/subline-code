//! Issues and pull requests of the service that hosts a project. The crate
//! `subline_forge` reads them with the user's `gh` and `glab`. Here is what
//! the window and the commands keep about them.
pub mod issues;
pub mod links;
pub mod pulls;
pub mod start;

use crate::{overlay::Flow, projects::Tree, settings, tasks};
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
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
}

impl Forge {
    /// Ask again for everything on screen.
    pub fn refresh(&mut self) {
        self.pulls.refresh();
        self.issues.refresh();
    }
}

pub fn client(root: &Path) -> Result<Client, Problem> {
    Client::open(root, &Programs::default())
}

/// Where the last known states are kept for other windows and the next start.
fn state() -> io::Result<PathBuf> {
    let dir = tasks::state_dir().map_err(io::Error::other)?;
    Ok(dir.join("forge"))
}

/// Open a page in the user's browser. The address comes from the service, so
/// only a web address gets this far.
pub fn browse(address: &str) -> Result<(), String> {
    if subline_forge::text::address(address).is_empty() {
        return Err("No web address to open".into());
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener)
        .arg(address)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot start {opener} · {e}"))?;
    // Some openers stay until the browser closes. The window does not wait.
    thread::spawn(move || child.wait());
    Ok(())
}

/// From the form for a new worktree: find out what a reference stands for,
/// then return to the form with everything filled in.
pub fn prepare(source: Tree, reference: Reference) -> Flow {
    Flow::then(move |app| {
        app.prepare_worktree(source, reference);
        Ok(true)
    })
}
