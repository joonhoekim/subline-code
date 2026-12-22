//! The commits of a repository. The list is read as far as it is looked at,
//! so its length does not matter.
pub mod graph;
pub mod log;

use crate::keys::{Place, hears, history as keys};
use crate::{
    App, Page,
    background::{Job, Pace},
    changes::stream::{Stream, Update as Read},
    widgets::{Edit, List, TextField},
};
use crossterm::event::{Event, KeyCode as Key, KeyEvent, KeyModifiers};
use log::{Commit, Detail, Request, Terms, Update};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const QUERY: usize = 1024;
/// How long typing has to pause before a search starts.
const PAUSE: Duration = Duration::from_millis(250);
/// Commits read beyond those on screen.
const AHEAD: usize = 500;

#[derive(Default)]
pub struct History {
    pub query: TextField,
    /// The field has the keyboard, and not the list.
    pub typing: bool,
    pub all: bool,
    pub commits: Vec<Commit>,
    pub list: List,
    /// None while the list grows. True when the limit ended it.
    pub result: Option<Result<bool, String>>,
    /// The message fills the page, from this line on.
    pub message: Option<usize>,
    /// The last of these lines that can come first, as drawn.
    pub last_line: Cell<usize>,
    detail: Option<(Box<str>, Result<Detail, String>)>,
    run: Option<Stream<Update>>,
    due: Option<Instant>,
    /// What the list on screen answers.
    shown: Option<Request>,
    /// The branches and tags it was read with.
    refs: Option<u64>,
    /// The list that replaces this one after a branch moved.
    fresh: Option<Vec<Commit>>,
}

impl History {
    pub fn new(all: bool) -> Self {
        Self {
            all,
            ..Self::default()
        }
    }

    fn request(&self) -> Request {
        Request {
            text: self.query.trim().to_owned(),
            all: self.all,
        }
    }

    pub fn terms(&self) -> Terms {
        Terms::parse(&self.query)
    }

    pub fn selected(&self) -> Option<&Commit> {
        self.commits.get(self.list.index)
    }

    pub fn detail(&self) -> Option<&Result<Detail, String>> {
        let id = &self.selected()?.id;
        let (known, detail) = self.detail.as_ref()?;
        (known == id).then_some(detail)
    }

    /// More commits, or the first ones, are about to arrive.
    pub fn running(&self) -> bool {
        let more = self.run.is_none() || self.commits.len() < self.wanted();
        self.due.is_some() || self.result.is_none() && more
    }

    fn wanted(&self) -> usize {
        self.list.index + AHEAD
    }

    /// Read again after a pause. The old program stops now.
    fn change(&mut self) {
        (self.run, self.fresh) = (None, None);
        self.due = Some(Instant::now() + PAUSE);
    }

    fn start(&mut self, root: &Path) {
        let request = self.request();
        self.due = None;
        self.result = None;
        self.refs = None;
        if self.shown.as_ref() == Some(&request) && !self.commits.is_empty() {
            // The same list, with what is new in it.
            self.fresh = Some(vec![]);
        } else {
            self.fresh = None;
            self.commits.clear();
            self.list.reset(0);
        }
        self.run = Some(log::start(root.to_owned(), request.clone()));
        self.shown = Some(request);
    }

    pub fn show_all(&mut self, all: bool) {
        if self.all != all {
            self.all = all;
            self.change();
        }
    }

    pub fn search(&mut self, text: String) {
        self.query = text.into();
        self.change();
        self.due = Some(Instant::now());
    }

    /// Collect commits. A hidden list stops, and goes on when it is back.
    fn poll(&mut self, root: &Path, visible: bool) -> bool {
        if !visible {
            if self.run.take().is_some() {
                self.fresh = None;
                self.refs = None;
            }
            return false;
        }
        let begin = self.run.is_none() && self.result.is_none();
        if self.due.map_or(begin, |due| Instant::now() >= due) {
            self.start(root);
            return true;
        }
        let Some(run) = &self.run else {
            return false;
        };
        run.want(self.wanted());
        let mut changed = false;
        // A burst of commits leaves time for keys in between.
        for _ in 0..8 {
            let Some(update) = self.run.as_ref().and_then(Stream::next) else {
                break;
            };
            changed = true;
            match update {
                Read::Some(Update::Refs(refs)) => self.refs = Some(refs),
                Read::Some(Update::Commits(more)) => match &mut self.fresh {
                    Some(fresh) => fresh.extend(more),
                    None => self.commits.extend(more),
                },
                Read::Done(result) => {
                    self.result = Some(result);
                    self.run = None;
                }
            }
        }
        let enough = self.commits.len().min(self.wanted());
        if let Some(fresh) = &self.fresh
            && (self.run.is_none() || fresh.len() >= enough)
        {
            self.replace();
        }
        changed
    }

    /// Show the newer list with the same commit selected.
    fn replace(&mut self) {
        let Some(fresh) = self.fresh.take() else {
            return;
        };
        let index = self.selected().and_then(|old| {
            let near = fresh.iter().position(|c| c.id == old.id);
            near.filter(|_| self.list.index > 0)
        });
        self.commits = fresh;
        self.list.index = index.unwrap_or(0);
    }
}

/// What a key on the page asks for beyond the page itself.
pub enum Reply {
    Handled,
    /// A command of the window may use it.
    Ignored,
    Open,
    Copy,
    Worktree,
}

impl History {
    pub fn key(&mut self, key: &KeyEvent, page: usize) -> Reply {
        if self.typing {
            return self.type_key(key);
        }
        let held = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if key.modifiers.intersects(held) && !hears(Place::History, key) {
            return Reply::Ignored;
        }
        if let Some(top) = self.message {
            let page = page.saturating_sub(1).max(1);
            let top = top.min(self.last_line.get());
            self.message = match key.code {
                Key::Up => Some(top.saturating_sub(1)),
                Key::Down => Some(top + 1),
                Key::PageUp => Some(top.saturating_sub(page)),
                Key::PageDown => Some(top + page),
                Key::Home => Some(0),
                Key::Esc => None,
                _ if keys::MESSAGE.pressed(key) => None,
                _ => return self.command(key),
            };
            return Reply::Handled;
        }
        if self.list.key(key, self.commits.len(), page) {
            return Reply::Handled;
        }
        self.command(key)
    }

    fn command(&mut self, key: &KeyEvent) -> Reply {
        match key.code {
            Key::Enter if self.selected().is_some() => return Reply::Open,
            _ if keys::COPY.pressed(key) => return Reply::Copy,
            // The key that adds a worktree elsewhere.
            _ if keys::WORKTREE.pressed(key) => return Reply::Worktree,
            _ if keys::MESSAGE.pressed(key) && self.selected().is_some() => {
                self.message = Some(0);
            }
            _ if keys::ALL.pressed(key) => self.show_all(!self.all),
            _ if keys::SEARCH.pressed(key) => self.focus(true),
            Key::Esc if !self.query.is_empty() => self.search(String::new()),
            _ => return Reply::Ignored,
        }
        Reply::Handled
    }

    pub fn focus(&mut self, typing: bool) {
        self.typing = typing;
        if typing {
            self.message = None;
            self.query.move_to_end();
        }
    }

    fn type_key(&mut self, key: &KeyEvent) -> Reply {
        match key.code {
            Key::Enter => {
                self.typing = false;
                if self.shown.as_ref() != Some(&self.request()) {
                    self.due = Some(Instant::now());
                }
                return Reply::Handled;
            }
            Key::Esc | Key::Down | Key::Tab => {
                self.typing = false;
                return Reply::Handled;
            }
            _ => {}
        }
        let old = self.query.clone();
        match self.query.key(key) {
            Ok(Edit::Ignored) => return Reply::Ignored,
            Ok(Edit::Changed) if self.query.len() > QUERY => self.query = old,
            Ok(Edit::Changed) if *self.query != *old => self.change(),
            _ => {}
        }
        Reply::Handled
    }

    fn paste(&mut self, text: &str) {
        let line = text.lines().find(|l| !l.is_empty()).unwrap_or_default();
        self.query.insert_clipped(line, QUERY);
        self.change();
    }
}

impl App {
    /// The history on the active tab.
    pub fn history(&self) -> Option<(&Path, &History)> {
        let w = self.trees.get(self.selected)?;
        let Some(Page::History(dir)) = w.page() else {
            return None;
        };
        Some((dir, w.histories.get(dir)?))
    }

    pub fn history_mut(&mut self) -> Option<&mut History> {
        let dir = self.history()?.0.to_owned();
        self.current_mut().histories.get_mut(&dir)
    }

    /// Keys for the history. None leaves the event to the window.
    pub fn history_input(&mut self, event: &Event) -> Option<Result<bool, String>> {
        if self.focus_right {
            return None;
        }
        let page = usize::from(self.layout.body.height / 2);
        let history = self.history_mut()?;
        let reply = match event {
            Event::Paste(text) if history.typing => {
                history.paste(text);
                Reply::Handled
            }
            Event::Key(key) => history.key(key, page),
            _ => return None,
        };
        use crate::app::HistoryAction::{Copy, Open, Worktree};
        let result = match reply {
            Reply::Ignored => return None,
            Reply::Handled => Ok(()),
            Reply::Open => Open.run(self),
            Reply::Copy => Copy.run(self),
            Reply::Worktree => Worktree.run(self),
        };
        if result.is_ok() {
            self.error = None;
        }
        Some(result.map(|()| true))
    }

    /// A history or a blame on screen has not got all it needs.
    pub fn reads_past(&self) -> bool {
        let Some(w) = self.trees.get(self.selected) else {
            return false;
        };
        crate::sync::panes(self).any(|(_, page)| match page {
            Page::History(dir) => w.histories.get(dir).is_some_and(History::running),
            Page::Blame(subject) => w.blame(subject).is_some_and(|b| b.running()),
            _ => false,
        })
    }

    pub fn poll_histories(&mut self) -> bool {
        let selected = self.selected;
        let shown: Vec<_> = if self.trees.is_empty() {
            vec![]
        } else {
            let dirs = crate::sync::panes(self).filter_map(|(_, page)| match page {
                Page::History(dir) => Some(dir.clone()),
                _ => None,
            });
            dirs.collect()
        };
        let mut changed = false;
        for (i, w) in self.trees.iter_mut().enumerate() {
            let (tabs, root) = (&w.tabs, w.files.root());
            w.histories.retain(|dir, _| {
                tabs.iter()
                    .any(|t| matches!(&t.page, Page::History(d) if d == dir))
            });
            for (dir, history) in &mut w.histories {
                let visible = i == selected && shown.contains(dir);
                changed |= history.poll(&root.join(dir), visible) && visible;
            }
        }
        changed
    }
}

/// Reads the message of the selected commit, and sees when a branch moved.
pub struct HistoryJob {
    root: PathBuf,
    dir: PathBuf,
    commit: Option<Box<str>>,
    refs: Option<u64>,
}

pub struct HistoryUpdate {
    root: PathBuf,
    dir: PathBuf,
    detail: Option<(Box<str>, Result<Detail, String>)>,
    moved: bool,
}

/// The first history on screen that needs a message, or else the first.
fn wanting(app: &App) -> Option<(&PathBuf, &History)> {
    let w = app.trees.get(app.selected)?;
    let shown = || {
        crate::sync::panes(app).filter_map(|(_, page)| match page {
            Page::History(dir) => Some((dir, w.histories.get(dir)?)),
            _ => None,
        })
    };
    let wants = |h: &History| h.selected().is_some() && h.detail().is_none();
    shown().find(|(_, h)| wants(h)).or_else(|| shown().next())
}

impl Job for HistoryJob {
    type Reply = HistoryUpdate;
    const PACE: Pace = Pace {
        least: Duration::from_secs(3),
        most: Duration::from_secs(12),
    };

    fn urgent(app: &App) -> bool {
        wanting(app).is_some_and(|(_, h)| h.selected().is_some() && h.detail().is_none())
    }

    fn visible(app: &App) -> Option<Self> {
        let (dir, history) = wanting(app)?;
        let commit = history.selected().filter(|_| history.detail().is_none());
        Some(Self {
            root: app.current().tree.root.clone(),
            dir: dir.clone(),
            commit: commit.map(|c| c.id.clone()),
            refs: history.refs,
        })
    }

    fn read(self) -> HistoryUpdate {
        let root = self.root.join(&self.dir);
        let detail = self.commit.map(|id| {
            let detail = log::detail(&root, &id);
            (id, detail)
        });
        // A list that has just begun has no state to compare with.
        let moved = detail.is_none() && self.refs.is_some_and(|refs| log::refs(&root) != refs);
        HistoryUpdate {
            root: self.root,
            dir: self.dir,
            detail,
            moved,
        }
    }

    fn apply(reply: HistoryUpdate, app: &mut App) -> bool {
        let mut trees = app.trees.iter_mut();
        let w = trees.find(|w| w.tree.root == reply.root);
        let Some(history) = w.and_then(|w| w.histories.get_mut(&reply.dir)) else {
            return false;
        };
        let changed = reply.detail.is_some() || reply.moved;
        if let Some(detail) = reply.detail {
            history.detail = Some(detail);
        }
        if reply.moved && history.due.is_none() {
            history.start(&reply.root.join(&reply.dir));
        }
        changed
    }
}

#[cfg(test)]
#[path = "history/tests.rs"]
mod tests;
