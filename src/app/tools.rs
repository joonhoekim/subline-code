//! Executables from the user's configuration, started in the worktree.
use super::*;

use crate::{
    config_dir,
    tools::{OPENER, Running, Tool, discover},
};

pub struct Tools {
    pub list: Vec<Tool>,
    running: Running,
    /// The program that shows web pages.
    pub opener: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToolAction {
    Launch(usize),
}

pub const FIRST: Command = Command {
    id: "tools.first",
    name: "Start first tool",
    place: Place::Window,
    bindings: &[char('b').once()],
    help: HelpRow::Offered,
    action: |app| available(app).then_some(Action::Tools(ToolAction::Launch(0))),
    available,
};

fn available(app: &App) -> bool {
    !app.tools.list.is_empty()
}

impl Tools {
    pub fn load() -> Self {
        Self {
            list: config_dir()
                .map(|dir| discover(&dir.join("tools")))
                .unwrap_or_default(),
            running: Running::default(),
            opener: OPENER.into(),
        }
    }
}

impl ToolAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        let Self::Launch(index) = self;
        app.error = None;
        let root = &app.trees[app.selected].tree.root;
        app.tools.running.launch(&app.tools.list[index], root)
    }
}

impl App {
    /// Show a web page in the default browser, because the user chose its link.
    pub fn browse(&mut self, url: &str) -> Result<(), String> {
        if crate::launch::local_only() {
            subline_core::browser_origin(url, true).map_err(|e| e.to_string())?;
        }
        let Tools {
            running, opener, ..
        } = &mut self.tools;
        running.browse(opener, url)
    }

    pub fn poll_tools(&mut self) -> bool {
        let Some(error) = self.tools.running.poll() else {
            return false;
        };
        self.error = Some(error);
        true
    }
}
