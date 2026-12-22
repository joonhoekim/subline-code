//! The commit tab: a message for each checkout, what a commit would record,
//! and the commit that is running.
use super::*;

pub mod drafts;

use crate::{
    background::{Job, Pace},
    changes::{
        commit::{self, End, Order, Run, Snapshot, State},
        repo::Repo,
    },
    instructions::draft::Drafting,
    overlay::Flow,
    widgets::Confirm,
};
use crossterm::event::KeyEventKind;
use drafts::{Amend, Draft};
use ratatui::layout::{Position, Rect};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};
use std::{
    cell::{Cell, RefCell},
    path::Path,
};

/// Each names the tab it is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CommitAction {
    /// Open the tab for a repository of the panel, or for the selected one.
    Open(Option<usize>),
    Write(usize),
    Commit(usize),
    Amend(usize),
    Stop(usize),
    Copy(usize),
    Dismiss(usize),
}

pub const OPEN: Command = Command {
    id: "commit.open",
    name: "Write a commit",
    place: Place::Window,
    bindings: &[char('c')],
    help: HelpRow::Row(
        &["commit.open", "commit.commit"],
        "Write a commit / commit it",
    ),
    action: |app| {
        let git = app.trees.get(app.selected).is_some_and(can_commit);
        git.then_some(Action::Commit(CommitAction::Open(None)))
    },
    available: |app| app.trees.get(app.selected).is_some_and(can_commit),
};
pub const WRITE: Command = Command {
    id: "commit.write",
    name: "Edit the commit message",
    place: Place::Commit,
    bindings: &[Binding::new(Key::Enter)],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Commit(CommitAction::Write(i))),
    available: |app| on_tab(app).is_some(),
};
pub const COMMIT: Command = Command {
    id: "commit.commit",
    name: "Commit",
    place: Place::Commit,
    bindings: &[ctrl('s').once()],
    help: HelpRow::Shared,
    action: |app| on_tab(app).map(|i| Action::Commit(CommitAction::Commit(i))),
    available: |app| on_tab(app).is_some(),
};

pub const AMEND: Command = Command {
    id: "commit.amend",
    name: "Amend the last commit",
    place: Place::Commit,
    bindings: &[alt_key(Key::Char('a'), KeyModifiers::ALT).once()],
    help: HelpRow::Row(
        &["commit.amend", "commit.copy", "commit.end"],
        "Amend / copy output / cancel or dismiss",
    ),
    action: |app| on_tab(app).map(|i| Action::Commit(CommitAction::Amend(i))),
    available: |app| on_tab(app).is_some(),
};
pub const COPY: Command = Command {
    id: "commit.copy",
    name: "Copy the output of a commit",
    place: Place::Commit,
    bindings: &[alt_key(Key::Char('o'), KeyModifiers::ALT).once()],
    help: HelpRow::Shared,
    action: |app| {
        let i = on_tab(app).filter(|_| shown_desk(app).is_some_and(|d| !d.output.is_empty()))?;
        Some(Action::Commit(CommitAction::Copy(i)))
    },
    available: |app| shown_desk(app).is_some_and(|d| !d.output.is_empty()),
};
/// Cancels what runs, or dismisses what the last commit said.
pub const END: Command = Command {
    id: "commit.end",
    name: "Cancel a commit or dismiss its result",
    place: Place::Commit,
    bindings: &[alt_key(Key::Char('x'), KeyModifiers::ALT).once()],
    help: HelpRow::Shared,
    action: |app| {
        let i = on_tab(app)?;
        Some(Action::Commit(if shown_desk(app)?.run.is_some() {
            CommitAction::Stop(i)
        } else {
            CommitAction::Dismiss(i)
        }))
    },
    available: |app| shown_desk(app).is_some_and(|d| d.run.is_some() || d.report.is_some()),
};

fn shown_desk(app: &App) -> Option<&Desk> {
    on_tab(app)?;
    let w = app.trees.get(app.selected)?;
    match w.page() {
        Some(Page::Commit(dir)) => app.commits.desk(&root(w, dir)),
        _ => None,
    }
}

fn can_commit(w: &Worktree) -> bool {
    w.tree.git || !w.changes.groups.is_empty()
}

/// The active tab, when it is a commit and has the focus.
fn on_tab(app: &App) -> Option<usize> {
    let w = app.trees.get(app.selected)?;
    let shown = matches!(w.page(), Some(Page::Commit(_))) && !app.focus_right;
    w.active.filter(|_| shown)
}

/// The end of the last commit from this tab.
pub enum Report {
    Done {
        text: String,
        note: Option<String>,
    },
    /// The staged files were not the ones on screen.
    Changed(String),
    Failed(String),
}

pub struct Desk {
    repo: Repo,
    message: RefCell<TextArea<'static>>,
    amended: RefCell<TextArea<'static>>,
    /// The commit to replace.
    pub amend: Option<String>,
    /// The draft was read, or there is nowhere to read it from.
    loaded: bool,
    edit: u64,
    saved: u64,
    /// The message Git prepared, once offered, is not offered again.
    offered: Option<String>,
    pub shown: Option<Result<Snapshot, String>>,
    /// Whether that says if the commit to amend is published.
    checked: bool,
    pub run: Option<Run>,
    /// Kept after the end, until the next commit.
    pub output: Vec<String>,
    version: u64,
    pub report: Option<Report>,
    /// The last commit failed, not because the user stopped it.
    failed: bool,
    pub drafting: Drafting,
    /// The message before a draft took its place, and that draft.
    replaced: Option<(String, String)>,
    /// The first row of the list or output, and how far it can go.
    pub top: Cell<usize>,
    pub last: Cell<usize>,
    pub area: Cell<Rect>,
}

fn editor(text: &str) -> RefCell<TextArea<'static>> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines = text.split('\n').map(printable).collect();
    let mut area = TextArea::new(lines);
    area.set_wrap_mode(WrapMode::WordOrGlyph);
    area.set_cursor_line_style(Default::default());
    area.set_cursor_style(Default::default());
    area.move_cursor(CursorMove::Bottom);
    area.move_cursor(CursorMove::End);
    RefCell::new(area)
}

fn printable(line: &str) -> String {
    line.chars()
        .filter(|c| !c.is_control() || *c == '\t')
        .collect()
}

const LONGEST: usize = 64 * 1024;

impl Desk {
    fn new(repo: Repo) -> Self {
        Self {
            repo,
            message: editor(""),
            amended: editor(""),
            amend: None,
            loaded: false,
            edit: 0,
            saved: 0,
            offered: None,
            shown: None,
            checked: false,
            run: None,
            output: vec![],
            version: 0,
            report: None,
            failed: false,
            drafting: Drafting::Off,
            replaced: None,
            top: Cell::new(0),
            last: Cell::new(0),
            area: Cell::default(),
        }
    }

    pub fn text(&self) -> &RefCell<TextArea<'static>> {
        if self.amend.is_some() {
            &self.amended
        } else {
            &self.message
        }
    }

    fn written(area: &RefCell<TextArea<'static>>) -> String {
        area.borrow().lines().join("\n")
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.shown.as_ref()?.as_ref().ok()
    }

    fn draft(&self) -> Draft {
        let amend = self.amend.clone().map(|head| Amend {
            head,
            message: Self::written(&self.amended),
        });
        Draft::new(&self.repo.root(), Self::written(&self.message), amend)
    }

    fn restore(&mut self, draft: Option<Draft>) {
        self.loaded = true;
        if let Some(draft) = draft {
            // Keep what was typed before the file was read.
            let typed = Self::written(&self.message);
            let both = [draft.message, typed].join("\n");
            self.message = editor(both.strip_suffix('\n').unwrap_or(&both));
            if let Some(amend) = draft.amend {
                self.amended = editor(&amend.message);
                self.amend = Some(amend.head);
            }
        }
    }

    fn install(&mut self, new: Result<Snapshot, String>) -> bool {
        let head = new.as_ref().ok().and_then(|s| s.head.clone());
        if new.is_ok() && self.amend.is_some() && self.amend != head {
            // Its message describes a commit that is no longer the last one.
            self.amend = None;
            let written = Self::written(&self.amended);
            if Self::written(&self.message).trim().is_empty() {
                self.message = editor(&written);
            }
            self.edit += 1;
            let text = "The last commit is a different one now. Amend is off.";
            self.report = Some(Report::Changed(text.into()));
        }
        if let Ok(new) = &new
            && new.prepared != self.offered
        {
            let written = Self::written(&self.message);
            let untouched = written.trim().is_empty() || Some(&written) == self.offered.as_ref();
            if untouched {
                self.message = editor(new.prepared.as_deref().unwrap_or_default());
                self.edit += 1;
            }
            self.offered.clone_from(&new.prepared);
        }
        let changed = self.shown.as_ref() != Some(&new);
        let print = |s: &Result<Snapshot, String>| s.as_ref().ok().map(|s| s.print);
        if changed && self.shown.as_ref().and_then(print) != print(&new) {
            self.drafting.outdate();
        }
        self.shown = Some(new);
        changed
    }

    /// Why the last commit failed, while that is on the page.
    pub fn refused(&self) -> Option<&str> {
        match &self.report {
            Some(Report::Failed(text)) if self.failed && self.run.is_none() => Some(text),
            _ => None,
        }
    }

    /// Whether a message can be drafted: there is something to describe.
    pub fn drafts(&self) -> bool {
        let shown = self
            .snapshot()
            .filter(|_| self.run.is_none() && self.loaded);
        shown.is_some_and(|s| s.conflicts == 0 && !s.staged.is_empty())
    }

    pub fn message(&self) -> String {
        Self::written(self.text())
    }

    /// Put a draft in the place of the message.
    pub fn place(&mut self, draft: &str) {
        let before = self.message();
        self.rewrite(draft);
        self.replaced = Some((before, self.message()));
    }

    /// Whether the draft stands there unchanged, so that it can be taken back.
    pub fn placed(&self) -> bool {
        let draft = self.replaced.as_ref().map(|(_, draft)| draft);
        draft.is_some_and(|d| *d == self.message())
    }

    pub fn take_back(&mut self) {
        if let Some((before, _)) = self.replaced.take() {
            self.rewrite(&before);
        }
        self.drafting = Drafting::Off;
    }

    fn rewrite(&mut self, text: &str) {
        let lines: Vec<_> = text.split('\n').map(printable).collect();
        let mut area = self.text().borrow_mut();
        area.select_all();
        area.insert_str(lines.join("\n"));
        area.move_cursor(CursorMove::Top);
        area.move_cursor(CursorMove::End);
        drop(area);
        self.edit += 1;
    }

    /// Why a commit is not possible now.
    pub fn obstacle(&self) -> Option<&'static str> {
        let shown = match &self.shown {
            None => return Some("Reading the repository…"),
            Some(Err(_)) => return Some("Repository unavailable"),
            Some(Ok(shown)) => shown,
        };
        let stopped = matches!(
            shown.state,
            State::Merge | State::CherryPick | State::Revert
        );
        if self.amend.is_some() && !self.checked {
            Some("Reading the repository…")
        } else if shown.conflicts > 0 {
            Some("Resolve and stage the conflicts first")
        } else if self.amend.is_some() && stopped {
            Some("Finish the merge or pick before amending")
        } else if shown.staged.is_empty() && self.amend.is_none() && shown.state != State::Merge {
            Some("Nothing is staged. Use + in Changes")
        } else if Self::written(self.text()).trim().is_empty() {
            Some("Write a message first")
        } else {
            None
        }
    }

    pub fn scroll(&self, delta: i32) {
        let top = self.top.get().min(self.last.get());
        self.top.set(
            top.saturating_add_signed(delta as isize)
                .min(self.last.get()),
        );
    }
}

#[derive(Default)]
pub struct Commits {
    /// Where drafts are kept. None keeps them in this window only.
    pub store: Option<PathBuf>,
    desks: HashMap<PathBuf, Desk>,
    /// The message of the active tab has the keyboard.
    typing: bool,
    /// Counts requests for a new snapshot. An older reply is late.
    asked: u64,
    answered: u64,
}

impl Commits {
    pub fn desk(&self, root: &Path) -> Option<&Desk> {
        self.desks.get(root)
    }

    pub fn desk_mut(&mut self, root: &Path) -> Option<&mut Desk> {
        self.desks.get_mut(root)
    }

    /// The repository changed, so read it again now.
    pub fn refresh(&mut self) {
        self.asked += 1;
    }

    /// Until the old draft is read, saving would replace it with less.
    pub fn unsaved(&self) -> impl Iterator<Item = (Draft, (PathBuf, u64))> {
        let desks = self.desks.iter();
        let desks = desks.filter(|(_, d)| d.edit != d.saved && d.loaded);
        desks.map(|(root, d)| (d.draft(), (root.clone(), d.edit)))
    }

    pub fn saved(&mut self, root: &Path, edit: u64) {
        if let Some(desk) = self.desks.get_mut(root) {
            desk.saved = edit;
        }
    }

    pub fn running(&self) -> bool {
        self.desks.values().any(|d| d.run.is_some())
    }
}

/// Leaving the workbench ends its hooks and keeps the drafts. When the window
/// is killed instead, Git finishes or fails by itself, as in a shell.
impl Drop for Commits {
    fn drop(&mut self) {
        let runs: Vec<_> = self.desks.values().filter_map(|d| d.run.as_ref()).collect();
        runs.iter().for_each(|run| run.stop());
        runs.iter()
            .for_each(|run| run.finish(Duration::from_secs(7)));
        if let Some(dir) = &self.store {
            let late = self.desks.iter_mut();
            for (root, desk) in late.filter(|(_, d)| !d.loaded && d.edit != d.saved) {
                if let Ok(draft) = drafts::load(dir, root) {
                    desk.restore(draft);
                }
            }
        }
        let drafts: Vec<_> = self.unsaved().map(|(draft, _)| draft).collect();
        if let Some(dir) = &self.store
            && !drafts.is_empty()
        {
            let _ = drafts::save(dir, drafts);
        }
    }
}

/// Reads what the visible commit tabs show.
pub struct CommitJob {
    asked: u64,
    desks: Vec<Wanted>,
}

struct Wanted {
    repo: Repo,
    amend: bool,
    /// Where to read the draft, the first time.
    drafts: Option<PathBuf>,
}

struct Found {
    repo: Repo,
    amend: bool,
    shown: Result<Snapshot, String>,
    draft: Option<io::Result<Option<Draft>>>,
}

pub struct CommitUpdate {
    asked: u64,
    desks: Vec<Found>,
}

impl Job for CommitJob {
    type Reply = CommitUpdate;
    const PACE: Pace = Pace::fixed(Duration::from_secs(3));

    fn urgent(app: &App) -> bool {
        app.commits.asked != app.commits.answered
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let desks: Vec<_> = crate::sync::panes(app)
            .filter_map(|(_, page)| match page {
                Page::Commit(dir) => app.commits.desk(&root(w, dir)),
                _ => None,
            })
            .map(|desk| Wanted {
                repo: desk.repo.clone(),
                amend: desk.amend.is_some(),
                drafts: app.commits.store.clone().filter(|_| !desk.loaded),
            })
            .collect();
        (!desks.is_empty()).then_some(Self {
            asked: app.commits.asked,
            desks,
        })
    }

    fn read(self) -> CommitUpdate {
        let found = |wanted: Wanted| {
            let root = wanted.repo.root();
            // Before the slower part, while the user may already type.
            let draft = wanted.drafts.map(|dir| drafts::load(&dir, &root));
            let shown = wanted.repo.verify();
            Found {
                shown: shown.and_then(|()| commit::inspect(&root, wanted.amend)),
                draft,
                repo: wanted.repo,
                amend: wanted.amend,
            }
        };
        CommitUpdate {
            asked: self.asked,
            desks: self.desks.into_iter().map(found).collect(),
        }
    }

    fn apply(reply: CommitUpdate, app: &mut App) -> bool {
        let late = reply.asked != app.commits.asked;
        let mut changed = false;
        for found in reply.desks {
            let Some(desk) = app.commits.desks.get_mut(&found.repo.root()) else {
                continue;
            };
            if !desk.loaded {
                desk.restore(match found.draft {
                    Some(Err(e)) => {
                        let e = e.to_string();
                        crate::logs::note("Draft unavailable", &e);
                        app.error = Some(format!("Draft unavailable · {}", clean(&e)));
                        None
                    }
                    Some(Ok(draft)) => draft,
                    None => None,
                });
                changed = true;
            }
            // Whether a commit is published is read only for an amend.
            if late || desk.run.is_some() || desk.repo != found.repo {
                continue;
            }
            changed |= desk.install(found.shown);
            desk.checked = found.amend;
            if found.amend != desk.amend.is_some() {
                app.commits.asked += 1;
            }
        }
        app.commits.answered = reply.asked;
        changed
    }
}

pub fn root(w: &Worktree, dir: &Path) -> PathBuf {
    if dir.as_os_str().is_empty() {
        w.tree.root.clone()
    } else {
        w.tree.root.join(dir)
    }
}

impl CommitAction {
    pub fn keeps_terminal(self) -> bool {
        !matches!(self, Self::Open(_) | Self::Write(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        let tab = match self {
            Self::Open(group) => return app.open_commit(group),
            Self::Write(i)
            | Self::Commit(i)
            | Self::Amend(i)
            | Self::Stop(i)
            | Self::Copy(i)
            | Self::Dismiss(i) => i,
        };
        let w = app.current();
        let Some(Page::Commit(dir)) = w.tabs.get(tab).map(|t| &t.page) else {
            return Ok(());
        };
        let root = root(w, dir);
        if matches!(self, Self::Write(_)) {
            return app.write_commit(tab);
        }
        let branch_runs = app.branches.runs(&root);
        let Some(desk) = app.commits.desks.get_mut(&root) else {
            return Ok(());
        };
        match self {
            Self::Commit(_) if desk.run.is_some() => {}
            Self::Commit(_) => {
                if branch_runs {
                    return Err(
                        "Git is still running in the branch tab. Wait for it or cancel it".into(),
                    );
                }
                if let Some(why) = desk.obstacle() {
                    return Err(why.into());
                }
                let shown = desk.snapshot();
                let last = shown.and_then(|s| s.last.as_ref());
                let state = shown.map(|s| s.state);
                let warning = if desk.amend.is_none() {
                    None
                } else if let Some(name) = last.and_then(|l| l.published.as_ref()) {
                    Some(format!("It is already on {}.", clean(name)))
                } else if state == Some(State::Rebase) {
                    Some("A rebase stopped after this commit.".to_owned())
                } else {
                    None
                };
                let (Some(note), Some(last)) = (warning, last) else {
                    app.start_commit(&root);
                    return Ok(());
                };
                let subject = last.message.lines().next().unwrap_or_default();
                let item = format!("{}  {subject}", last.short);
                app.overlay.open(Confirm {
                    title: "Replace this commit?".into(),
                    note,
                    items: vec![item],
                    button: "Amend",
                    run: Box::new(move |app| {
                        app.start_commit(&root);
                        Ok(Flow::Close)
                    }),
                });
            }
            Self::Amend(_) if desk.run.is_some() => {}
            Self::Amend(_) => {
                if desk.amend.take().is_none() {
                    let shown = desk.snapshot().ok_or("Reading the repository…")?;
                    let last = shown.last.as_ref().ok_or("There is no commit to amend")?;
                    let message = last.message.clone();
                    desk.amend = shown.head.clone();
                    desk.amended = editor(&message);
                    // Show the subject, however long the message is.
                    let mut area = desk.amended.borrow_mut();
                    area.move_cursor(CursorMove::Top);
                    area.move_cursor(CursorMove::End);
                    drop(area);
                    desk.checked = false;
                }
                desk.edit += 1;
                desk.drafting = Drafting::Off;
                desk.report = None;
                desk.output.clear();
                desk.top.set(0);
                app.commits.refresh();
            }
            Self::Stop(_) => {
                if let Some(run) = &desk.run {
                    run.stop();
                }
            }
            Self::Copy(_) => {
                let text = desk.output.join("\n");
                context_menu::copy_bytes(text.as_bytes())?;
            }
            Self::Dismiss(_) => {
                desk.report = None;
                desk.output.clear();
                desk.top.set(0);
            }
            Self::Open(_) | Self::Write(_) => {}
        }
        Ok(())
    }
}

impl App {
    /// Whether keys go into a commit message.
    pub fn is_writing(&self) -> bool {
        self.commits.typing && !self.attached && on_tab(self).is_some()
    }

    fn open_commit(&mut self, group: Option<usize>) -> Result<(), String> {
        let dir = self.repository(group)?;
        self.remember();
        self.focus_right = false;
        self.current_mut().open(Page::Commit(dir));
        self.load()?;
        self.commits.typing = true;
        Ok(())
    }

    /// The folder of a repository of the panel, or of the selected one. Empty
    /// for the worktree itself.
    pub fn repository(&self, group: Option<usize>) -> Result<PathBuf, String> {
        let w = self.current();
        if w.tree.git {
            Ok(PathBuf::new())
        } else {
            let rows = w.change_rows();
            let selected = || rows.selected(w.change).and_then(|line| rows.repo(line));
            let only = || (w.changes.groups.len() == 1).then_some(0);
            let i = group.or_else(selected).or_else(only);
            let group = i.and_then(|i| w.changes.groups.get(i));
            group
                .map(|g| g.dir.clone())
                .ok_or("Select a repository in Changes first".into())
        }
    }

    fn write_commit(&mut self, tab: usize) -> Result<(), String> {
        if self.current().active != Some(tab) {
            self.remember();
            self.current_mut().select(tab);
            self.load()?;
        }
        self.focus_right = false;
        self.commits.typing = true;
        Ok(())
    }

    pub fn repo_at(&self, dir: &Path) -> Repo {
        let w = &self.trees[self.selected];
        let groups = &w.changes.groups;
        let group = groups.iter().position(|g| g.dir == dir);
        if dir.as_os_str().is_empty() {
            w.changes.repo(&w.tree.root, None)
        } else if group.is_some() {
            w.changes.repo(&w.tree.root, group)
        } else {
            // The folder's repositories are not listed yet.
            Repo::below(&w.tree.root, dir)
        }
    }

    /// A tab came into view. Make sure that there is something to draw.
    pub fn show_commit(&mut self, dir: &Path) {
        let repo = self.repo_at(dir);
        let desks = &mut self.commits.desks;
        let desk = desks
            .entry(repo.root())
            .or_insert_with(|| Desk::new(repo.clone()));
        if desk.run.is_none() {
            desk.repo = repo;
        }
        self.commits.refresh();
        self.hands.look();
    }

    fn start_commit(&mut self, root: &Path) {
        let Some(desk) = self.commits.desks.get_mut(root) else {
            return;
        };
        let Some(print) = desk.snapshot().map(|s| s.print) else {
            return;
        };
        desk.report = None;
        desk.failed = false;
        desk.drafting = Drafting::Off;
        desk.replaced = None;
        desk.output.clear();
        desk.version = 0;
        desk.top.set(usize::MAX);
        desk.run = Some(Run::start(Order {
            repo: desk.repo.clone(),
            message: Desk::written(desk.text()),
            amend: desk.amend.is_some(),
            print,
        }));
    }

    pub fn poll_commits(&mut self) -> bool {
        let mut changed = false;
        let mut ended = vec![];
        for desk in self.commits.desks.values_mut() {
            if !desk.drafting.runs() {
                continue;
            }
            let now = desk.message();
            if let Some(draft) = desk.drafting.poll(&now) {
                changed = true;
                if let Some(text) = draft {
                    desk.place(&text);
                }
            }
        }
        for (root, desk) in &mut self.commits.desks {
            let Some(run) = &desk.run else { continue };
            let end = run.end();
            {
                let output = run.output.lock().unwrap();
                if output.version != desk.version {
                    desk.version = output.version;
                    // Follow the end unless the user scrolled away from it.
                    let follows = desk.top.get() >= desk.last.get();
                    desk.output = output.lines();
                    if follows {
                        desk.top.set(usize::MAX);
                    }
                    changed = true;
                }
            }
            if let Some(end) = end {
                desk.run = None;
                ended.push((root.clone(), end));
            }
        }
        for (root, end) in ended {
            changed = true;
            self.end_commit(&root, end);
        }
        changed
    }

    fn end_commit(&mut self, root: &Path, end: End) {
        let visible = {
            let w = self.trees.get(self.selected);
            crate::sync::panes(self).any(|(_, page)| {
                matches!(page, Page::Commit(dir)
                    if w.is_some_and(|w| self::root(w, dir) == root))
            })
        };
        let Some(desk) = self.commits.desks.get_mut(root) else {
            return;
        };
        let mut unseen = None;
        desk.report = match end {
            End::Done {
                short,
                subject,
                note,
            } => {
                if desk.amend.take().is_some() {
                    desk.amended = editor("");
                } else {
                    desk.message = editor("");
                }
                desk.edit += 1;
                desk.output.clear();
                desk.top.set(0);
                Some(Report::Done {
                    text: format!("{short} {}", clean(&subject)),
                    note: note.map(|n| clean(&n)),
                })
            }
            End::Changed(new) => {
                let old = desk.snapshot().cloned().unwrap_or_default();
                let what = commit::difference(&old, &new);
                let amends = desk.amend.is_some();
                desk.install(Ok(*new));
                desk.top.set(0);
                let off = if amends && desk.amend.is_none() {
                    " Amend is off."
                } else {
                    ""
                };
                let text = if what.is_empty() {
                    "The staged files changed".into()
                } else {
                    format!("Changed since it was shown: {what}")
                };
                let text = clean(&format!(
                    "{text}. Nothing was committed. Check the list.{off}"
                ));
                unseen = Some("Nothing was committed · the staged files changed");
                Some(Report::Changed(text))
            }
            End::Stopped => Some(Report::Failed("Stopped. Nothing was committed.".into())),
            End::Failed(text) => {
                desk.failed = true;
                unseen = Some("The commit failed · see its tab");
                Some(Report::Failed(clean(&text)))
            }
        };
        if let Some(text) = unseen.filter(|_| !visible) {
            self.error = Some(text.into());
        }
        self.repository_changed(root);
    }

    /// Read again what shows this checkout. Replies on their way are late.
    pub fn repository_changed(&mut self, root: &Path) {
        for w in &mut self.trees {
            let below = root.parent() == Some(w.tree.root.as_path());
            if w.tree.root == root || below && !w.tree.git {
                w.files.outdate();
                w.changes_requested = true;
            }
        }
        self.commits.refresh();
        self.branches.refresh();
    }

    /// Keys and pastes while a message has the keyboard.
    pub fn commit_input(&mut self, event: Event) -> Result<bool, String> {
        let Some(tab) = on_tab(self) else {
            return Ok(true);
        };
        if let Event::Key(k) = &event {
            let control = k.modifiers.contains(KeyModifiers::CONTROL);
            match k.code {
                _ if keys::hears(Place::Commit, k) => return self.key(*k),
                Key::Esc => {
                    self.commits.typing = false;
                    return Ok(true);
                }
                Key::Enter if control => {
                    if k.kind != KeyEventKind::Press {
                        return Ok(true);
                    }
                    self.error = None;
                    return self.act(Action::Commit(CommitAction::Commit(tab)));
                }
                Key::Tab | Key::BackTab | Key::F(_) => {
                    self.commits.typing = false;
                    return self.key(*k);
                }
                Key::PageUp | Key::PageDown => return self.key(*k),
                _ => {}
            }
        }
        let w = &self.trees[self.selected];
        let Some(Page::Commit(dir)) = w.page() else {
            return Ok(true);
        };
        let root = root(w, dir);
        let Some(desk) = self.commits.desks.get_mut(&root) else {
            return Ok(true);
        };
        if desk.run.is_some() {
            return Ok(true);
        }
        self.error = None;
        let mut area = desk.text().borrow_mut();
        let size: usize = area.lines().iter().map(|l| l.len() + 1).sum();
        let changed = match event {
            Event::Paste(text) => {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if size + text.len() > LONGEST {
                    return Err("A commit message can have up to 64 KiB".into());
                }
                let lines: Vec<_> = text.split('\n').map(printable).collect();
                area.insert_str(lines.join("\n"))
            }
            Event::Key(k) => {
                let control = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Char('z') if control => area.undo(),
                    Key::Char('y') if control => area.redo(),
                    Key::Char(c) if c.is_control() => false,
                    Key::Char(_) | Key::Enter if size >= LONGEST => false,
                    // Shift+Enter and Alt+Enter also start a new line.
                    Key::Enter => {
                        area.insert_newline();
                        true
                    }
                    _ => area.input(k),
                }
            }
            _ => false,
        };
        drop(area);
        if changed {
            desk.edit += 1;
        }
        Ok(true)
    }

    /// Put the cursor where the pointer is in a message.
    pub fn commit_click(&mut self, tab: usize, p: Position) {
        let w = &self.trees[self.selected];
        let Some(Page::Commit(dir)) = w.tabs.get(tab).map(|t| &t.page) else {
            return;
        };
        let Some(desk) = self.commits.desks.get(&root(w, dir)) else {
            return;
        };
        let body = desk.area.get();
        if !body.contains(p) {
            return;
        }
        let mut area = desk.text().borrow_mut();
        let (y, x) = area.scroll_offset();
        let row = usize::from(y) + usize::from(p.y - body.y);
        let column = usize::from(x) + usize::from(p.x - body.x);
        let to = area.screen_to_data(row, column);
        area.cancel_selection();
        area.move_cursor(CursorMove::Jump(to.0 as u16, to.1 as u16));
    }

    /// The message gives up the keyboard for good when the focus is elsewhere.
    /// Coming back to its tab by key must not turn commands into text.
    pub fn check_writing(&mut self) {
        if on_tab(self).is_none() {
            self.commits.typing = false;
        }
    }

    /// Closing the window ends a running commit, so ask first.
    pub fn quit(&mut self) -> bool {
        let (title, note) = if self.commits.running() {
            ("Stop the commit and quit?", "A hook is still running.")
        } else if self.branches.running() {
            (
                "Stop Git and quit?",
                "A command of the branch tab is still running.",
            )
        } else {
            return false;
        };
        self.overlay.open(Confirm {
            title: title.into(),
            note: note.into(),
            items: vec![],
            button: "Quit",
            run: Box::new(|_| Ok(Flow::then(|_| Ok(false)))),
        });
        true
    }
}

#[cfg(test)]
mod tests;
