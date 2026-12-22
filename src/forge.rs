//! Issues and pull requests of the service that hosts a project. The crate
//! `subline_forge` reads them with the user's `gh` and `glab`. Here is what
//! the window and the commands keep about them.
pub mod issues;
pub mod links;

use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
};
use subline_forge::{Client, Problem, Programs};

/// What the window knows, by project.
#[derive(Default)]
pub struct Forge {
    pub issues: issues::Issues,
}

impl Forge {
    /// Ask again for everything on screen.
    pub fn refresh(&mut self) {
        self.issues.refresh();
    }
}

pub fn client(root: &Path) -> Result<Client, Problem> {
    Client::open(root, &Programs::default())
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
