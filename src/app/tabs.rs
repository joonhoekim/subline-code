//! Tabs and panes of the selected worktree.
use super::*;

use crate::{overlay::Flow, widgets::Prompt};
use context_menu::Close;
use dock::Edge;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TabAction {
    Select(usize),
    /// The arrows of a crowded tab strip. Unlike a tab they cannot be dragged.
    Show(usize),
    Close(usize),
    CloseActive,
    Cycle(i32),
    /// Focus the next pane, or the previous one.
    Pane(i32),
    /// Extend the selection of tabs to a neighbour.
    Mark(i32),
    ClearMarks,
    Split(Edge),
    Unsplit,
    Reopen,
    /// Pin a tab, or let it go again.
    Pin(usize),
    /// Ask what to call a tab.
    Name(usize),
}

pub const NEXT_PANE: Command = Command {
    id: "tabs.next-pane",
    name: "Next pane",
    place: Place::Window,
    bindings: &[Binding::new(Key::F(7))],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Pane(1))),
    available: is_split,
};
pub const PREVIOUS_PANE: Command = Command {
    id: "tabs.previous-pane",
    name: "Previous pane",
    place: Place::Window,
    bindings: &[alt_key(Key::F(7), KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Pane(-1))),
    available: is_split,
};
pub const PREVIOUS: Command = Command {
    id: "tabs.previous",
    name: "Previous tab",
    place: Place::Window,
    bindings: &[char('[')],
    help: HelpRow::Row(
        &["tabs.previous", "tabs.next", "tabs.close"],
        "Previous, next / close selected tabs",
    ),
    action: |_| Some(Action::Tabs(TabAction::Cycle(-1))),
    available: has_tabs,
};
pub const NEXT: Command = Command {
    id: "tabs.next",
    name: "Next tab",
    place: Place::Window,
    bindings: &[char(']')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Cycle(1))),
    available: has_tabs,
};
pub const CLOSE: Command = Command {
    id: "tabs.close",
    name: "Close tab",
    place: Place::Window,
    bindings: &[ctrl('w').once(), char('x')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::CloseActive)),
    available: is_open,
};
pub const MARK_LEFT: Command = Command {
    id: "tabs.mark-left",
    name: "Select tabs to the left",
    place: Place::Window,
    bindings: &[alt_key(Key::Left, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Mark(-1))),
    available: is_open,
};
pub const MARK_RIGHT: Command = Command {
    id: "tabs.mark-right",
    name: "Select tabs to the right",
    place: Place::Window,
    bindings: &[alt_key(Key::Right, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Mark(1))),
    available: is_open,
};
pub const CLEAR_MARKS: Command = Command {
    id: "tabs.clear-marks",
    name: "Clear selected tabs",
    place: Place::Window,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| has_marks(app).then_some(Action::Tabs(TabAction::ClearMarks)),
    available: has_marks,
};
pub const SPLIT_RIGHT: Command = Command {
    id: "tabs.split-right",
    name: "Split right",
    place: Place::Window,
    bindings: &[char('v')],
    help: HelpRow::Row(
        &["tabs.split-right", "tabs.split-below", "tabs.unsplit"],
        "Split right, below / unsplit",
    ),
    action: |_| Some(Action::Tabs(TabAction::Split(Edge::Right))),
    available: can_split,
};
pub const SPLIT_BELOW: Command = Command {
    id: "tabs.split-below",
    name: "Split below",
    place: Place::Window,
    bindings: &[char('s')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Split(Edge::Bottom))),
    available: can_split,
};
pub const UNSPLIT: Command = Command {
    id: "tabs.unsplit",
    name: "Unsplit",
    place: Place::Window,
    bindings: &[char('u')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Unsplit)),
    available: is_split,
};

pub const REOPEN: Command = Command {
    id: "tabs.reopen",
    name: "Reopen closed tab",
    place: Place::Window,
    bindings: &[char('X')],
    help: HelpRow::Own,
    action: |app| has_closed(app).then_some(Action::Tabs(TabAction::Reopen)),
    available: has_closed,
};
pub const PIN: Command = Command {
    id: "tabs.pin",
    name: "Pin tab",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| active(app).map(|i| Action::Tabs(TabAction::Pin(i))),
    available: is_open,
};
pub const NAME: Command = Command {
    id: "tabs.name",
    name: "Name tab…",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| active(app).map(|i| Action::Tabs(TabAction::Name(i))),
    available: is_open,
};

/// Longer names say nothing more on a tab.
const LONGEST: usize = 60;

/// A name as it is shown and kept.
pub fn tab_name(name: &str) -> String {
    clean(name.trim()).chars().take(LONGEST).collect()
}

fn active(app: &App) -> Option<usize> {
    app.trees.get(app.selected)?.active
}

fn has_closed(app: &App) -> bool {
    app.trees.get(app.selected).is_some_and(|w| w.has_closed())
}

fn has_tabs(app: &App) -> bool {
    app.trees
        .get(app.selected)
        .is_some_and(|w| !w.tabs.is_empty())
}

fn is_open(app: &App) -> bool {
    app.trees
        .get(app.selected)
        .is_some_and(|w| w.active.is_some())
}

fn has_marks(app: &App) -> bool {
    app.trees
        .get(app.selected)
        .is_some_and(|w| !w.marked.is_empty())
}

fn can_split(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    tree.is_some_and(|w| w.dock.is_some() && w.active.is_some_and(|i| w.group_tabs(i).len() > 1))
}

fn is_split(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    is_open(app) && tree.is_some_and(|w| matches!(w.dock, Some(dock::Dock::Split { .. })))
}

impl TabAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Close(_) | Self::Unsplit)
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Select(i) | Self::Show(i) => {
                app.remember();
                app.focus_right = false;
                app.current_mut().select(i);
                app.load()?;
                app.request_focus();
            }
            Self::Cycle(delta) => {
                let w = app.current();
                if let Some(next) = w.active.and_then(|i| w.neighbour(i, delta, true)) {
                    return Self::Select(next).run(app);
                }
                if !w.tabs.is_empty() {
                    let end = if delta > 0 { 0 } else { w.tabs.len() - 1 };
                    return Self::Select(end).run(app);
                }
            }
            Self::Pane(delta) => {
                let w = app.current();
                let mut panes = Vec::new();
                if let Some(dock) = &w.dock {
                    dock.visible(&mut panes);
                }
                let position = panes.iter().position(|&i| Some(i) == w.active);
                if let Some(i) = position {
                    let count = panes.len() as i32;
                    let next = (i as i32 + delta).rem_euclid(count);
                    return Self::Select(panes[next as usize]).run(app);
                }
            }
            Self::Mark(step) => {
                let w = app.current();
                if let Some(next) = w.active.and_then(|i| w.neighbour(i, step, false)) {
                    app.mark_tab(next, true)?;
                }
            }
            Self::ClearMarks => app.current_mut().clear_marks(),
            Self::Close(index) => app.close_tabs(index, Close::Selected)?,
            Self::CloseActive => {
                if let Some(index) = app.current().active {
                    app.close_tabs(index, Close::Selected)?;
                }
            }
            Self::Split(edge) => {
                let index = app.current().active;
                let index = index.ok_or("Open two tabs before splitting")?;
                app.remember();
                app.current_mut().place(index, index, Some(edge))?;
                app.focus_right = false;
                app.load()?;
            }
            Self::Unsplit => {
                app.current_mut().unsplit();
                app.prepare_panes();
            }
            Self::Reopen => {
                app.remember();
                if app.current_mut().reopen() {
                    app.focus_right = false;
                    app.load()?;
                }
            }
            Self::Pin(i) => {
                if let Some(tab) = app.current_mut().tabs.get_mut(i) {
                    tab.pinned = !tab.pinned;
                    // The next file must not take its place.
                    tab.preview = false;
                }
            }
            Self::Name(i) => {
                let w = app.current();
                let Some(tab) = w.tabs.get(i) else {
                    return Ok(());
                };
                let (root, page) = (w.tree.root.clone(), tab.page.clone());
                let field = tab.name.as_deref().unwrap_or_default().into();
                app.overlay.open(Prompt {
                    title: "Name this tab".into(),
                    note: format!("Empty for its own name, {}.", clean(&page.title(w))),
                    field,
                    button: "Save",
                    run: Box::new(move |_, text| {
                        let name = Some(tab_name(text)).filter(|name| !name.is_empty());
                        let (root, page) = (root.clone(), page.clone());
                        // The tab may have moved meanwhile.
                        Ok(Flow::then(move |app| {
                            let trees = app.trees.iter_mut();
                            let mut tabs = trees
                                .filter(|w| w.tree.root == root)
                                .flat_map(|w| &mut w.tabs);
                            if let Some(tab) = tabs.find(|t| t.page == page) {
                                tab.name = name;
                            }
                            Ok(true)
                        }))
                    }),
                });
            }
        }
        Ok(())
    }
}

impl App {
    pub fn remember(&mut self) {
        if self.trees.is_empty() {
            return;
        }
        let w = self.current_mut();
        if let Some(i) = w.active
            && matches!(w.tabs[i].page, Page::File(_))
            && let Some(file) = w.files.preview()
        {
            w.tabs[i].top = file.top();
            w.tabs[i].text_view = file.view();
        }
    }

    pub fn load(&mut self) -> Result<(), String> {
        self.drag = None;
        self.detach();
        self.prepare_panes();
        let w = self.current_mut();
        let page = w.page().cloned();
        if !matches!(page, Some(Page::File(_))) {
            w.files.show(None, 0)?;
        }
        match (w.active, page) {
            (Some(i), Some(page)) => page.show(self, i),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
