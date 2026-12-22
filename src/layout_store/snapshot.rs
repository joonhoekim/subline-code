//! Only view coordinates and resource identifiers cross the persistence boundary.
use crate::{
    App, Panel, Worktree, changes, dock::Dock, pages::Saved, sessions::Session, workspace::Tab,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io,
    path::PathBuf,
};

const VERSION: u8 = 1;

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Layout {
    version: u8,
    selected: Option<PathBuf>,
    widths: [Option<u16>; 2],
    wide: bool,
    focus_right: bool,
    collapsed: BTreeSet<PathBuf>,
    trees: Vec<Tree>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tree {
    root: PathBuf,
    panel: Panel,
    show_activity: bool,
    folded_changes: BTreeSet<PathBuf>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    change_tree: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    change_folds: BTreeSet<changes::view::Fold>,
    view: View,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct View {
    tabs: Vec<Option<SavedTab>>,
    active: Option<usize>,
    dock: Option<Dock>,
    // The visible tab of each pane is also its group identifier.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<usize>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTab {
    page: Saved,
    top: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_view: Option<crate::files::TextView>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

impl View {
    fn capture(w: &Worktree) -> Self {
        Self {
            tabs: w
                .tabs
                .iter()
                .map(|t| {
                    let page = t.page.save(w)?;
                    Some(SavedTab {
                        page,
                        top: t.top,
                        text_view: (t.text_view != Default::default()).then_some(t.text_view),
                        pinned: t.pinned,
                        name: t.name.clone(),
                    })
                })
                .collect(),
            active: w.active,
            dock: w.dock.clone(),
            groups: if matches!(w.dock, Some(Dock::Split { .. })) {
                w.tabs.iter().map(|t| t.group).collect()
            } else {
                Vec::new()
            },
        }
    }

    fn checked_groups(&self) -> Option<Vec<usize>> {
        fn check(node: &Dock, depth: usize, seen: &mut [bool]) -> bool {
            match node {
                Dock::Tab(i) => seen
                    .get_mut(*i)
                    .is_some_and(|used| !std::mem::replace(used, true)),
                Dock::Split {
                    ratio, children, ..
                } => {
                    depth < 32
                        && *ratio <= 1000
                        && children.iter().all(|c| check(c, depth + 1, seen))
                }
            }
        }
        let mut seen = vec![false; self.tabs.len()];
        if self.dock.as_ref().is_some_and(|d| !check(d, 0, &mut seen))
            || self.active.is_some_and(|i| seen.get(i) != Some(&true))
        {
            return None;
        }
        if self.groups.is_empty() {
            // Older layouts shared one strip. Keep each split and put its
            // unassigned tabs in the focused pane or the first pane in Overview.
            let focus = self
                .active
                .or_else(|| self.dock.as_ref().map(Dock::first))
                .unwrap_or(0);
            return Some(
                seen.into_iter()
                    .enumerate()
                    .map(|(i, visible)| if visible { i } else { focus })
                    .collect(),
            );
        }
        (self.groups.len() == self.tabs.len()
            && self
                .groups
                .iter()
                .enumerate()
                .all(|(i, &group)| seen.get(group) == Some(&true) && (!seen[i] || group == i)))
        .then(|| self.groups.clone())
    }

    fn apply(&self, w: &mut Worktree, rows: &[Session]) {
        let groups = self.checked_groups().expect("validated layout");
        let mut tabs = Vec::new();
        let mut visible = vec![None; self.tabs.len()];
        for (i, (slot, group)) in self.tabs.iter().zip(groups).enumerate() {
            let Some(tab) = slot else { continue };
            let Some(page) = tab.page.restore(w, rows) else {
                continue;
            };
            // If the visible resource disappeared, promote a surviving tab
            // from that pane before collapsing any empty splits.
            if group == i || visible[group].is_none() {
                visible[group] = Some(tabs.len());
            }
            tabs.push(Tab {
                top: tab.top,
                text_view: tab.text_view.unwrap_or_default(),
                pinned: tab.pinned,
                name: tab.name.as_deref().map(crate::app::tab_name),
                ..Tab::new(page, group)
            });
        }
        for tab in &mut tabs {
            tab.group = visible[tab.group].unwrap();
        }
        w.tabs = tabs;
        w.dock = self
            .dock
            .clone()
            .and_then(|d| d.filter_map(&mut |i| visible[i]));
        if w.dock.is_none() && !w.tabs.is_empty() {
            w.dock = Some(Dock::Tab(0));
        }
        // An explicit Overview (no active tab) also survives a restart.
        w.active = self
            .active
            .and_then(|i| visible[i].or_else(|| w.dock.as_ref().map(Dock::first)));
    }
}

/// Where the tabs of one worktree are, to put new sessions there later.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Place(View);

impl Place {
    pub fn of(w: &Worktree) -> Self {
        Self(View::capture(w))
    }

    /// Open the tabs again, with new sessions in place of the old numbers.
    /// Sessions that did not start leave their place to the others.
    pub fn restore(&self, w: &mut Worktree, rows: &[Session], numbers: &HashMap<u64, u64>) {
        let mut view = self.0.clone();
        if view.checked_groups().is_none() {
            return;
        }
        for slot in &mut view.tabs {
            if let Some(tab) = slot
                && let Saved::Terminal { id, identity } = &mut tab.page
            {
                let new = numbers.get(id);
                let row = new.and_then(|new| rows.iter().find(|s| s.id == *new));
                match row.and_then(|row| Some((row.id, row.identity.clone()?))) {
                    Some(now) => (*id, *identity) = now,
                    None => *slot = None,
                }
            }
        }
        view.apply(w, rows);
    }
}

// Open files immediately. A delayed first subscription may fill in terminal
// panes only if the user has left the provisional tab arrangement alone.
pub(crate) struct Pending {
    saved: View,
    provisional: View,
}

impl Worktree {
    fn resolve_layout(&mut self, rows: &[Session]) -> bool {
        let Some(pending) = self.pending_layout.take() else {
            return false;
        };
        if View::capture(self) != pending.provisional {
            return false;
        }
        pending.saved.apply(self, rows);
        true
    }
}

impl App {
    /// Check identities before grouping. A recycled row must never inherit
    /// the previous program's worktree, preview or input focus.
    pub(crate) fn refresh_layout(&mut self, rows: &[Session]) -> bool {
        let stale: HashSet<_> = self
            .trees
            .iter()
            .flat_map(|w| &w.restored)
            .filter_map(|(&id, identity)| {
                let live = rows.iter().find(|s| s.id == id);
                (live.and_then(|s| s.identity.as_ref()) != Some(identity)).then_some(id)
            })
            .collect();
        if self.attached && self.terminal().is_some_and(|id| stale.contains(&id)) {
            self.interrupted = true;
        }
        let mut changed = self.end_sessions(&stale);
        if self.trees.iter().any(|w| w.pending_layout.is_some()) {
            self.remember();
            for i in 0..self.trees.len() {
                if self.trees[i].resolve_layout(rows) {
                    changed = true;
                    if self.selected == i {
                        if self.terminal().is_some() {
                            self.focus_right = false;
                        }
                        if let Err(error) = self.load() {
                            self.error = Some(crate::sessions::clean(&error));
                        }
                    }
                }
            }
        }
        changed
    }
}

impl Layout {
    pub(super) fn capture(app: &App) -> Self {
        Self {
            version: VERSION,
            selected: app
                .roots
                .get(app.selected)
                .filter(|p| p.to_str().is_some())
                .cloned(),
            widths: app.widths,
            wide: app.wide,
            focus_right: app.focus_right,
            collapsed: app
                .collapsed
                .iter()
                .filter(|p| p.to_str().is_some())
                .cloned()
                .collect(),
            trees: app
                .trees
                .iter()
                .filter(|w| w.tree.root.to_str().is_some())
                .map(|w| {
                    let view = View::capture(w);
                    let view = match &w.pending_layout {
                        Some(pending) if view == pending.provisional => pending.saved.clone(),
                        _ => view,
                    };
                    Tree {
                        root: w.tree.root.clone(),
                        panel: w.panel,
                        show_activity: false, // Preserve the v1 shape for older readers.
                        change_tree: w.change_tree,
                        change_folds: w
                            .change_folds
                            .iter()
                            .filter(|fold| {
                                use changes::view::Fold;
                                let (Fold::Section(_, path) | Fold::Directory(_, path)) = fold;
                                path.to_str().is_some()
                            })
                            .cloned()
                            .collect(),
                        folded_changes: w
                            .folded_changes
                            .iter()
                            .filter(|p| p.to_str().is_some())
                            .cloned()
                            .collect(),
                        view,
                    }
                })
                .collect(),
        }
    }

    // The catalog may shrink while a disk is unmounted, or this invocation
    // may have opened only a subset of the folders in isolated mode.
    pub(super) fn keep_unavailable(&mut self, previous: &Self) {
        let current: HashSet<_> = self.trees.iter().map(|t| t.root.clone()).collect();
        self.trees.extend(
            previous
                .trees
                .iter()
                .filter(|t| !current.contains(&t.root))
                .cloned(),
        );
        self.collapsed.extend(
            previous
                .collapsed
                .iter()
                .filter(|p| !current.contains(*p))
                .cloned(),
        );
        if self.selected.is_none() {
            self.selected.clone_from(&previous.selected);
        }
    }

    pub(super) fn validate(&self) -> io::Result<()> {
        let mut roots = HashSet::new();
        if self.version != VERSION
            || self.widths[0].is_some_and(|n| !(15..=70).contains(&n))
            || self.widths[1].is_some_and(|n| !(23..=70).contains(&n))
            || self.trees.iter().any(|t| {
                !t.root.is_absolute() || !roots.insert(&t.root) || t.view.checked_groups().is_none()
            })
        {
            return Err(io::Error::other("Invalid or unsupported layout"));
        }
        Ok(())
    }

    pub(super) fn restore(&self, app: &mut App, preferred: Option<usize>) -> io::Result<()> {
        self.validate()?;
        let saved = app
            .roots
            .iter()
            .position(|root| Some(root) == self.selected.as_ref());
        if let Some(i) = preferred.filter(|_| app.shared).or(saved) {
            app.selected = i;
        }
        app.widths = self.widths;
        app.wide = self.wide;
        app.focus_right = self.focus_right;
        app.collapsed = self
            .collapsed
            .iter()
            .filter(|p| app.roots.contains(p))
            .cloned()
            .collect();
        for tree in &self.trees {
            let Some(w) = app.trees.iter_mut().find(|w| w.tree.root == tree.root) else {
                continue;
            };
            w.panel = tree.panel;
            w.folded_changes = tree.folded_changes.iter().cloned().collect();
            w.change_tree = tree.change_tree;
            w.change_folds.clone_from(&tree.change_folds);
            w.change_rows.take();
            tree.view.apply(w, &[]);
            if tree
                .view
                .tabs
                .iter()
                .flatten()
                .any(|tab| matches!(tab.page, Saved::Terminal { .. }))
            {
                w.pending_layout = Some(Pending {
                    saved: tree.view.clone(),
                    provisional: View::capture(w),
                });
            }
        }
        if !app.trees.is_empty()
            && let Err(e) = app.load()
        {
            app.error = Some(crate::sessions::clean(&e));
        }
        Ok(())
    }
}
