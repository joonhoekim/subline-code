//! The branch tab: where a branch stands, and what the user asks Git to do
//! with it and its remotes. Only an action of the user starts a task.
use super::*;

pub mod chooser;
mod question;

use crate::{
    background::{Job, Pace},
    branch::{
        self, Destination, Snapshot,
        conflict::Side,
        inspect,
        operation::{Kind, Operation},
        task::{End, Order, Outcome, Run, Step, Task, With},
    },
    changes::{
        self,
        act::{Request, Verb},
        repo::Repo,
    },
};
use std::{cell::Cell, path::Path, sync::Arc};

/// Each names the tab it is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BranchAction {
    /// Open the tab for a repository of the panel, or for the selected one.
    Open(Option<usize>),
    Fetch(usize),
    Pull(usize),
    Push(usize),
    Force(usize),
    Sync(usize),
    Rebase(usize),
    Switch(usize),
    Compare(usize),
    Go(usize, Step),
    /// Select a file in conflict.
    Select(usize, usize),
    Move(usize, i32),
    Take(usize, Side),
    File(usize),
    Resolve(usize),
    /// Open the tab at a conflicted file of the panel.
    Conflict(usize),
    Commit(usize),
    Stop(usize),
    Copy(usize),
    Dismiss(usize),
    // The list of branches handles these itself.
    New,
}

/// A key that acts on the branch tab while it has the focus. It never falls
/// through to its meaning in the rest of the window, not even when there is
/// nothing to act on: a second press of the key that aborts a rebase would
/// close the tab.
const fn own(
    id: &'static str,
    name: &'static str,
    bindings: &'static [Binding],
    help: HelpRow,
    action: fn(&App) -> Option<Action>,
) -> Command {
    Command {
        id,
        name,
        place: Place::Branch,
        bindings,
        help,
        action,
        available: |app| on_tab(app).is_some(),
    }
}

macro_rules! on {
    ($action:expr) => {
        |app| on_tab(app).map(|i| Action::Branch($action(i)))
    };
}

pub const OPEN: Command = Command {
    id: "branch.open",
    name: "Branch and remotes",
    place: Place::Changes,
    bindings: &[char('b').once()],
    help: HelpRow::Row(&["branch.open"], "Branch and remotes, in Changes"),
    action: |app| staging::in_changes(app).then_some(Action::Branch(BranchAction::Open(None))),
    available: |app| app.trees.get(app.selected).is_some_and(has_branch),
};
pub const FETCH: Command = own(
    "branch.fetch",
    "Fetch",
    &[char('f').once()],
    HelpRow::Shared,
    on!(BranchAction::Fetch),
);
pub const SYNC: Command = own(
    "branch.sync",
    "Sync",
    &[char('y').once()],
    HelpRow::Row(
        &["branch.fetch", "branch.sync", "branch.pull", "branch.push"],
        "Fetch, sync, pull, push a branch",
    ),
    on!(BranchAction::Sync),
);
pub const PULL: Command = own(
    "branch.pull",
    "Pull",
    &[char('u').once()],
    HelpRow::Shared,
    on!(BranchAction::Pull),
);
pub const PUSH: Command = own(
    "branch.push",
    "Push",
    &[char('p').once()],
    HelpRow::Shared,
    on!(BranchAction::Push),
);
pub const FORCE: Command = own(
    "branch.force",
    "Force push…",
    &[char('!').once()],
    HelpRow::Row(
        &["branch.force", "branch.rebase"],
        "Force push / rebase, on the branch tab",
    ),
    on!(BranchAction::Force),
);
pub const REBASE: Command = own(
    "branch.rebase",
    "Rebase on the base branch…",
    &[char('o').once()],
    HelpRow::Shared,
    on!(BranchAction::Rebase),
);
pub const SWITCH: Command = own(
    "branch.switch",
    "Switch branch…",
    &[char('b').once()],
    HelpRow::Shared,
    on!(BranchAction::Switch),
);
pub const COMPARE: Command = own(
    "branch.compare",
    "Compare with…",
    &[char('=').once()],
    HelpRow::Row(
        &["branch.switch", "branch.compare"],
        "Switch / choose the base, on the branch tab",
    ),
    on!(BranchAction::Compare),
);
pub const CONTINUE: Command = Command {
    id: "branch.continue",
    name: "Continue the merge or rebase",
    place: Place::Branch,
    bindings: &[char('g').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Branch(BranchAction::Go(i, Step::Continue))),
    available: |app| waits(app, Step::Continue),
};
pub const SKIP: Command = Command {
    id: "branch.skip",
    name: "Skip this commit…",
    place: Place::Branch,
    bindings: &[char('s').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Branch(BranchAction::Go(i, Step::Skip))),
    available: |app| waits(app, Step::Skip),
};
pub const ABORT: Command = Command {
    id: "branch.abort",
    name: "Abort the merge or rebase…",
    place: Place::Branch,
    bindings: &[char('x').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Branch(BranchAction::Go(i, Step::Abort))),
    available: |app| waits(app, Step::Abort),
};
pub const FIRST: Command = Command {
    id: "branch.first",
    name: "Take the first side",
    place: Place::Branch,
    bindings: &[char('1').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Branch(BranchAction::Take(i, Side::First))),
    available: on_file,
};
pub const SECOND: Command = Command {
    id: "branch.second",
    name: "Take the second side",
    place: Place::Branch,
    bindings: &[char('2').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Branch(BranchAction::Take(i, Side::Second))),
    available: on_file,
};
pub const RESOLVE: Command = Command {
    id: "branch.resolve",
    name: "Mark as resolved",
    place: Place::Branch,
    bindings: &[char('v').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Branch(BranchAction::Resolve(i))),
    available: on_file,
};
pub const COPY: Command = Command {
    id: "branch.copy",
    name: "Copy the output of Git",
    place: Place::Branch,
    bindings: &[alt_key(Key::Char('o'), KeyModifiers::ALT).once()],
    help: HelpRow::Row(
        &["branch.continue", "branch.skip", "branch.abort"],
        "Continue / skip / abort a rebase or merge",
    ),
    action: |app| {
        let i = on_tab(app).filter(|_| shown(app).is_some_and(|d| !d.output.is_empty()))?;
        Some(Action::Branch(BranchAction::Copy(i)))
    },
    available: |app| shown(app).is_some_and(|d| !d.output.is_empty()),
};
/// Cancels what runs, or dismisses what the last task said.
pub const END: Command = Command {
    id: "branch.end",
    name: "Cancel Git or dismiss its result",
    place: Place::Branch,
    bindings: &[alt_key(Key::Char('x'), KeyModifiers::ALT).once()],
    help: HelpRow::Row(
        &["branch.first", "branch.second", "branch.resolve"],
        "Take a side / mark a conflict resolved",
    ),
    action: |app| {
        let i = on_tab(app)?;
        Some(Action::Branch(if shown(app)?.run.is_some() {
            BranchAction::Stop(i)
        } else {
            BranchAction::Dismiss(i)
        }))
    },
    available: |app| shown(app).is_some_and(|d| d.run.is_some() || d.report.is_some()),
};

pub fn has_branch(w: &Worktree) -> bool {
    w.tree.git || !w.changes.groups.is_empty()
}

/// The active tab, when it is a branch and has the focus.
fn on_tab(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    let shown = matches!(w.page(), Some(Page::Branch(_))) && !app.focus_right;
    w.active.filter(|_| shown)
}

fn shown(app: &App) -> Option<&Desk> {
    desk_at(app, on_tab(app)?)
}

pub fn desk_at(app: &App, tab: usize) -> Option<&Desk> {
    let w = app.trees.get(app.selected)?;
    match &w.tabs.get(tab)?.page {
        Page::Branch(dir) => app.branches.desk(&commit::root(w, dir)),
        _ => None,
    }
}

/// Whether something waits that this step applies to.
fn waits(app: &App, step: Step) -> bool {
    let operation = shown(app).and_then(|d| d.snapshot()?.operation.as_ref());
    operation.is_some_and(|o| step != Step::Skip || o.kind != Kind::Merge)
}

fn on_file(app: &App) -> bool {
    shown(app).is_some_and(|d| d.file().is_some())
}

/// A line that the server wrote for the user, not one about its progress.
fn said(line: &str) -> bool {
    const PROGRESS: [&str; 5] = [
        "Enumerating objects",
        "Counting objects",
        "Compressing objects",
        "Total ",
        "Resolving deltas",
    ];
    let text = line.strip_prefix("remote: ").map(str::trim);
    text.is_some_and(|t| !t.is_empty() && !PROGRESS.iter().any(|p| t.starts_with(p)))
}

pub enum Report {
    Done(String),
    /// Something to look at or to go on with.
    Wait(String),
    Failed(String),
}

pub struct Desk {
    repo: Repo,
    pub shown: Option<Result<Arc<Snapshot>, String>>,
    pub run: Option<Run>,
    pub output: Vec<String>,
    version: u64,
    pub report: Option<Report>,
    /// What the last task did, once it failed by itself.
    failed: Option<String>,
    /// Why the last fetch by itself failed.
    pub unfetched: Option<String>,
    /// The selected file in conflict.
    pub file: Option<PathBuf>,
    /// Bring the selected file into view with the next frame.
    pub follow: Cell<bool>,
    /// The first row, and how far it can go.
    pub top: Cell<usize>,
    pub last: Cell<usize>,
}

impl Desk {
    /// What failed and why, while that is on the page.
    pub fn refused(&self) -> Option<(&str, &str)> {
        match &self.report {
            Some(Report::Failed(text)) if self.run.is_none() => {
                Some((self.failed.as_deref()?, text))
            }
            _ => None,
        }
    }

    fn new(repo: Repo) -> Self {
        Self {
            repo,
            shown: None,
            run: None,
            output: vec![],
            version: 0,
            report: None,
            failed: None,
            unfetched: None,
            file: None,
            follow: Cell::new(false),
            top: Cell::new(0),
            last: Cell::new(0),
        }
    }

    pub fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        self.shown.as_ref()?.as_ref().ok()
    }

    /// The position of the selected file, or of the first one.
    pub fn file(&self) -> Option<usize> {
        let all = &self.snapshot()?.conflicts;
        let selected = self.file.as_ref();
        let found = selected.and_then(|f| all.iter().position(|c| c.path == *f));
        found.or((!all.is_empty()).then_some(0))
    }

    fn install(&mut self, new: Result<Snapshot, String>) -> bool {
        let new = new.map(Arc::new);
        // Go on with the file that follows a resolved one.
        if let (Ok(new), Some(old)) = (&new, self.snapshot())
            && let Some(i) = self.file()
            && !new
                .conflicts
                .iter()
                .any(|c| c.path == old.conflicts[i].path)
        {
            let mut after = old.conflicts[i..].iter();
            let next = after.find(|c| new.conflicts.iter().any(|n| n.path == c.path));
            self.file = next.map(|c| c.path.clone());
        }
        let changed = self.shown.as_ref() != Some(&new);
        self.shown = Some(new);
        changed
    }

    pub fn scroll(&self, delta: i32) {
        let top = self.top.get().min(self.last.get());
        let top = top.saturating_add_signed(delta as isize);
        self.top.set(top.min(self.last.get()));
    }
}

#[derive(Default)]
pub struct Branches {
    desks: HashMap<PathBuf, Desk>,
    /// Counts requests for a new snapshot. An older reply is late.
    asked: u64,
    answered: u64,
    /// The fetch by itself, which has no tab.
    pub timed: Arc<crate::branch::fetch::Timed>,
}

impl Branches {
    pub fn desk(&self, root: &Path) -> Option<&Desk> {
        self.desks.get(root)
    }

    pub fn refresh(&mut self) {
        self.asked += 1;
    }

    /// What Git does in a checkout now.
    pub fn runs(&self, root: &Path) -> bool {
        self.desks.get(root).is_some_and(|d| d.run.is_some())
    }

    pub fn running(&self) -> bool {
        self.desks.values().any(|d| d.run.is_some())
    }
}

/// Leaving the workbench ends its Git commands and their hooks.
impl Drop for Branches {
    fn drop(&mut self) {
        let runs: Vec<_> = self.desks.values().filter_map(|d| d.run.as_ref()).collect();
        runs.iter().for_each(|run| run.stop());
        runs.iter()
            .for_each(|run| run.finish(Duration::from_secs(7)));
        self.timed.finish();
    }
}

/// Reads what the visible branch tabs show.
pub struct BranchJob {
    asked: u64,
    desks: Vec<(Repo, Option<Arc<Snapshot>>)>,
}

pub struct BranchUpdate {
    asked: u64,
    desks: Vec<(Repo, Result<Snapshot, String>)>,
}

impl Job for BranchJob {
    type Reply = BranchUpdate;
    const PACE: Pace = Pace {
        least: Duration::from_secs(3),
        most: Duration::from_secs(12),
    };

    fn urgent(app: &App) -> bool {
        app.branches.asked != app.branches.answered
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let desks: Vec<_> = crate::sync::panes(app)
            .filter_map(|(_, page)| match page {
                Page::Branch(dir) => app.branches.desk(&commit::root(w, dir)),
                _ => None,
            })
            .filter(|desk| desk.run.is_none())
            .map(|desk| (desk.repo.clone(), desk.snapshot().cloned()))
            .collect();
        (!desks.is_empty()).then_some(Self {
            asked: app.branches.asked,
            desks,
        })
    }

    fn read(self) -> BranchUpdate {
        let found = |(repo, old): (Repo, Option<Arc<Snapshot>>)| {
            let shown = repo.verify();
            let shown = shown.and_then(|()| inspect(&repo.root(), old.as_deref()));
            (repo, shown)
        };
        BranchUpdate {
            asked: self.asked,
            desks: self.desks.into_iter().map(found).collect(),
        }
    }

    fn apply(reply: BranchUpdate, app: &mut App) -> bool {
        let late = reply.asked != app.branches.asked;
        let mut changed = false;
        for (repo, shown) in reply.desks {
            let root = repo.root();
            let Some(desk) = app.branches.desks.get_mut(&root) else {
                continue;
            };
            if late || desk.run.is_some() || desk.repo != repo {
                continue;
            }
            changed |= desk.install(shown);
            app.name_branch(&root);
        }
        app.branches.answered = reply.asked;
        changed
    }
}

impl BranchAction {
    pub fn keeps_terminal(self) -> bool {
        !matches!(self, Self::Open(_) | Self::Conflict(_) | Self::File(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        let tab = match self {
            Self::Open(group) => return app.open_branch(group, None),
            Self::Conflict(index) => return app.open_conflict(index),
            Self::New => return Ok(()),
            Self::Fetch(i)
            | Self::Pull(i)
            | Self::Push(i)
            | Self::Force(i)
            | Self::Sync(i)
            | Self::Rebase(i)
            | Self::Switch(i)
            | Self::Compare(i)
            | Self::Go(i, _)
            | Self::Select(i, _)
            | Self::Move(i, _)
            | Self::Take(i, _)
            | Self::File(i)
            | Self::Resolve(i)
            | Self::Commit(i)
            | Self::Stop(i)
            | Self::Copy(i)
            | Self::Dismiss(i) => i,
        };
        let w = app.current();
        let Some(Page::Branch(dir)) = w.tabs.get(tab).map(|t| &t.page) else {
            return Ok(());
        };
        let root = commit::root(w, dir);
        let Some(desk) = app.branches.desks.get_mut(&root) else {
            return Ok(());
        };
        match self {
            Self::Stop(_) => {
                desk.run.iter().for_each(Run::stop);
                return Ok(());
            }
            Self::Copy(_) => {
                return context_menu::copy_bytes(desk.output.join("\n").as_bytes());
            }
            Self::Dismiss(_) => {
                if desk.run.is_none() {
                    desk.report = None;
                    desk.output.clear();
                }
                return Ok(());
            }
            Self::Select(_, _) | Self::Move(_, _) => {
                let Some(old) = desk.file() else {
                    return Ok(());
                };
                let all = &desk.shown.as_ref().unwrap().as_ref().unwrap().conflicts;
                let new = match self {
                    Self::Select(_, i) => i,
                    Self::Move(_, delta) => old.saturating_add_signed(delta as isize),
                    _ => old,
                };
                let new = &all[new.min(all.len() - 1)];
                desk.file = Some(new.path.clone());
                desk.follow.set(true);
                return Ok(());
            }
            _ => {}
        }
        if desk.run.is_some() {
            return Err("Git is still running here. Wait for it or cancel it".into());
        }
        let shown = match &desk.shown {
            None => return Err("Reading the repository…".into()),
            Some(Err(_)) => return Err("Repository unavailable".into()),
            Some(Ok(shown)) => shown.clone(),
        };
        let waits = |o: &Operation| format!("Finish or abort the {} first", o.kind.name());
        let free = || shown.operation.as_ref().map_or(Ok(()), |o| Err(waits(o)));
        let file = desk.file().map(|i| shown.conflicts[i].clone());
        let file = file.ok_or("No file is in conflict");
        match self {
            Self::Fetch(_) => app.start_branch(&root, Task::Fetch),
            Self::Pull(_) | Self::Sync(_) => {
                free()?;
                let Some(up) = &shown.upstream else {
                    return Err("This branch follows no remote branch yet. Push it first".into());
                };
                if up.tracking.is_none() {
                    return Err(format!(
                        "There is no local copy of {} to compare with",
                        up.label()
                    ));
                }
                if shown.apart() && matches!(self, Self::Pull(_)) {
                    return app.start_branch(&root, Task::Look(With::Upstream));
                }
                let task = if matches!(self, Self::Pull(_)) {
                    Task::Pull
                } else {
                    Task::Sync
                };
                app.start_branch(&root, task)
            }
            Self::Push(_) => match &shown.destination {
                Destination::None(why) => Err((*why).into()),
                _ if shown.head.is_none() => Err("There is no commit to push".into()),
                Destination::Choose(all) => {
                    app.choose_target(root, shown.clone(), all.clone());
                    Ok(())
                }
                Destination::To(to) if to.tip.is_some() && shown.outgoing.count == 0 => {
                    Err(format!("{} has all commits", to.label()))
                }
                Destination::To(to) if shown.lost.count > 0 => Err(format!(
                    "{} has commits that are not here. Pull first, or replace them with Force push",
                    to.label()
                )),
                Destination::To(to) => app.start_branch(&root, Task::Push(to.clone())),
            },
            Self::Force(_) => app.ask_force(root, &shown),
            Self::Rebase(_) => {
                free()?;
                let base = shown.base.as_ref().ok_or("There is no base branch")?;
                shown.branch.as_ref().ok_or("No branch is checked out")?;
                if base.remote.is_none() && base.new.count == 0 {
                    return Err(format!("{} has nothing new", base.name()));
                }
                app.start_branch(&root, Task::Look(With::Base))
            }
            Self::Switch(_) => {
                free()?;
                app.choose_branch(root, shown);
                Ok(())
            }
            Self::Compare(_) => {
                shown.branch.as_ref().ok_or("No branch is checked out")?;
                app.choose_base(root, shown);
                Ok(())
            }
            Self::Go(_, step) => {
                let operation = shown.operation.as_ref();
                let operation = operation.ok_or("No merge or rebase waits here")?;
                if step == Step::Skip && operation.kind == Kind::Merge {
                    return Err("A merge has no single commit to skip".into());
                }
                let task = Task::Go(operation.kind, step);
                if step != Step::Continue {
                    app.ask_step(root, &shown, operation, step);
                    return Ok(());
                }
                if !shown.conflicts.is_empty() {
                    return Err("Resolve the conflicts first".into());
                }
                app.start_branch(&root, task)
            }
            Self::Take(_, side) => {
                app.ask_side(root, &shown, file?, side);
                Ok(())
            }
            Self::File(_) => {
                let path = top(&root).join(file?.path);
                if !path.is_file() {
                    return Err("The file is not in the worktree. Take a side instead".into());
                }
                app.remember();
                app.open_page(Page::File(path));
                app.load()
            }
            Self::Resolve(_) => {
                // Staging asks when markers remain, and says so in Changes.
                let prefix = root.strip_prefix(top(&root)).unwrap_or(Path::new(""));
                let path = file?.path;
                let path = path.strip_prefix(prefix);
                let path = path.map_err(|_| "The file is outside this folder. Use a shell")?;
                let key = changes::Key {
                    path: path.to_owned(),
                    kind: changes::Kind::Conflicts,
                };
                let repo = app.branches.desks[&root].repo.clone();
                let folder = app.current().tree.root.clone();
                let request = Request::new(Verb::Stage, vec![(repo, vec![key])]);
                app.staging.send(folder, request);
                Ok(())
            }
            Self::Commit(_) => {
                let w = app.current();
                let mut groups = w.changes.groups.iter();
                let group = groups.position(|g| commit::root(w, &g.dir) == root);
                app.act(Action::Commit(CommitAction::Open(group))).map(drop)
            }
            _ => Ok(()),
        }
    }
}

/// The root of the repository. A project can be a folder below it.
fn top(root: &Path) -> &Path {
    let mut above = root.ancestors();
    above.find(|p| p.join(".git").exists()).unwrap_or(root)
}

impl App {
    fn open_branch(&mut self, group: Option<usize>, file: Option<PathBuf>) -> Result<(), String> {
        let dir = self.repository(group)?;
        self.remember();
        self.focus_right = false;
        self.current_mut().open(Page::Branch(dir.clone()));
        self.load()?;
        let root = commit::root(self.current(), &dir);
        if let Some(desk) = self.branches.desks.get_mut(&root)
            && file.is_some()
        {
            desk.file = file;
            desk.follow.set(true);
        }
        Ok(())
    }

    fn open_conflict(&mut self, index: usize) -> Result<(), String> {
        let w = self.current();
        let Some(item) = w.changes.items.get(index) else {
            return Ok(());
        };
        let path = item.key.path.clone();
        let mut groups = w.changes.groups.iter();
        let group = groups.position(|g| g.range.contains(&index));
        let path = match group {
            Some(i) => path
                .strip_prefix(&w.changes.groups[i].dir)
                .unwrap_or(&path)
                .into(),
            None => {
                let root = &w.tree.root;
                root.strip_prefix(top(root))
                    .map_or(path.clone(), |p| p.join(&path))
            }
        };
        self.open_branch(group, Some(path))
    }

    /// A tab came into view. Make sure that there is something to draw.
    pub fn show_branch(&mut self, dir: &Path) {
        let repo = self.repo_at(dir);
        let desks = &mut self.branches.desks;
        let desk = desks
            .entry(repo.root())
            .or_insert_with(|| Desk::new(repo.clone()));
        if desk.run.is_none() {
            desk.repo = repo;
        }
        self.branches.refresh();
        self.hands.look();
    }

    /// The checkouts whose changes or branch are on screen.
    pub fn branch_repos(&self) -> Vec<Repo> {
        let Some(w) = self.trees.get(self.selected) else {
            return vec![];
        };
        let panel = w.panel == Panel::Changes && !self.layout.right.is_empty();
        let repos: Vec<_> = if panel && w.tree.git {
            vec![self.repo_at(Path::new(""))]
        } else if panel {
            let groups = w.changes.groups.iter();
            groups.map(|g| self.repo_at(&g.dir)).collect()
        } else {
            crate::sync::panes(self)
                .filter_map(|(_, page)| match page {
                    Page::Branch(dir) => Some(self.repo_at(dir)),
                    _ => None,
                })
                .collect()
        };
        let busy = |r: &Repo| {
            let commit = self.commits.desk(&r.root());
            self.branches.runs(&r.root()) || commit.is_some_and(|d| d.run.is_some())
        };
        repos.into_iter().filter(|r| !busy(r)).collect()
    }

    /// A fetch by itself ended.
    pub fn fetched(&mut self, root: &Path, failure: Option<String>) {
        if let Some(desk) = self.branches.desks.get_mut(root) {
            desk.unfetched = failure.map(|f| clean(&f));
        }
        self.repository_changed(root);
    }

    fn start_branch(&mut self, root: &Path, task: Task) -> Result<(), String> {
        let shown = self.branches.desks.get(root).and_then(|d| d.snapshot());
        let shown = shown.cloned().ok_or("Reading the repository…")?;
        self.start_shown(root, task, shown)
    }

    /// Start a task that the user agreed to while they saw this snapshot.
    pub fn start_shown(
        &mut self,
        root: &Path,
        task: Task,
        shown: Arc<Snapshot>,
    ) -> Result<(), String> {
        let commit = self.commits.desk(root);
        if commit.is_some_and(|d| d.run.is_some()) {
            return Err("A commit runs in this worktree. Wait for it or cancel it".into());
        }
        let desk = self.branches.desks.get_mut(root);
        let Some(desk) = desk.filter(|d| d.run.is_none()) else {
            return Err("Git is still running here. Wait for it or cancel it".into());
        };
        desk.report = None;
        desk.failed = None;
        desk.output.clear();
        desk.version = 0;
        desk.top.set(0);
        desk.run = Some(Run::start(Order {
            repo: desk.repo.clone(),
            task,
            shown,
        }));
        Ok(())
    }

    pub fn poll_branches(&mut self) -> bool {
        let mut changed = false;
        let mut ended = vec![];
        for (root, desk) in &mut self.branches.desks {
            let Some(run) = &desk.run else { continue };
            let end = run.end();
            {
                let output = run.output.lock().unwrap();
                if output.version != desk.version {
                    desk.version = output.version;
                    desk.output = output.lines();
                    changed = true;
                }
            }
            if let Some(end) = end {
                desk.failed = match end.end {
                    End::Failed(_) => Some(run.task.doing()),
                    _ => None,
                };
                desk.run = None;
                ended.push((root.clone(), end));
            }
        }
        for (root, end) in ended {
            changed = true;
            self.end_branch(root, end);
        }
        changed
    }

    fn end_branch(&mut self, root: PathBuf, outcome: Outcome) {
        let visible = {
            let w = self.trees.get(self.selected);
            crate::sync::panes(self).any(|(_, page)| {
                matches!(page, Page::Branch(dir)
                    if w.is_some_and(|w| commit::root(w, dir) == root))
            })
        };
        let Some(desk) = self.branches.desks.get_mut(&root) else {
            return;
        };
        desk.install(outcome.shown);
        desk.unfetched = None;
        let mut unseen = None;
        let mut ask = None;
        desk.report = Some(match outcome.end {
            End::Done(text) => {
                // What the server said, such as the address of a new pull
                // request, is worth keeping. The rest is progress.
                desk.output.retain(|l| said(l));
                Report::Done(clean(&text))
            }
            End::Ask(with, note) => {
                desk.output.clear();
                ask = Some((with, note));
                let what = match with {
                    With::Upstream => "The branches went apart. Press Pull… to choose",
                    With::Base => "Fetched. Press Rebase… to go on",
                };
                Report::Wait(what.into())
            }
            End::Paused(text) => {
                unseen = Some("Git waits for you · see the branch tab");
                Report::Wait(clean(&text))
            }
            End::Changed(text) => {
                unseen = Some("Nothing was done · the repository changed");
                Report::Wait(clean(&text))
            }
            End::Stopped(text) => Report::Failed(clean(&text)),
            End::Failed(text) => {
                unseen = Some("Git failed · see the branch tab");
                Report::Failed(clean(&text))
            }
        });
        if let Some((with, note)) = ask {
            // A dialog that appears later could take a key meant for
            // something else.
            if visible && !self.attached && !self.overlay.is_open() && !self.interrupted {
                self.ask_join(&root, with, note);
            } else {
                unseen = Some("The branch tab has a question");
            }
        }
        if let Some(text) = unseen.filter(|_| !visible) {
            self.error = Some(text.into());
        }
        self.name_branch(&root);
        self.repository_changed(&root);
    }

    /// Show a new branch in the sidebar at once.
    fn name_branch(&mut self, root: &Path) {
        let shown = self.branches.desks.get(root).and_then(|d| d.snapshot());
        let Some(name) = shown.and_then(|s| s.branch.clone()) else {
            return;
        };
        let mut trees = self.trees.iter_mut();
        if let Some(w) = trees.find(|w| w.tree.git && w.tree.root == root) {
            w.tree.branch = name;
        }
    }

    /// The names of the sessions that work in a checkout.
    fn sessions_in(&self, root: &Path) -> Vec<String> {
        let inside = |s: &&Session| {
            let dir = s.dir.as_deref();
            dir.is_some_and(|d| Path::new(d).starts_with(root))
        };
        let all = self.trees.iter().flat_map(|w| &w.sessions);
        let mut names: Vec<_> = all.filter(inside).map(|s| clean(&s.name)).collect();
        names.sort();
        names.dedup();
        names
    }
}

#[cfg(test)]
mod tests;
