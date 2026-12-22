//! Which worktrees Workspace shows and in what order. The order is worked out
//! now and then and kept in between, so that no row moves while the user
//! points at the list or types.
use crate::{
    App,
    app::worktrees::linked,
    labels::Edit,
    projects::Tree,
    registry,
    sessions::{Session, clean},
    settings::{Kind, Setting},
    ui::label,
    widgets::TextField,
};
use crossterm::event::{Event, MouseEventKind};
use ratatui::layout::Position;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use subline_terminal_proto::activity::State;

/// The order changes only when nobody has typed or clicked for so long.
const QUIET: Duration = Duration::from_secs(2);
/// Looking at hundreds of worktrees on every pass of the loop adds up.
const PAUSE: Duration = Duration::from_secs(1);
/// A pointer that rests for so long was left there, perhaps with another
/// window in front. Nothing tells when it leaves the window.
const RESTS: Duration = Duration::from_secs(60);
/// Somebody who did something a moment ago sees what is on screen.
const THERE: Duration = Duration::from_secs(10);
pub const FILTER: usize = 256;

pub const SORT: Setting = Setting {
    key: "worktree_order",
    name: "Worktree order",
    description: "Your own order, by name, what you used last, or what needs you first. Rows stay in place while you point at them or type.",
    kind: Kind::Choice {
        values: &["own", "name", "used", "need"],
        labels: &["Own", "Name", "Used", "Need"],
    },
    default: 0,
};
pub const GROUP: Setting = Setting {
    key: "worktree_groups",
    name: "Worktree groups",
    description: "Group the worktrees in Workspace by project, or by what their agents do.",
    kind: Kind::Choice {
        values: &["project", "state"],
        labels: &["Project", "State"],
    },
    default: 0,
};
pub const SHOWN: Setting = Setting {
    key: "worktrees_shown",
    name: "Worktrees shown",
    description: "Leave out merged worktrees, or all without a session or news. A line below the list counts them.",
    kind: Kind::Choice {
        values: &["all", "unmerged", "active"],
        labels: &["All", "Unmerged", "Active"],
    },
    default: 0,
};
pub const DETAILS: Setting = Setting {
    key: "worktree_details",
    name: "Worktree details",
    description: "A second line in Workspace: the branch of a named worktree, commits to push ↑ and pull ↓, changed files ±, ports and your note.",
    kind: Kind::Switch,
    default: 0,
};
/// What the menu above the list offers.
pub const SETTINGS: [&Setting; 4] = [&SORT, &GROUP, &SHOWN, &DETAILS];

/// What a worktree wants from the user, the most urgent first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Need {
    /// An agent waits for an answer or stopped on an error.
    You,
    /// An agent finished, and nobody has looked yet.
    New,
    Working,
    Quiet,
}

impl Need {
    pub fn name(self) -> &'static str {
        match self {
            Self::You => "Needs you",
            Self::New => "New results",
            Self::Working => "Working",
            Self::Quiet => "Quiet",
        }
    }
}

/// What a session asks of the user by itself. A shell asks nothing, and
/// neither does what runs below an agent.
fn need(session: &Session) -> Need {
    match session.activity.state {
        Some(State::Waiting | State::Error) => Need::You,
        Some(State::Done) => Need::New,
        Some(State::Working | State::Monitoring) => Need::Working,
        Some(State::Idle) | None => Need::Quiet,
    }
}

/// A worktree at its place in the list.
#[derive(Clone, Debug, PartialEq)]
struct Placed {
    root: PathBuf,
    need: Need,
    shown: bool,
}

/// Everything the order depends on besides the worktrees themselves.
type Choice = [usize; SETTINGS.len()];

#[derive(Default)]
pub struct Listing {
    placed: Vec<Placed>,
    choice: Choice,
    /// Something the user did changes the list at once.
    due: bool,
    /// When the order was last worked out.
    made: Option<Instant>,
    /// Where the pointer is.
    pointer: Option<(Position, Instant)>,
    touched: Option<Instant>,
    pub filter: TextField,
    /// The field is there, above the list.
    pub open: bool,
    /// The field has the keyboard.
    pub typing: bool,
    /// Finished sessions the user has looked at.
    seen: HashSet<u64>,
    /// Worktrees the user chose to do something with all of them.
    pub marked: HashSet<PathBuf>,
    anchor: Option<PathBuf>,
    /// The row that Enter opens while the filter is typed.
    pub at: usize,
}

/// A row of the list for the worktree at an index of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub index: usize,
    pub need: Need,
}

impl Listing {
    /// Every event of the window goes through here.
    pub fn input(&mut self, e: &Event) {
        if let Event::Mouse(m) = e {
            self.pointer = Some((Position::new(m.column, m.row), Instant::now()));
        }
        if !matches!(e, Event::Mouse(m) if m.kind == MouseEventKind::Moved) {
            self.touched = Some(Instant::now());
        }
    }

    /// Whether somebody was at the window just now.
    pub fn is_watched(&self) -> bool {
        self.touched.is_some_and(|t| t.elapsed() < RESTS)
    }

    pub fn unfilter(&mut self) {
        (self.open, self.typing) = (false, false);
        self.filter = TextField::default();
        self.at = 0;
    }

    pub fn clear_marks(&mut self) {
        self.marked.clear();
        self.anchor = None;
    }

    pub fn refresh(&mut self) {
        self.due = true;
    }

    fn words(&self) -> Vec<String> {
        let text = if self.open { &*self.filter } else { "" };
        text.split_whitespace().map(str::to_lowercase).collect()
    }

    pub fn filters(&self) -> bool {
        self.open && !self.filter.trim().is_empty()
    }
}

/// Smaller comes first.
type Rank = (u64, u64, String, usize);

impl App {
    pub fn need(&self, index: usize) -> Need {
        let sessions = self.trees[index].sessions.iter();
        let agents = sessions.filter(|s| s.agent_program.is_some() || s.activity.own.is_some());
        let seen = |s: &Session| self.listing.seen.contains(&s.id);
        let needs = agents.map(|s| if seen(s) { Need::Quiet } else { need(s) });
        let mut need = needs.min().unwrap_or(Need::Quiet);
        if self.labels.unread(&self.trees[index].tree.root) {
            need = need.min(Need::New);
        }
        if !self.waiting_at(index).is_empty() {
            need = Need::You;
        }
        need
    }

    fn choice(&self) -> Choice {
        SETTINGS.map(|s| self.preferences.choice(s))
    }

    /// Whether the user decides where rows are.
    pub fn own_order(&self) -> bool {
        self.preferences.choice(&SORT) == 0 && !self.grouped_by_state()
    }

    pub fn grouped_by_state(&self) -> bool {
        self.preferences.choice(&GROUP) == 1
    }

    /// Whether the settings leave a worktree in the list.
    fn stays(&self, index: usize, need: Need) -> bool {
        let w = &self.trees[index];
        match self.preferences.choice(&SHOWN) {
            _ if need != Need::Quiet || !w.sessions.is_empty() => true,
            1 => !linked(&w.tree) || !self.is_merged(index),
            2 => false,
            _ => true,
        }
    }

    /// A result on screen is seen. The daemon keeps it as finished until the
    /// session is used again.
    pub fn note_looked(&mut self) {
        let result = |s: &Session| matches!(s.activity.own, Some(State::Done | State::Error));
        let there = self.listing.touched.is_some_and(|t| t.elapsed() < THERE);
        if (self.attached || there)
            && let Some(id) = self.terminal()
            && self.current().session(id).is_some_and(result)
        {
            self.listing.seen.insert(id);
        }
        if !self.listing.seen.is_empty() {
            let news: HashSet<_> = self
                .reports
                .iter()
                .filter(|s| result(s))
                .map(|s| s.id)
                .collect();
            self.listing.seen.retain(|id| news.contains(id));
        }
    }

    /// Mark a worktree by hand, or take all its results as seen.
    pub fn set_unread(&mut self, index: usize, unread: bool) {
        let root = self.roots[index].clone();
        if self.labels.unread(&root) != unread {
            self.labels.edit(&root, Edit::Unread(unread));
        }
        if !unread {
            let sessions = self.trees[index].sessions.iter();
            let result = |s: &&Session| s.activity.own == Some(State::Done);
            self.listing
                .seen
                .extend(sessions.filter(result).map(|s| s.id));
        }
    }

    /// The branch in words that say what is to do, for the line below a name.
    pub fn worktree_details(&self, index: usize) -> String {
        let w = &self.trees[index];
        let root = &w.tree.root;
        let mut parts = vec![];
        if self.labels.name(root).is_some() {
            parts.push(clean(&w.tree.branch));
        }
        if let Some(facts) = self.facts.of(root) {
            let numbers = [
                ("↑", facts.ahead as usize),
                ("↓", facts.behind as usize),
                ("±", facts.changes),
            ];
            let numbers = numbers.into_iter().filter(|(_, n)| *n > 0);
            let numbers: Vec<_> = numbers.map(|(mark, n)| format!("{mark}{n}")).collect();
            let merged = linked(&w.tree) && self.is_merged(index);
            if merged {
                parts.push("merged".into());
            }
            if !numbers.is_empty() {
                parts.push(numbers.join(" "));
            } else if !merged {
                parts.push("clean".into());
            }
        }
        let mut ports: Vec<_> = w.sessions.iter().flat_map(|s| &s.ports).collect();
        ports.sort_unstable();
        ports.dedup();
        parts.extend(ports.into_iter().take(2).map(|port| format!(":{port}")));
        parts.extend(self.labels.note(root).map(clean));
        parts.retain(|part| !part.is_empty());
        parts.join("  ")
    }

    fn in_order(&self) -> Vec<Placed> {
        let [sort, group, ..] = self.choice();
        let needs: Vec<_> = (0..self.trees.len()).map(|i| self.need(i)).collect();
        let key = |i: usize| -> Rank {
            let root = &self.trees[i].tree.root;
            let used = u64::MAX - self.labels.used(root);
            match sort {
                0 => {
                    let order = self.labels.of(root).and_then(|label| label.order);
                    (order.map_or(u64::MAX, u64::from), 0, String::new(), i)
                }
                1 => (0, 0, self.worktree_name(i).to_lowercase(), i),
                2 => (used, 0, String::new(), i),
                _ => (needs[i] as u64, used, String::new(), i),
            }
        };
        // A project stands where its first worktree would.
        let mut projects = HashMap::<&Path, Rank>::new();
        let mut tops = HashMap::<&Path, Rank>::new();
        let top = |i: usize| {
            let tree = &self.trees[i].tree;
            tree.folder.as_deref().unwrap_or(&tree.project)
        };
        for (i, w) in self.trees.iter().enumerate() {
            let project = &*w.tree.project;
            let whole = |path: &Path| match sort {
                0 => (0, 0, String::new(), i),
                1 => (0, 0, label(path).to_lowercase(), i),
                _ => key(i),
            };
            for (map, path) in [(&mut projects, project), (&mut tops, top(i))] {
                let new = whole(path);
                let old = map.entry(path).or_insert_with(|| new.clone());
                *old = new.min(old.clone());
            }
        }
        let mut order: Vec<_> = (0..self.trees.len()).collect();
        if group == 1 {
            order.sort_by_cached_key(|&i| {
                let project = projects[&*self.trees[i].tree.project].clone();
                let own = sort == 0;
                (needs[i], own.then_some(project), key(i))
            });
        } else {
            order.sort_by_cached_key(|&i| {
                let tree = &self.trees[i].tree;
                (
                    tops[top(i)].clone(),
                    tree.folder.is_some(),
                    projects[&*tree.project].clone(),
                    // The main checkout is where one starts.
                    sort != 0 && linked(tree),
                    key(i),
                )
            });
        }
        let placed = |i: usize| Placed {
            root: self.trees[i].tree.root.clone(),
            need: needs[i],
            shown: self.stays(i, needs[i]),
        };
        order.into_iter().map(placed).collect()
    }

    /// Whether the user is somewhere else than at the list.
    fn may_move_rows(&self) -> bool {
        let listing = &self.listing;
        let pointing = listing
            .pointer
            .is_some_and(|(p, at)| self.layout.left.contains(p) && at.elapsed() < RESTS);
        !pointing
            && !listing.typing
            && !self.overlay.is_open()
            && self.drag.is_none()
            && listing.touched.is_none_or(|t| t.elapsed() >= QUIET)
    }

    /// Put the rows in order, unless that would move them under the user.
    pub fn poll_listing(&mut self) -> bool {
        let choice = self.choice();
        let asked = self.listing.due || self.listing.choice != choice;
        let recent = self.listing.made.is_some_and(|at| at.elapsed() < PAUSE);
        if !asked && (recent || !self.may_move_rows()) {
            return false;
        }
        self.listing.made = Some(Instant::now());
        self.listing.due = false;
        self.listing.choice = choice;
        let placed = self.in_order();
        let changed = placed != self.listing.placed;
        self.listing.placed = placed;
        changed
    }

    /// Every worktree in the order of the list, also those left out.
    fn placed(&self) -> Vec<(Row, bool)> {
        let row = |index, need| Row { index, need };
        let at: HashMap<_, _> = self.roots.iter().enumerate().map(|(i, r)| (r, i)).collect();
        let mut seen = HashSet::new();
        let mut rows = vec![];
        for placed in &self.listing.placed {
            if let Some(&i) = at.get(&placed.root) {
                seen.insert(i);
                rows.push((row(i, placed.need), placed.shown));
            }
        }
        let by_state = self.grouped_by_state();
        for i in (0..self.trees.len()).filter(|i| !seen.contains(i)) {
            // One that came meanwhile goes below the others of its group.
            let tree = &self.trees[i].tree;
            let need = self.need(i);
            let beside = rows.iter().rposition(|(r, _)| {
                let other = &self.trees[r.index].tree;
                if by_state {
                    r.need <= need
                } else {
                    other.project == tree.project
                        || tree.folder.is_some()
                            && (other.folder == tree.folder
                                || other.folder.is_none()
                                    && Some(&other.project) == tree.folder.as_ref())
                }
            });
            let place = match beside {
                Some(place) => place + 1,
                None if by_state => 0,
                None => rows.len(),
            };
            rows.insert(place, (row(i, need), true));
        }
        rows
    }

    /// Whether a typed filter finds a worktree.
    fn matches(&self, index: usize, words: &[String]) -> bool {
        let tree = &self.trees[index].tree;
        let note = self.labels.note(&tree.root).unwrap_or_default();
        let text = [
            &self.worktree_name(index),
            &tree.branch,
            &label(&tree.project),
            note,
        ];
        let text = text.join("\n").to_lowercase();
        words.iter().all(|word| text.contains(word))
    }

    /// The worktrees of the list from top to bottom, and how many are left out.
    pub fn listed(&self) -> (Vec<Row>, usize) {
        let words = self.listing.words();
        let all = self.placed();
        let count = all.len();
        let rows: Vec<_> = all
            .into_iter()
            .filter(|(row, shown)| {
                if words.is_empty() {
                    // The user is there, whatever the settings say.
                    *shown || row.index == self.selected
                } else {
                    self.matches(row.index, &words)
                }
            })
            .map(|(row, _)| row)
            .collect();
        let hidden = if words.is_empty() {
            count - rows.len()
        } else {
            0
        };
        (rows, hidden)
    }

    /// Every worktree from top to bottom, also those left out.
    pub fn listed_all(&self) -> Vec<usize> {
        self.placed()
            .into_iter()
            .map(|(row, _)| row.index)
            .collect()
    }

    /// The worktrees the user chose, from top to bottom.
    pub fn marked(&self) -> Vec<usize> {
        let marked = |i: &usize| self.listing.marked.contains(&self.roots[*i]);
        self.listed_all().into_iter().filter(marked).collect()
    }

    /// Choose a worktree together with others. A range starts at the one that
    /// was chosen before.
    pub fn mark_worktree(&mut self, index: usize, range: bool) {
        let root = self.roots[index].clone();
        let rows: Vec<_> = self.listed().0.iter().map(|r| r.index).collect();
        let at = |i: usize| rows.iter().position(|r| *r == i);
        let anchor = self.listing.anchor.as_ref();
        let anchor = anchor.and_then(|a| self.roots.iter().position(|r| r == a));
        let anchor = anchor.unwrap_or(self.selected);
        if range && let (Some(from), Some(to)) = (at(anchor), at(index)) {
            let rows = &rows[from.min(to)..=from.max(to)];
            self.listing.marked = rows.iter().map(|i| self.roots[*i].clone()).collect();
            self.listing.anchor = Some(self.roots[anchor].clone());
            return;
        }
        if !self.listing.marked.remove(&root) {
            self.listing.marked.insert(root.clone());
        }
        self.listing.anchor = Some(root);
    }

    /// Put a worktree or a whole project where another one is.
    pub fn move_row(&mut self, from: usize, to: usize, project: bool) -> Result<(), String> {
        if !self.own_order() {
            return Err("To move rows, choose your own order and groups by project in ≡".into());
        }
        if project {
            return self.move_project(from, to);
        }
        let project = self.trees[from].tree.project.clone();
        if self.trees[to].tree.project != project {
            return Err("A worktree stays below its project".into());
        }
        let all = self.listed_all().into_iter();
        let mut rows: Vec<_> = all
            .filter(|i| self.trees[*i].tree.project == project)
            .collect();
        shift(&mut rows, &from, &to);
        for (order, i) in rows.into_iter().enumerate() {
            let root = self.roots[i].clone();
            if self.labels.of(&root).and_then(|label| label.order) != Some(order as u32) {
                self.labels.edit(&root, Edit::Order(order as u32));
            }
        }
        self.listing.refresh();
        Ok(())
    }

    fn move_project(&mut self, from: usize, to: usize) -> Result<(), String> {
        let top = |tree: &Tree| tree.folder.clone().unwrap_or(tree.project.clone());
        let inside = self.trees[from].tree.folder.is_some();
        let [from, to] = [from, to].map(|i| top(&self.trees[i].tree));
        if from == to {
            if !inside {
                return Ok(());
            }
            return Err("Projects of a folder stay below it, in the order of their names".into());
        }
        let paths = if self.shared {
            registry::place(&from, &to).map_err(|e| clean(&e.to_string()))?
        } else {
            let mut paths = self.paths.clone();
            shift(&mut paths, &from, &to);
            paths
        };
        let mut trees: Vec<_> = self.trees.iter().map(|w| w.tree.clone()).collect();
        let at = |tree: &Tree| paths.iter().position(|p| *p == top(tree));
        trees.sort_by_key(|tree| at(tree).unwrap_or(usize::MAX));
        self.listing.refresh();
        self.replace_catalog(paths, trees)
    }

    /// The worktree or project beside one in the list, to move past it.
    pub fn beside_row(&self, index: usize, delta: i32, project: bool) -> Option<usize> {
        let tree = &self.trees[index].tree;
        let key = |i: usize| {
            let tree = &self.trees[i].tree;
            if project {
                tree.folder.as_ref().unwrap_or(&tree.project)
            } else {
                &tree.root
            }
        };
        let mut rows = self.listed_all();
        rows.retain(|i| project || self.trees[*i].tree.project == tree.project);
        rows.dedup_by_key(|i| key(*i));
        let at = rows.iter().position(|i| key(*i) == key(index))?;
        rows.get(at.checked_add_signed(delta as isize)?).copied()
    }

    /// The worktree some rows from the selected one. `wrap` goes on at the
    /// other end of the list.
    pub fn neighbour(&self, delta: i32, wrap: bool) -> Option<usize> {
        let (rows, _) = self.listed();
        let last = rows.len().checked_sub(1)? as i32;
        let at = rows.iter().position(|r| r.index == self.selected);
        let next = match at {
            Some(at) if wrap => (at as i32 + delta).rem_euclid(last + 1),
            Some(at) => (at as i32 + delta).clamp(0, last),
            None => 0,
        };
        Some(rows[next as usize].index)
    }
}

/// Put `from` where `to` is.
pub fn shift<T: PartialEq>(list: &mut Vec<T>, from: &T, to: &T) {
    let at = |item: &T| list.iter().position(|i| i == item);
    if let (Some(from), Some(to)) = (at(from), at(to)) {
        let item = list.remove(from);
        list.insert(to, item);
    }
}

#[cfg(test)]
mod tests;
