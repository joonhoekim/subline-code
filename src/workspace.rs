pub use crate::pages::{Page, Record};
use crate::{
    changes,
    dock::{Dock, Edge},
    files::{Files, Place, TextView, renamed},
    projects::Tree,
    sessions::Session,
    viewport::Viewport,
};
use std::path::{Path, PathBuf};

const RECENT: usize = 50;
/// Closed tabs that can come back.
const CLOSED: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Panel {
    #[default]
    Files,
    Agents,
    Changes,
}

pub struct Tab {
    /// Index of the visible tab in this pane, including for the visible tab itself.
    pub group: usize,
    pub view: Viewport,
    pub page: Page,
    pub top: usize,
    pub text_view: crate::files::TextView,
    /// Opened by a command and not seen yet. The next one takes its place.
    pub preview: bool,
    /// Where to go in the file when the tab is shown.
    pub goal: Option<Place>,
    /// Closing other tabs leaves it, and it is not closed by mistake.
    pub pinned: bool,
    /// What the user calls it.
    pub name: Option<String>,
}

/// How many panes the window shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Split {
    Shown,
    /// One, with room for another.
    Allowed,
    Hidden,
}

impl Tab {
    pub fn new(page: Page, group: usize) -> Self {
        Self {
            group,
            view: Default::default(),
            page,
            top: 0,
            text_view: Default::default(),
            preview: false,
            goal: None,
            pinned: false,
            name: None,
        }
    }
}

pub struct Worktree {
    pub tree: Tree,
    pub tabs: Vec<Tab>,
    pub active: Option<usize>,
    // An empty set means only the active tab. A range keeps its original anchor.
    pub marked: std::collections::BTreeSet<usize>,
    pub anchor: Option<usize>,
    pub dock: Option<Dock>,
    /// Tabs the user closed, the last one at the end, and for a terminal its
    /// process, since a number can come back.
    closed: Vec<(Tab, Option<String>)>,
    pub panel: Panel,
    pub tab_view: Viewport,
    pub overview: Viewport,
    pub agent_view: Viewport,
    pub change_view: Viewport,
    pub files: Files,
    /// Files shown in this window, the latest first.
    pub recent: Vec<PathBuf>,
    pub search: crate::search::Search,
    /// By checkout, for the tabs that are open.
    pub histories: std::collections::HashMap<PathBuf, crate::history::History>,
    pub blames: Vec<(crate::blame::Subject, crate::blame::Blame)>,
    pub sessions: Vec<Session>,
    // Retain the last verified birth key for saving, never for input routing.
    pub disconnected: std::collections::HashMap<u64, Option<String>>,
    pub restored: std::collections::HashMap<u64, String>,
    pub pending_layout: Option<crate::layout_store::Pending>,
    pub history: Vec<Record>,
    pub agent: usize,
    pub changes: changes::Report,
    pub folded_changes: std::collections::HashSet<PathBuf>,
    pub change_tree: bool,
    pub change_folds: std::collections::BTreeSet<changes::view::Fold>,
    pub change_filter: changes::filter::Filter,
    pub change_rows: std::cell::OnceCell<changes::view::Rows>,
    pub change_marks: std::cell::OnceCell<changes::marks::Marks>,
    pub change: usize,
    pub changes_requested: bool,
    /// The list has changed since its lines were counted.
    pub counts_requested: bool,
}

impl Worktree {
    /// Linked worktrees outside this folder do not belong in its combined diff.
    pub fn git_children(&self, trees: &[Self]) -> Option<Vec<PathBuf>> {
        (!self.tree.git).then(|| {
            trees
                .iter()
                .filter(|child| {
                    child.tree.git
                        && child.tree.folder.is_some()
                        && child.tree.root.parent() == Some(self.tree.root.as_path())
                })
                .filter_map(|child| child.tree.root.file_name().map(PathBuf::from))
                .collect()
        })
    }

    pub fn new(tree: Tree) -> Self {
        Self {
            files: Files::new(&tree.root),
            recent: vec![],
            search: Default::default(),
            histories: Default::default(),
            blames: Default::default(),
            tree,
            tabs: vec![],
            active: None,
            marked: Default::default(),
            anchor: None,
            dock: None,
            closed: vec![],
            panel: Panel::Files,
            tab_view: Default::default(),
            overview: Default::default(),
            agent_view: Default::default(),
            change_view: Default::default(),

            sessions: vec![],
            disconnected: Default::default(),
            restored: Default::default(),
            pending_layout: None,
            history: vec![],
            agent: 0,
            changes: Default::default(),
            folded_changes: Default::default(),
            change_tree: false,
            change_folds: Default::default(),
            change_filter: Default::default(),
            change_rows: Default::default(),
            change_marks: Default::default(),
            change: 0,
            changes_requested: false,
            counts_requested: false,
        }
    }
    pub fn page(&self) -> Option<&Page> {
        self.active.map(|i| &self.tabs[i].page)
    }
    pub fn open(&mut self, page: Page) {
        self.open_as(page, Default::default())
    }
    /// Show a page. `text_view` is the first view of a file in a new tab.
    pub fn open_as(&mut self, page: Page, text_view: crate::files::TextView) {
        if let Page::Terminal(id) = page {
            self.disconnected.remove(&id);
        }
        let index = self
            .tabs
            .iter()
            .position(|t| t.page == page)
            .unwrap_or_else(|| {
                let group = self
                    .active
                    .or_else(|| self.dock.as_ref().map(Dock::first))
                    .unwrap_or(0);
                self.tabs.push(Tab {
                    text_view,
                    ..Tab::new(page, group)
                });
                self.tabs.len() - 1
            });
        self.select(index);
    }

    /// Whether the tab is on screen while this worktree is.
    fn seen(&self, index: usize) -> bool {
        let shown = |dock: &Dock| dock.contains(index);
        self.active.is_some() && self.dock.as_ref().is_some_and(shown)
    }

    /// Add a page without showing it. It takes the tab of the one added before,
    /// unless the user has seen that.
    pub fn offer(&mut self, page: Page, text_view: TextView, goal: Option<Place>) {
        if let Some(index) = self.tabs.iter().position(|t| t.page == page) {
            // Leave the place of a page the user is reading.
            if !self.seen(index) {
                self.tabs[index].goal = goal;
            }
            return;
        }
        let new = |group| Tab {
            text_view,
            goal,
            preview: true,
            ..Tab::new(page, group)
        };
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.preview) {
            *tab = new(tab.group);
            return;
        }
        let index = self.tabs.len();
        let root = self.dock.get_or_insert(Dock::Tab(index));
        let group = match self.active {
            Some(active) => self.tabs[active].group,
            None => root.first(),
        };
        self.tabs.push(new(group));
    }

    /// Open a page beside the active one, which stays the active one. False
    /// when only one pane is shown and it cannot be split.
    pub fn beside(
        &mut self,
        page: Page,
        text_view: TextView,
        goal: Option<Place>,
        split: Split,
    ) -> bool {
        let (Some(active), Some(dock)) = (self.active, &self.dock) else {
            return false;
        };
        let mut panes = vec![];
        dock.visible(&mut panes);
        panes.retain(|&pane| pane != active);
        let old = self.tabs.iter().position(|t| t.page == page);
        let is = |pane: &usize, file| matches!(self.tabs[*pane].page, Page::File(_)) == file;
        let shell = |pane: &usize| matches!(self.tabs[*pane].page, Page::Terminal(_));
        // Files go where files are. A terminal is never covered by one.
        let target = panes.iter().find(|&&pane| Some(pane) == old);
        let target = target.or_else(|| panes.iter().find(|pane| is(pane, true)));
        let target = target.or_else(|| panes.iter().find(|pane| !shell(pane)));
        let (target, edge) = match (split, target) {
            (Split::Hidden, _) => return false,
            (Split::Shown, None) => return false,
            // Panes that do not fit are not shown either.
            (Split::Allowed, _) if !panes.is_empty() => return false,
            (Split::Allowed, _) => (active, Some(Edge::Right)),
            (Split::Shown, Some(&target)) => (target, None),
        };
        let index = old.unwrap_or(self.tabs.len());
        if old.is_none() {
            self.tabs.push(Tab {
                text_view,
                ..Tab::new(page, self.tabs[active].group)
            });
        }
        self.tabs[index].goal = goal;
        if self.place(index, target, edge).is_err() {
            return false;
        }
        self.select(active);
        true
    }

    pub fn group_tabs(&self, index: usize) -> Vec<usize> {
        let group = self.tabs[index].group;
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| (t.group == group).then_some(i))
            .collect()
    }

    pub fn neighbour(&self, index: usize, delta: i32, wrap: bool) -> Option<usize> {
        let tabs = self.group_tabs(index);
        let pos = tabs.iter().position(|&i| i == index)? as i32 + delta;
        let next = if wrap {
            pos.rem_euclid(tabs.len() as i32)
        } else {
            pos
        };
        tabs.get(next as usize).copied()
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
        self.anchor = None;
    }
    pub fn mark(&mut self, index: usize, range: bool) {
        let group = self.tabs[index].group;
        if self.active.is_none_or(|i| self.tabs[i].group != group) {
            self.clear_marks();
        }
        let current = group;
        let anchor = self.anchor.unwrap_or(current);
        let mut marked = std::mem::take(&mut self.marked);
        let mut focus = index;
        if range {
            marked = (anchor.min(index)..=anchor.max(index))
                .filter(|&i| self.tabs[i].group == group)
                .collect();
        } else {
            marked.insert(current);
            if !marked.insert(index) && marked.len() > 1 {
                marked.remove(&index);
                focus = if current != index {
                    current
                } else {
                    *marked.first().unwrap()
                };
            }
        }
        self.select(focus);
        if marked.len() > 1 {
            self.marked = marked;
            self.anchor = Some(if range { anchor } else { focus });
        }
    }

    // A leaf is identified by its visible tab. Switch all its siblings together.
    fn show_in_group(&mut self, group: usize, index: usize) {
        if group != index {
            for tab in &mut self.tabs {
                if tab.group == group {
                    tab.group = index;
                }
            }
            if let Some(tree) = &mut self.dock {
                tree.map(|n| if n == group { index } else { n });
            }
        }
        self.tabs[index].view.follow();
        self.tabs[index].preview = false;
    }

    pub fn select(&mut self, index: usize) {
        self.clear_marks();
        self.tab_view.follow();
        self.dock.get_or_insert(Dock::Tab(index));
        self.show_in_group(self.tabs[index].group, index);
        self.active = Some(index);
        if let Page::File(path) = &self.tabs[index].page {
            let path = path.clone();
            self.recent.retain(|p| *p != path);
            self.recent.insert(0, path);
            self.recent.truncate(RECENT);
        }
    }

    // Keep the pane until its last tab leaves. Prefer the next tab, then the previous.
    fn take_from_group(&mut self, index: usize) {
        if self.tabs[index].group != index {
            return;
        }
        let next = self
            .neighbour(index, 1, false)
            .or_else(|| self.neighbour(index, -1, false));
        if let Some(next) = next {
            self.show_in_group(index, next);
        } else {
            self.dock = self.dock.take().and_then(|root| root.remove(index));
        }
        if self.active == Some(index) {
            self.active = next.or_else(|| self.dock.as_ref().map(Dock::first));
        }
    }

    pub fn place(&mut self, index: usize, target: usize, edge: Option<Edge>) -> Result<(), String> {
        if !self.dock.as_ref().is_some_and(|tree| tree.contains(target)) {
            return Ok(());
        }
        if let Some(edge) = edge {
            let target = if index == target {
                self.neighbour(index, 1, false)
                    .or_else(|| self.neighbour(index, -1, false))
                    .ok_or("Open another tab in this pane to split it")?
            } else {
                target
            };
            self.take_from_group(index);
            self.dock.as_mut().unwrap().insert(target, index, edge);
            self.tabs[index].group = index;
        } else if self.tabs[index].group != target {
            self.take_from_group(index);
            self.tabs[index].group = target;
        }
        self.select(index);
        Ok(())
    }

    pub fn unsplit(&mut self) {
        if let Some(index) = self.active {
            for tab in &mut self.tabs {
                tab.group = index;
            }
            self.dock = Some(Dock::Tab(index));
            self.select(index);
        }
    }

    fn remap(&mut self, remap: impl Fn(usize) -> usize + Copy) {
        for tab in &mut self.tabs {
            tab.group = remap(tab.group);
        }
        if let Some(root) = &mut self.dock {
            root.map(remap);
        }
        self.active = self.active.map(remap);
        self.marked = self.marked.iter().copied().map(remap).collect();
        self.anchor = self.anchor.map(remap);
    }

    pub fn reorder(&mut self, from: usize, to: usize) {
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.remap(|n| {
            if n == from {
                to
            } else if n > from && n <= to {
                n - 1
            } else if n < from && n >= to {
                n + 1
            } else {
                n
            }
        });
    }

    pub fn close_at(&mut self, index: usize) {
        self.take_out(index);
    }

    /// Close a tab for the user, who can have it back.
    pub fn put_away(&mut self, index: usize) {
        let process = match self.tabs[index].page {
            Page::Terminal(id) => self.session(id).and_then(|s| s.identity.clone()),
            _ => None,
        };
        let tab = self.take_out(index);
        if self.closed.len() == CLOSED {
            self.closed.remove(0);
        }
        self.closed.push((tab, process));
    }

    fn take_out(&mut self, index: usize) -> Tab {
        self.clear_marks();
        self.tab_view.follow();
        self.take_from_group(index);
        let tab = self.tabs.remove(index);
        if let Page::Terminal(id) = tab.page {
            self.disconnected.remove(&id);
            self.restored.remove(&id);
        }
        self.remap(|n| if n > index { n - 1 } else { n });
        tab
    }

    /// Whether a closed tab still has something to show. A session that ended
    /// cannot come back, and one that is open again needs no second tab.
    fn can_reopen(&self, (tab, process): &(Tab, Option<String>)) -> bool {
        let open = self.tabs.iter().any(|t| t.page == tab.page);
        let there = match tab.page {
            Page::Terminal(id) => self
                .session(id)
                .is_some_and(|s| process.is_none() || s.identity == *process),
            _ => true,
        };
        !open && there
    }

    pub fn has_closed(&self) -> bool {
        self.closed.iter().any(|tab| self.can_reopen(tab))
    }

    /// Open the tab that was closed last, where the user was in it.
    pub fn reopen(&mut self) -> bool {
        while let Some(closed) = self.closed.pop() {
            if self.can_reopen(&closed) {
                let (tab, _) = closed;
                self.open_as(tab.page, tab.text_view);
                let new = self.tabs.last_mut().expect("a new tab is the last");
                (new.top, new.name) = (tab.top, tab.name);
                return true;
            }
        }
        false
    }

    /// The name on a tab: the user's own or that of its page.
    pub fn tab_title(&self, index: usize) -> String {
        let tab = &self.tabs[index];
        match (&tab.name, &tab.page) {
            // The mark of a terminal also tells what its program does.
            (Some(name), Page::Terminal(_)) => format!("> {name}"),
            (Some(name), _) => name.clone(),
            (None, page) => page.title(self),
        }
    }

    pub fn title_of(&self, page: &Page) -> String {
        let index = self.tabs.iter().position(|t| t.page == *page);
        index.map_or_else(|| page.title(self), |i| self.tab_title(i))
    }
    pub fn session(&self, id: u64) -> Option<&Session> {
        if self.disconnected.contains_key(&id) {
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
        if let Some(s) = self.sessions.get(index) {
            return Some(Page::Terminal(s.id));
        }
        self.history
            .get(index - self.sessions.len())
            .cloned()
            .map(Page::Conversation)
    }
    pub fn agent_count(&self) -> usize {
        self.sessions.len() + self.history.len()
    }
    pub fn restore_agent(&mut self, selected: Option<Page>) {
        self.agent = (0..self.agent_count())
            .find(|&i| self.agent_page(i) == selected)
            .unwrap_or(self.agent.min(self.agent_count().saturating_sub(1)));
    }
    pub fn refresh_changes(&mut self) {
        // A folder can have many checkouts. Let the Git worker scan them.
        if self.tree.git {
            self.set_changes(changes::scan(&self.tree.root, None));
        } else {
            self.changes_requested = true;
        }
    }
    pub fn set_changes(&mut self, mut report: changes::Report) -> bool {
        // The old numbers stay until the files are counted again.
        report.take_counts(&self.changes);
        let requested = std::mem::take(&mut self.changes_requested);
        if self.changes == report {
            return requested;
        }
        // Follow the selected path. When it left the list, go on with the
        // nearest one that is still there.
        let new: std::collections::HashMap<_, _> = (report.items.iter().enumerate())
            .map(|(i, c)| (&c.key, i))
            .collect();
        let (before, after) = self
            .changes
            .items
            .split_at(self.change.min(self.changes.items.len()));
        self.change = (after.iter().chain(before.iter().rev()))
            .find_map(|c| new.get(&c.key).copied())
            .unwrap_or(self.change.min(report.items.len().saturating_sub(1)));
        self.change_rows.take();
        self.change_marks.take();
        self.changes = report;
        self.counts_requested = true;
        self.select_shown();
        true
    }
    /// Tabs follow a file or a folder that was renamed. True when one did.
    pub fn moved(&mut self, from: &Path, to: &Path) -> bool {
        // The new name was free, so a tab that has it shows a file that is gone.
        self.removed(to);
        self.files.moved(from, to);
        for path in &mut self.recent {
            if let Some(new) = renamed(path, from, to) {
                *path = new;
            }
        }
        let mut changed = false;
        for tab in &mut self.tabs {
            if let Page::File(path) = &mut tab.page
                && let Some(new) = renamed(path, from, to)
            {
                *path = new;
                changed = true;
            }
        }
        changed
    }

    /// Close the tabs of a file or a folder that was deleted.
    pub fn removed(&mut self, path: &Path) -> bool {
        self.recent.retain(|p| !p.starts_with(path));
        let count = self.tabs.len();
        for i in (0..count).rev() {
            if matches!(&self.tabs[i].page, Page::File(p) if p.starts_with(path)) {
                self.close_at(i);
            }
        }
        self.tabs.len() < count
    }

    pub fn marks(&self) -> &changes::marks::Marks {
        let marks = || changes::marks::Marks::new(&self.changes.items);
        self.change_marks.get_or_init(marks)
    }

    pub fn panel_view(&mut self) -> &mut Viewport {
        match self.panel {
            Panel::Files => &mut self.files.tree_view,
            Panel::Changes => &mut self.change_view,
            Panel::Agents => &mut self.agent_view,
        }
    }

    pub fn move_selection(&mut self, delta: i32) {
        self.panel_view().follow();
        let step = |index: usize, n: usize| {
            index
                .saturating_add_signed(delta as isize)
                .min(n.saturating_sub(1))
        };
        match self.panel {
            Panel::Files => self.files.navigate(delta),
            Panel::Changes => self.move_change(delta),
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
                    transcript: a.transcript.clone(),
                    resume: a.resume.clone(),
                    cwd: a.cwd.clone(),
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

#[cfg(test)]
mod tests;
