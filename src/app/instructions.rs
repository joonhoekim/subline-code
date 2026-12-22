//! Short texts for a field, drafted by an agent in the background.
use super::*;

use crate::{
    agents::catalog::Agent,
    instructions::{
        draft::{self, Drafting, Run, What},
        page,
    },
};

/// The first value names the tab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandAction {
    /// The agents and texts of all of these.
    Settings,
    DraftMessage(usize),
    /// Open the dialog for a new pull request and draft its text.
    DraftPull,
}

/// The agents of this machine, for the question whether to show a button.
#[derive(Default)]
pub struct Hands {
    pub agents: Vec<Agent>,
    looked: bool,
    look: Option<Receiver<Vec<Agent>>>,
}

impl Hands {
    /// Look again, away from the input thread.
    pub fn look(&mut self) {
        self.looked = true;
        // A test says itself which agents there are.
        if self.look.is_some() || cfg!(test) {
            return;
        }
        let (send, look) = mpsc::channel();
        std::thread::spawn(move || send.send(draft::installed()));
        self.look = Some(look);
    }

    pub fn drafts(&self) -> bool {
        self.agents.iter().any(draft::able)
    }
}

/// The page in front, when it has the focus.
fn front(app: &App) -> Option<(usize, &Page)> {
    let w = app.trees.get(app.selected).filter(|_| !app.focus_right)?;
    let index = w.active?;
    Some((index, &w.tabs.get(index)?.page))
}

const fn hand(
    id: &'static str,
    name: &'static str,
    action: fn(&App) -> Option<Action>,
    available: fn(&App) -> bool,
) -> Command {
    Command {
        id,
        name,
        place: Place::Window,
        bindings: &[],
        help: HelpRow::Shared,
        action,
        available,
    }
}

/// A command that is there exactly while its situation is.
macro_rules! offered {
    ($id:literal, $name:literal, $find:expr) => {
        hand(
            $id,
            $name,
            |app| $find(app).map(Action::Hand),
            |app| $find(app).is_some(),
        )
    };
}

pub const SETTINGS: Command = offered!(
    "instructions.open",
    "Instructions for agents…",
    |app: &App| (!app.trees.is_empty()).then_some(HandAction::Settings)
);
pub const DRAFT_MESSAGE: Command = offered!(
    "commit.draft",
    "Draft the commit message",
    |app: &App| match front(app)? {
        (i, Page::Commit(dir)) => {
            let desk = app.commits.desk(&commit::root(app.current(), dir))?;
            (app.hands.drafts() && desk.drafts()).then_some(HandAction::DraftMessage(i))
        }
        _ => None,
    }
);
pub const DRAFT_PULL: Command =
    offered!("requests.draft", "Draft a pull request…", |app: &App| {
        let tree = &app.trees.get(app.selected)?.tree;
        let known = app.forge.pulls.projects.get(&tree.project);
        let hosted = known.is_some_and(|p| p.repo.is_some() && p.checked.is_some());
        let none = app.forge.pulls.change(&tree.project, &tree.root).is_none();
        (tree.git && hosted && none && app.hands.drafts()).then_some(HandAction::DraftPull)
    });
impl HandAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Settings => {
                let project = app.current().tree.project.clone();
                let known = cfg!(test).then(|| app.hands.agents.clone());
                let page = page::Page::open(&project, app.stores.clone(), known);
                app.overlay.open(page);
            }
            Self::DraftMessage(tab) => app.draft_message(tab)?,
            Self::DraftPull => app.create_request(true)?,
        }
        Ok(())
    }
}

impl App {
    pub fn poll_hands(&mut self) -> bool {
        if !self.hands.looked {
            self.hands.look();
        }
        let Some(Ok(agents)) = self.hands.look.as_ref().map(Receiver::try_recv) else {
            return false;
        };
        self.hands.look = None;
        let new = self.hands.agents != agents;
        self.hands.agents = agents;
        new
    }

    /// The root of the repository that a commit tab is about.
    fn tab_root(&self, tab: usize) -> Result<PathBuf, String> {
        let w = self.current();
        match w.tabs.get(tab).map(|t| &t.page) {
            Some(Page::Commit(dir)) => Ok(commit::root(w, dir)),
            _ => Err("The tab is not there any more".into()),
        }
    }

    fn draft_message(&mut self, tab: usize) -> Result<(), String> {
        let root = self.tab_root(tab)?;
        let project = self.current().tree.project.clone();
        let (stores, agents) = (self.stores.clone(), self.hands.agents.clone());
        let desk = self
            .commits
            .desk_mut(&root)
            .ok_or("Reading the repository…")?;
        if desk.drafting.runs() {
            desk.drafting = Drafting::Off;
            return Ok(());
        }
        if desk.placed() {
            desk.take_back();
            return Ok(());
        }
        if let Some(text) = desk.drafting.take() {
            desk.place(&text);
            return Ok(());
        }
        let written = desk.message();
        let run = Run::start(draft::Order {
            root,
            project,
            stores,
            agents,
            agreed: desk.drafting.agreed(),
            what: What::Commit {
                amend: desk.amend.is_some(),
                written: written.clone(),
            },
        });
        desk.drafting = Drafting::Runs(run, written);
        Ok(())
    }
}
