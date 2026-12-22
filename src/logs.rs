//! The log of the workbench. A full-screen program has nowhere to print an
//! error, and a message in the status bar is gone with the next one.
use crate::{App, sessions::clean, tasks};
use std::path::{Path, PathBuf};
use subline_terminal_proto::log;

const NAME: &str = "slc.log";

fn path() -> anyhow::Result<PathBuf> {
    Ok(tasks::state_dir()?.join(NAME))
}

/// Write panics and what `note` is given to the state directory from here on.
pub fn start() {
    // The owner of a browser tab gets its directory from the worker.
    let owner = std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "__tab_owner");
    if !owner && let Ok(path) = path() {
        log::start(path);
    }
}

/// The same with a state directory that is known.
pub fn start_in(dir: &Path) {
    log::start(dir.join(NAME));
}

/// Only for failures of the program itself. What the user is told about their
/// own input can quote it and stays on the screen.
pub fn note(what: &str, error: &str) {
    log::note(&format!("{what}: {error}"));
}

impl App {
    /// Tell the user what failed and keep it in the log.
    pub fn failed(&mut self, what: &str, error: &str) {
        note(what, error);
        self.error = Some(format!("{what} · {}", clean(error)));
    }
}

/// Print where the log is and its last lines.
pub fn show(count: usize) -> anyhow::Result<()> {
    let path = path()?;
    println!("{}", path.display());
    match log::tail(&path, count)? {
        None => println!("  no errors written"),
        Some(lines) => lines.iter().for_each(|line| println!("  {line}")),
    }
    Ok(())
}
