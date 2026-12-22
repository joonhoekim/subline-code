//! The way to the page of automations, and from there to a run's session.
use super::*;

use crate::automation::{Store, page};

pub const OPEN: Command = Command {
    id: "automations.open",
    name: "Automations…",
    place: Place::Window,
    bindings: &[char('J')],
    help: HelpRow::Row(&["automations.open"], "Agents and programs at set times"),
    action: |_| Some(Action::Automations),
    available: |_| true,
};

impl App {
    pub fn open_automations(&mut self) -> Result<(), String> {
        let store = Store::beside(&self.stores)?;
        let page = page::Page::new(store, self.stores.clone());
        self.overlay.open(page);
        Ok(())
    }

    /// Show the session of a run in the worktree that has its folder.
    pub fn open_run(&mut self, folder: &std::path::Path, session: u64) -> Result<(), String> {
        self.rediscover()?;
        let holds = |root: &&PathBuf| folder.starts_with(root);
        let nearest = self
            .roots
            .iter()
            .filter(holds)
            .max_by_key(|r| r.as_os_str().len());
        let root = nearest.cloned().ok_or_else(|| {
            format!(
                "{} is not in the project list. Open it as a project first",
                folder.display()
            )
        })?;
        self.reveal(root)?;
        self.open_started(session, None);
        Ok(())
    }
}
