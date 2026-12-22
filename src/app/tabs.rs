//! Tabs and panes of the selected worktree.
use super::*;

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
}

pub const NEXT_PANE: Command = Command {
    name: "Next pane",
    key: "F7",
    bindings: &[Binding::new(Key::F(7))],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Pane(1))),
    available: is_split,
};
pub const PREVIOUS_PANE: Command = Command {
    name: "Previous pane",
    key: "Shift+F7",
    bindings: &[alt_key(Key::F(7), KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Pane(-1))),
    available: is_split,
};
pub const PREVIOUS: Command = Command {
    name: "Previous tab",
    key: "[",
    bindings: &[char('[')],
    help: HelpRow::Group(|_| ("[ ] / Ctrl+W", "Previous, next / close selected tabs")),
    action: |_| Some(Action::Tabs(TabAction::Cycle(-1))),
    available: has_tabs,
};
pub const NEXT: Command = Command {
    name: "Next tab",
    key: "]",
    bindings: &[char(']')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Cycle(1))),
    available: has_tabs,
};
pub const CLOSE: Command = Command {
    name: "Close tab",
    key: "Ctrl+W",
    bindings: &[ctrl('w').once(), ctrl('W').once(), char('x')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::CloseActive)),
    available: is_open,
};
pub const MARK_LEFT: Command = Command {
    name: "Select tabs to the left",
    key: "Shift+←",
    bindings: &[alt_key(Key::Left, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Mark(-1))),
    available: is_open,
};
pub const MARK_RIGHT: Command = Command {
    name: "Select tabs to the right",
    key: "Shift+→",
    bindings: &[alt_key(Key::Right, KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Mark(1))),
    available: is_open,
};
pub const CLEAR_MARKS: Command = Command {
    name: "Clear selected tabs",
    key: "Esc",
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| has_marks(app).then_some(Action::Tabs(TabAction::ClearMarks)),
    available: has_marks,
};
pub const SPLIT_RIGHT: Command = Command {
    name: "Split right",
    key: "v",
    bindings: &[char('v')],
    help: HelpRow::Group(|_| ("v  /  s  /  u", "Split right, below / unsplit")),
    action: |_| Some(Action::Tabs(TabAction::Split(Edge::Right))),
    available: can_split,
};
pub const SPLIT_BELOW: Command = Command {
    name: "Split below",
    key: "s",
    bindings: &[char('s')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Split(Edge::Bottom))),
    available: can_split,
};
pub const UNSPLIT: Command = Command {
    name: "Unsplit",
    key: "u",
    bindings: &[char('u')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Tabs(TabAction::Unsplit)),
    available: is_split,
};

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
        self.diff.clear();
        self.prepare_panes();
        let w = self.current_mut();
        let file = match w.page() {
            Some(Page::File(path)) => Some(path.clone()),
            _ => None,
        };
        let top = w.active.map_or(0, |i| w.tabs[i].top);
        w.files.show(file.as_deref(), top)?;
        if let (Some(i), Some(preview)) = (w.active, w.files.preview()) {
            preview.set_view(w.tabs[i].text_view);
        }
        if let Some(Page::Diff(path)) = w.page() {
            self.diff = w
                .changes
                .diff(&w.tree.root, path)
                .unwrap_or_else(|e| vec![clean(&e)]);
        }
        Ok(())
    }
}
