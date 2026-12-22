//! Quick commands: where they go and what they are filled in with.
use super::*;

use crate::quick::{
    self, Quick, Run, Values,
    dialog::{Dialog, Place},
};
use crate::typing::{self, To};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QuickAction {
    Open,
    // The dialogs that offer these handle them.
    New,
    Edit,
    Delete,
    Up,
    Down,
    /// Focus the text, or else the name.
    Field(bool),
    Runs(Run),
    /// For this project only.
    Here(bool),
}

pub const QUICK: Command = Command {
    id: "quick.quick",
    name: "Quick commands",
    place: crate::keys::Place::Window,
    bindings: &[char('E')],
    help: HelpRow::Own,
    action: |_| Some(Action::Quick(QuickAction::Open)),
    available: |_| true,
};

impl QuickAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        if self == Self::Open {
            let dialog = Dialog::open(app.quick_place(), None);
            app.overlay.open(dialog);
        }
        Ok(())
    }
}

impl App {
    fn quick_place(&self) -> Place {
        let w = self.current();
        let file = |i: usize| match &w.tabs.get(i)?.page {
            Page::File(path) => Some(path.clone()),
            _ => None,
        };
        // With a terminal in front, the file shown beside it is meant.
        let panes = self.layout.geometry.panes.iter().map(|pane| pane.tab);
        let session = self.terminal().and_then(|id| w.session(id));
        Place {
            root: w.tree.root.clone(),
            project: w.tree.project.clone(),
            values: Values {
                worktree: w.tree.root.clone(),
                branch: w.tree.git.then(|| w.tree.branch.clone()),
                file: w.active.into_iter().chain(panes).find_map(file),
            },
            session: session.map(To::from),
        }
    }

    pub fn run_quick(&mut self, place: &Place, quick: &Quick, text: String) {
        if quick.run == Run::Tab {
            let (place, name) = (place.clone(), quick.name.clone());
            self.start_session(String::new(), move || {
                quick::start(&place.project, &place.root, &name, text)
            });
            return;
        }
        let Some(to) = place.session.clone() else {
            return;
        };
        // The text was filled in for an agent or for a shell. A shell would run
        // what is in a branch name that an agent only reads.
        let id = to.id();
        let now = self.reports.iter().find(|s| s.id == id);
        if now.is_none_or(|s| s.agent_program.is_some() != to.agent()) {
            self.error = Some("The session's program changed. Choose the command again".into());
            return;
        }
        let enter = quick.run == Run::Send;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(typing::command(&to, &text, enter).map(drop));
        });
        self.sending = Some(rx);
        if self.terminal() == Some(id) {
            self.request_focus();
        }
    }

    pub fn poll_sending(&mut self) -> bool {
        let Some(result) = self.sending.as_ref().map(Receiver::try_recv) else {
            return false;
        };
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return false;
        }
        self.sending = None;
        if let Ok(Err(e)) = result {
            self.error = Some(clean(&e));
        }
        true
    }
}
