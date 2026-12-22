//! Handing what is on screen to an agent: a failed command, conflicts, failed
//! checks, comments, an issue. Each opens a brief to read and change first.
//! Short texts for a field are drafted in the background.
use super::*;

use crate::{
    agents::{
        catalog::{Agent, Prompt},
        handoff::{Handoff, Order},
    },
    forge::start,
    instructions::{
        Work,
        comments::Pick,
        draft::{self, Drafting, Run, What},
        facts::{self, Failed},
        page,
    },
};
use subline_forge::{Reference, change::Outcome, pull::Job};

/// The first value names the tab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandAction {
    /// The agents and texts of all of these.
    Settings,
    DraftMessage(usize),
    /// Open the dialog for a new pull request and draft its text.
    DraftPull,
    Commit(usize),
    Git(usize),
    Conflicts(usize),
    Checks(usize),
    /// The job of an open log.
    Log(usize),
    Comments(usize),
    Issue(u64),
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

    pub fn takes_work(&self) -> bool {
        self.agents.iter().any(|a| a.prompt != Prompt::None)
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
pub const COMMIT: Command = offered!(
    "commit.hand",
    "Hand the failed commit to an agent…",
    |app: &App| match front(app)? {
        (i, Page::Commit(dir)) => {
            let desk = app.commits.desk(&commit::root(app.current(), dir))?;
            desk.refused()
                .filter(|_| app.hands.takes_work())
                .map(|_| HandAction::Commit(i))
        }
        _ => None,
    }
);
pub const GIT: Command = offered!(
    "branch.hand",
    "Hand the failed Git command to an agent…",
    |app: &App| match front(app)? {
        (i, Page::Branch(_)) => {
            let refused = branch::desk_at(app, i)?.refused();
            refused
                .filter(|_| app.hands.takes_work())
                .map(|_| HandAction::Git(i))
        }
        _ => None,
    }
);
pub const CONFLICTS: Command = offered!(
    "branch.hand-conflicts",
    "Hand the conflicts to an agent…",
    |app: &App| match front(app)? {
        (i, Page::Branch(_)) => {
            let desk = branch::desk_at(app, i)?;
            let some = desk.run.is_none() && !desk.snapshot()?.conflicts.is_empty();
            (some && app.hands.takes_work()).then_some(HandAction::Conflicts(i))
        }
        _ => None,
    }
);
pub const CHECKS: Command = offered!(
    "requests.hand-checks",
    "Hand the failed checks to an agent…",
    |app: &App| match front(app)? {
        (i, Page::Pull | Page::Request(_)) => {
            app.can_hand_checks(i).then_some(HandAction::Checks(i))
        }
        (i, Page::Log(..)) => app.can_hand_log(i).then_some(HandAction::Log(i)),
        _ => None,
    }
);
pub const COMMENTS: Command = offered!(
    "requests.hand-comments",
    "Hand review comments to an agent…",
    |app: &App| match front(app)? {
        (i, Page::Pull | Page::Request(_)) => {
            app.can_hand_comments(i).then_some(HandAction::Comments(i))
        }
        _ => None,
    }
);
pub const ISSUE: Command = offered!(
    "forge.hand-issue",
    "Hand the issue to an agent…",
    |app: &App| match front(app)? {
        (_, Page::Issue(number)) => app
            .can_hand_issue(*number)
            .then_some(HandAction::Issue(*number)),
        _ => None,
    }
);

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
            Self::Commit(tab) => {
                let root = app.tab_root(tab)?;
                let desk = app.commits.desk(&root).ok_or("Nothing failed here")?;
                let reason = desk.refused().ok_or("Nothing failed here")?;
                let text = facts::failed("`git commit`", reason, &desk.output);
                app.hand(Work::Commit, app.selected, root, move || Ok(text));
            }
            Self::Git(tab) => {
                let root = app.tab_root(tab)?;
                let desk = branch::desk_at(app, tab).ok_or("Nothing failed here")?;
                let (what, reason) = desk.refused().ok_or("Nothing failed here")?;
                let text = facts::failed(what, reason, &desk.output);
                app.hand(Work::Git, app.selected, root, move || Ok(text));
            }
            Self::Conflicts(tab) => {
                let root = app.tab_root(tab)?;
                let desk = branch::desk_at(app, tab);
                let shown = desk.and_then(|d| d.snapshot());
                let shown = shown.filter(|s| !s.conflicts.is_empty());
                let shown = shown.ok_or("No file is in conflict")?;
                let operation = shown.operation.as_ref();
                let text = facts::conflicts(operation, &shown.conflicts, &shown.sides);
                app.hand(Work::Conflicts, app.selected, root, move || Ok(text));
            }
            Self::Checks(tab) => {
                let (_, pull) = app.known(tab)?;
                let jobs = pull.jobs.into_iter();
                let failed = jobs.filter(|j| j.outcome == Outcome::Failed);
                app.hand_jobs(tab, failed.collect())?;
            }
            Self::Log(tab) => {
                let (_, pull) = app.known(tab)?;
                let id = match &app.current().tabs[tab].page {
                    Page::Log(_, id) => id,
                    _ => return Ok(()),
                };
                let job = pull.jobs.into_iter().find(|j| j.id == *id);
                let job = job.ok_or("This check was replaced by a newer one")?;
                app.hand_jobs(tab, vec![job])?;
            }
            Self::Comments(tab) => {
                let (address, pull) = app.known(tab)?;
                let tree = app.holder_of(&address).ok_or(NO_CHECKOUT)?;
                let open = pull.threads.into_iter().filter(|t| !t.resolved);
                let open: Vec<_> = open.collect();
                if open.is_empty() {
                    return Err("No thread is unresolved".into());
                }
                let root = app.trees[tree].tree.root.clone();
                app.overlay.open(Pick::new(root, pull.change.url, open));
            }
            Self::Issue(number) => {
                let tree = app.current().tree.clone();
                let details = &app.forge.issues.details;
                let known = details.get(&(tree.project.clone(), number));
                let issue = known.and_then(|d| d.issue.as_ref());
                let issue = issue.ok_or("Still asking the service. Try again in a moment")?;
                let text = facts::issue(number, &issue.url);
                let mut order = app.order(Work::Issue, app.selected, tree.root, || Ok(text));
                order.issue = Some(number);
                order.sessions.clear();
                app.overlay.open(Handoff::about(order));
            }
        }
        Ok(())
    }
}

const NO_CHECKOUT: &str = "No worktree has this pull request. Create one first";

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

    /// The root of the repository that a commit or branch tab is about.
    fn tab_root(&self, tab: usize) -> Result<PathBuf, String> {
        let w = self.current();
        match w.tabs.get(tab).map(|t| &t.page) {
            Some(Page::Commit(dir) | Page::Branch(dir)) => Ok(commit::root(w, dir)),
            _ => Err("The tab is not there any more".into()),
        }
    }

    fn order(
        &self,
        work: Work,
        tree: usize,
        root: PathBuf,
        facts: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) -> Order {
        let w = &self.trees[tree];
        let sessions = w.sessions.iter().filter(|_| !self.offline);
        Order {
            work,
            root,
            project: w.tree.project.clone(),
            stores: self.stores.clone(),
            agents: self.hands.agents.clone(),
            sessions: sessions
                .filter(|s| s.agent_program.is_some())
                .cloned()
                .collect(),
            facts: Box::new(facts),
            issue: None,
        }
    }

    fn hand(
        &mut self,
        work: Work,
        tree: usize,
        root: PathBuf,
        facts: impl FnOnce() -> Result<String, String> + Send + 'static,
    ) {
        let order = self.order(work, tree, root, facts);
        self.overlay.open(Handoff::about(order));
    }

    /// The comments that the user chose.
    pub fn hand_comments(
        &mut self,
        root: PathBuf,
        url: &str,
        threads: &[subline_forge::pull::Thread],
    ) {
        let Some(tree) = self.trees.iter().position(|w| w.tree.root == root) else {
            self.error = Some(NO_CHECKOUT.into());
            return;
        };
        let text = facts::comments(url, threads);
        self.hand(Work::Comments, tree, root, move || Ok(text));
    }

    /// Logs that are not on screen yet are read before the brief shows.
    fn hand_jobs(&mut self, tab: usize, jobs: Vec<Job>) -> Result<(), String> {
        let (address, pull) = self.known(tab)?;
        let tree = self.holder_of(&address).ok_or(NO_CHECKOUT)?;
        if jobs.is_empty() {
            return Err("No check has failed".into());
        }
        let logs = &self.forge.requests.logs;
        let known = |job: &Job| {
            let view = logs.get(&(address.clone(), job.id.clone()))?;
            view.log.as_ref().map(excerpt)
        };
        let jobs: Vec<_> = jobs.into_iter().map(|j| (known(&j), j)).collect();
        let client = address.client(&self.forge.requests.programs);
        let root = self.trees[tree].tree.root.clone();
        self.hand(Work::Checks, tree, root, move || {
            let failed = jobs.into_iter().enumerate().map(|(i, (known, job))| {
                let handle = job.handle.as_ref();
                let handle = handle.filter(|_| i < facts::LOGS && job.has_log());
                let read = || {
                    Some(
                        client
                            .log(handle?)
                            .map(|l| excerpt(&l))
                            .map_err(|p| p.message()),
                    )
                };
                Failed {
                    log: known.map(Ok).or_else(read),
                    job,
                }
            });
            Ok(facts::checks(&pull.change.url, &failed.collect::<Vec<_>>()))
        });
        Ok(())
    }

    /// Whether the pull request of a tab has a checkout to work in.
    fn at_home(&self, tab: usize) -> bool {
        let address = self.request_at(tab).filter(|_| self.hands.takes_work());
        address.is_some_and(|a| self.holder_of(&a).is_some())
    }

    pub fn can_hand_checks(&self, tab: usize) -> bool {
        let address = self.request_at(tab);
        let pull = address.and_then(|a| self.forge.requests.pull(&a));
        let failed = |j: &Job| j.outcome == Outcome::Failed;
        pull.is_some_and(|p| p.jobs.iter().any(failed)) && self.at_home(tab)
    }

    pub fn can_hand_log(&self, tab: usize) -> bool {
        let page = self.trees.get(self.selected).and_then(|w| w.tabs.get(tab));
        let Some(Page::Log(address, id)) = page.map(|t| &t.page) else {
            return false;
        };
        let pull = self.forge.requests.pull(address);
        let failed = |j: &Job| j.id == *id && j.outcome == Outcome::Failed;
        pull.is_some_and(|p| p.jobs.iter().any(failed)) && self.at_home(tab)
    }

    pub fn can_hand_comments(&self, tab: usize) -> bool {
        let address = self.request_at(tab);
        let pull = address.and_then(|a| self.forge.requests.pull(&a));
        pull.is_some_and(|p| p.threads.iter().any(|t| !t.resolved)) && self.at_home(tab)
    }

    pub fn can_hand_issue(&self, number: u64) -> bool {
        let key = (self.current().tree.project.clone(), number);
        let known = self.forge.issues.details.get(&key);
        self.hands.takes_work() && known.is_some_and(|d| d.issue.is_some())
    }

    /// The brief is written. The form for the worktree starts the agent.
    pub fn start_on_issue(&mut self, number: u64, agent: Agent, brief: String) {
        let tree = self.current().tree.clone();
        let mut form = add::Form::new(tree, self.stores.clone());
        form.hand(agent, brief);
        let reference = Reference::Number(number);
        // Backing out leads to the form, which still has the brief.
        self.overlay
            .open(start::Prepare::new(form, true, reference));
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

fn excerpt(log: &subline_forge::Log) -> Vec<String> {
    let range = log.excerpt();
    let end = match log.failure {
        // A little below the failure is enough, and the lines before it count.
        Some(at) => range.end.min(at + 6),
        None => range.end,
    };
    let start = range.start.max(end.saturating_sub(facts::LOG));
    log.lines[start..end].to_vec()
}
