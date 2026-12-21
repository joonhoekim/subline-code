use crate::{
    changes::{self, Change},
    dock::{Dock, Edge},
    files::Files,
    projects::Tree,
    sessions::{Session, clean},
    tasks::Card,
};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Panel {
    #[default]
    Files,
    Agents,
    Changes,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    File(PathBuf),
    Task(i64),
    Terminal(u64),
    Diff(PathBuf),
    Conversation(Record),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub session: String,
    pub transcript: Option<String>,
    pub at: u64,
}

pub struct Tab {
    pub page: Page,
    pub top: usize,
}

pub struct Worktree {
    pub tree: Tree,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    pub dock: Option<Dock>,
    pub panel: Panel,
    pub files: Files,
    pub tasks: Vec<Card>,
    pub task_error: Option<String>,
    pub next_board: Option<Instant>,
    pub sessions: Vec<Session>,
    pub disconnected: std::collections::HashSet<u64>,
    pub history: Vec<Record>,
    pub agent: usize,
    pub changes: Vec<Change>,
    pub change: usize,
    pub git_error: Option<String>,
}

impl Worktree {
    pub fn new(tree: Tree) -> Self {
        Self {
            files: Files::new(&tree.root),
            tree,
            tabs: vec![],
            active: None,
            dock: None,
            panel: Panel::Files,
            tasks: vec![],
            task_error: None,
            next_board: None,
            sessions: vec![],
            disconnected: Default::default(),
            history: vec![],
            agent: 0,
            changes: vec![],
            change: 0,
            git_error: None,
        }
    }
    pub fn page(&self) -> Option<&Page> {
        self.active.map(|i| &self.tabs[i].page)
    }
    pub fn open(&mut self, page: Page) {
        if let Page::Terminal(id) = page {
            self.disconnected.remove(&id);
        }
        let index = self
            .tabs
            .iter()
            .position(|t| t.page == page)
            .unwrap_or_else(|| {
                self.tabs.push(Tab { page, top: 0 });
                self.tabs.len() - 1
            });
        self.select(index);
    }
    pub fn select(&mut self, index: usize) {
        let tree = self.dock.get_or_insert(Dock::Tab(index));
        if !tree.contains(index) {
            let old = self.active.unwrap_or_else(|| tree.first());
            tree.map(|n| if n == old { index } else { n });
        }
        self.active = Some(index);
    }
    pub fn place(&mut self, index: usize, target: usize, edge: Option<Edge>) -> Result<(), String> {
        let Some(tree) = self.dock.as_mut() else {
            return Ok(());
        };
        if !tree.contains(target) {
            return Ok(());
        }
        if let Some(edge) = edge {
            let mut target = target;
            if index == target {
                // Split the focused pane using an unopened neighbour for the other half.
                target = (1..self.tabs.len())
                    .map(|offset| (index + offset) % self.tabs.len())
                    .find(|&n| !tree.contains(n))
                    .ok_or("Open another tab to split this pane")?;
                tree.map(|n| if n == index { target } else { n });
            }
            let mut root = self.dock.take().unwrap().remove(index).unwrap();
            root.insert(target, index, edge);
            self.dock = Some(root);
        } else {
            tree.map(|n| {
                if n == target {
                    index
                } else if n == index {
                    target
                } else {
                    n
                }
            });
        }
        self.active = Some(index);
        Ok(())
    }
    pub fn reorder(&mut self, from: usize, to: usize) {
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        let remap = |n| {
            if n == from {
                to
            } else if n > from && n <= to {
                n - 1
            } else if n < from && n >= to {
                n + 1
            } else {
                n
            }
        };
        if let Some(root) = &mut self.dock {
            root.map(remap);
        }
        self.active = self.active.map(remap);
    }
    pub fn close(&mut self) {
        if let Some(index) = self.active {
            self.tabs.remove(index);
            self.dock = self.dock.take().and_then(|root| root.remove(index));
            if let Some(tree) = &mut self.dock {
                tree.map(|n| if n > index { n - 1 } else { n });
                self.active = Some(tree.first());
            } else {
                self.active = None;
                if let Some(last) = self.tabs.len().checked_sub(1) {
                    self.select(index.min(last));
                }
            }
        }
    }
    pub fn session(&self, id: u64) -> Option<&Session> {
        if self.disconnected.contains(&id) {
            return None;
        }
        self.sessions.iter().find(|s| s.id == id)
    }
    /// Only auto-select an unambiguous top-level conversation on first entry.
    pub fn lead(&self) -> Option<u64> {
        let mut roots = self
            .sessions
            .iter()
            .filter(|s| s.depth == 0 && !s.agents.is_empty());
        let first = roots.next()?;
        roots.next().is_none().then_some(first.id)
    }
    pub fn agent_page(&self, index: usize) -> Option<Page> {
        if let Some(task) = self.tasks.get(index) {
            return Some(Page::Task(task.id));
        }
        let index = index - self.tasks.len();
        if let Some(s) = self.sessions.get(index) {
            return Some(Page::Terminal(s.id));
        }
        self.history
            .get(index - self.sessions.len())
            .cloned()
            .map(Page::Conversation)
    }
    pub fn agent_count(&self) -> usize {
        self.tasks.len() + self.sessions.len() + self.history.len()
    }
    pub fn restore_agent(&mut self, selected: Option<Page>) {
        self.agent = (0..self.agent_count())
            .find(|&i| self.agent_page(i) == selected)
            .unwrap_or(self.agent.min(self.agent_count().saturating_sub(1)));
    }
    pub fn update_board(&mut self, result: Result<Vec<Card>, String>) -> bool {
        let cards = match result {
            Ok(cards) => cards,
            Err(e) => {
                let error = clean(&e);
                let changed = self.task_error.as_ref() != Some(&error);
                self.task_error = Some(error);
                return changed;
            }
        };
        let recovered = self.task_error.take().is_some();
        if self.tasks == cards {
            return recovered;
        }
        let selected = self.agent_page(self.agent);
        let first = self.tasks.is_empty() && self.agent == 0 && self.page() != selected.as_ref();
        self.tasks = cards;
        if !first {
            self.restore_agent(selected);
        }
        true
    }

    pub fn refresh_changes(&mut self) {
        let path = self.changes.get(self.change).map(|c| c.path.clone());
        self.git_error = None;
        self.changes = changes::list(&self.tree.root).unwrap_or_else(|e| {
            self.git_error = Some(clean(&e));
            vec![]
        });
        self.change = self
            .changes
            .iter()
            .position(|c| Some(&c.path) == path.as_ref())
            .unwrap_or(self.change.min(self.changes.len().saturating_sub(1)));
    }
    pub fn move_selection(&mut self, delta: i32) {
        let step = |index: usize, n: usize| {
            index
                .saturating_add_signed(delta as isize)
                .min(n.saturating_sub(1))
        };
        match self.panel {
            Panel::Files => self.files.navigate(delta),
            Panel::Changes => self.change = step(self.change, self.changes.len()),
            Panel::Agents => self.agent = step(self.agent, self.agent_count()),
        }
    }
}

// A session can have older conversations reported from other worktrees.
// Keep their metadata local to those roots and never run a reported resume command.
pub fn history(
    roots: &[PathBuf],
    sessions: &[Session],
    groups: &[Vec<Session>],
) -> Vec<Vec<Record>> {
    let mut result = vec![vec![]; roots.len()];
    for s in sessions {
        let live = groups
            .iter()
            .position(|group| group.iter().any(|v| v.id == s.id));
        for (n, a) in s.agents.iter().enumerate() {
            let owner = if let Some(path) = a.cwd.as_deref() {
                roots
                    .iter()
                    .enumerate()
                    .filter(|(_, root)| Path::new(path).starts_with(root))
                    .max_by_key(|(_, root)| root.components().count())
                    .map(|(i, _)| i)
            } else {
                live
            };
            if n == 0 && owner == live {
                continue;
            }
            if let Some(i) = owner {
                result[i].push(Record {
                    session: s.name.clone(),
                    transcript: a.transcript.as_deref().map(clean),
                    at: a.at_ms,
                });
            }
        }
    }
    for list in &mut result {
        list.sort_by_key(|a| std::cmp::Reverse(a.at));
    }
    result
}
