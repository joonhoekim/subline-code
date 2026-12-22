//! What the window shows: sidebars, panels, the overview and full width.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewAction {
    /// Show the Workspace sidebar.
    Workspace,
    /// Show the other sidebar.
    Sidebar,
    Select(Panel),
    /// Open a row of the panel.
    Open(usize),
    OpenSelected,
    /// Move the selection of the panel.
    Move(i32),
    /// Scroll the active tab by pages.
    Page(i32),
    Wide,
    Home,
}

pub const UP: Command = Command {
    id: "view.up",
    name: "Previous row",
    place: Place::Window,
    bindings: &[Binding::new(Key::Up), char('k')],
    help: HelpRow::Shared,
    action: |app| Some(step(app, -1)),
    available: |_| true,
};
pub const DOWN: Command = Command {
    id: "view.down",
    name: "Next row",
    place: Place::Window,
    bindings: &[Binding::new(Key::Down), char('j')],
    help: HelpRow::Row(&["view.up", "view.down"], "Navigate the active sidebar"),
    action: |app| Some(step(app, 1)),
    available: |_| true,
};
pub const SIDEBAR: Command = Command {
    id: "view.sidebar",
    name: "Switch sidebar",
    place: Place::Window,
    bindings: &[Binding::new(Key::Tab), Binding::new(Key::BackTab)],
    help: HelpRow::Row(&["view.sidebar"], "Switch sidebar"),
    action: |_| Some(Action::View(ViewAction::Sidebar)),
    available: |_| true,
};
pub const FILES: Command = Command {
    id: "view.files",
    name: "Files",
    place: Place::Window,
    bindings: &[char('1'), char('f')],
    help: HelpRow::Row(
        &["view.files", "view.agents", "view.changes"],
        "Files, Agents, Changes",
    ),
    action: |_| Some(Action::View(ViewAction::Select(Panel::Files))),
    available: |_| true,
};
pub const AGENTS: Command = Command {
    id: "view.agents",
    name: "Agents",
    place: Place::Window,
    bindings: &[char('2'), char('a')],
    help: HelpRow::Shared,
    action: |_| Some(Action::View(ViewAction::Select(Panel::Agents))),
    available: |_| true,
};
pub const CHANGES: Command = Command {
    id: "view.changes",
    name: "Changes",
    place: Place::Window,
    bindings: &[char('3'), char('g')],
    help: HelpRow::Shared,
    action: |_| Some(Action::View(ViewAction::Select(Panel::Changes))),
    available: |_| true,
};
/// In the order of the panel's tabs.
pub const PANELS: [&Command; 3] = [&FILES, &AGENTS, &CHANGES];
pub const ENTER: Command = Command {
    id: "view.enter",
    name: "Open or focus the terminal",
    place: Place::Window,
    bindings: &[Binding::new(Key::Enter)],
    help: HelpRow::Row(&["view.enter"], "Open or focus the terminal"),
    action: enter,
    available: |_| true,
};
pub const PAGE_UP: Command = Command {
    id: "view.page-up",
    name: "Page up",
    place: Place::Window,
    bindings: &[Binding::new(Key::PageUp)],
    help: HelpRow::Row(&["view.page-up", "view.page-down"], "Scroll file or diff"),
    action: |_| Some(Action::View(ViewAction::Page(-1))),
    available: |app| {
        app.trees
            .get(app.selected)
            .is_some_and(|w| w.active.is_some())
    },
};
pub const PAGE_DOWN: Command = Command {
    id: "view.page-down",
    name: "Page down",
    place: Place::Window,
    bindings: &[Binding::new(Key::PageDown)],
    help: HelpRow::Shared,
    action: |_| Some(Action::View(ViewAction::Page(1))),
    available: |app| {
        app.trees
            .get(app.selected)
            .is_some_and(|w| w.active.is_some())
    },
};
pub const WIDE: Command = Command {
    id: "view.wide",
    name: "Toggle full width",
    place: Place::Window,
    bindings: &[char(' ')],
    help: HelpRow::Row(&["view.wide"], "Toggle full width"),
    action: |_| Some(Action::View(ViewAction::Wide)),
    available: |_| true,
};
pub const HOME: Command = Command {
    id: "view.home",
    name: "Overview",
    place: Place::Window,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Row(&["view.home", "window.quit"], "Overview / quit"),
    action: |app| {
        let marked = app
            .trees
            .get(app.selected)
            .is_some_and(|w| !w.marked.is_empty());
        (!marked && !staging::clears_marks(app) && !selection::clears(app))
            .then_some(Action::View(ViewAction::Home))
    },
    available: |_| true,
};

fn step(app: &App, delta: i32) -> Action {
    if app.focus_right {
        return Action::View(ViewAction::Move(delta));
    }
    let page = app.trees.get(app.selected).and_then(Worktree::page);
    if let Some(action) = page.and_then(|page| page.step(app, delta)) {
        return action;
    }
    let next = app.neighbour(delta, false).unwrap_or(app.selected);
    Action::Worktrees(WorktreeAction::Switch(next))
}

fn enter(app: &App) -> Option<Action> {
    let w = app.trees.get(app.selected)?;
    if !app.focus_right
        && let Some(action) = w.page().and_then(|page| page.enter(app))
    {
        return Some(action);
    }
    let terminal = app.terminal().is_some();
    let shown = w.panel == Panel::Agents && w.agent_page(w.agent).as_ref() == w.page();
    // Enter on a file opens its diff, and once more goes into it.
    if app.focus_right && w.panel == Panel::Changes && w.shows_change() {
        return Some(Action::Review(ReviewAction::Focus));
    }
    Some(if app.focus_right && !(terminal && shown) {
        Action::View(ViewAction::OpenSelected)
    } else if terminal {
        Action::Sessions(SessionAction::Connect)
    } else {
        Action::View(ViewAction::Select(w.panel))
    })
}

impl crate::workspace::Worktree {
    /// Whether the selected row of Changes is the diff in the active tab.
    fn shows_change(&self) -> bool {
        let rows = self.change_rows();
        let open = rows
            .selected(self.change)
            .is_some_and(|line| !rows.lines[line].folded);
        let change = self.changes.items.get(self.change).filter(|_| open);
        change.is_some_and(|c| self.page() == Some(&Page::Diff(c.key.clone())))
    }
}

impl ViewAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Wide)
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Workspace => {
                app.focus_right = false;
                app.wide = false;
            }
            Self::Sidebar => {
                app.wide = false;
                app.focus_right = !app.focus_right;
            }
            Self::Select(panel) => {
                app.focus_right = true;
                app.wide = false;
                app.current_mut().panel = panel;
                if panel == Panel::Changes {
                    app.current_mut().refresh_changes()
                }
            }
            Self::Open(row) => app.open_row(Some(row))?,
            Self::OpenSelected => app.open_row(None)?,
            Self::Move(delta) => app.current_mut().move_selection(delta),
            Self::Page(delta) => {
                let page = app.layout.body.height.saturating_sub(1).max(1);
                app.scroll(delta * i32::from(page));
            }
            Self::Wide => {
                app.wide = !app.wide;
                app.focus_right = false;
            }
            Self::Home => {
                app.remember();
                app.wide = false;
                app.focus_right = false;
                app.diffs.focus = false;
                app.current_mut().clear_marks();
                app.current_mut().active = None;
                app.load()?;
            }
        }
        Ok(())
    }
}

impl App {
    fn open_row(&mut self, row: Option<usize>) -> Result<(), String> {
        self.open_right(row)?;
        if self.current().panel == Panel::Agents {
            self.request_focus()
        }
        Ok(())
    }

    /// Open a page, or go to its tab. A new tab starts with the preferences.
    pub fn open_page(&mut self, page: Page) {
        let mut view = crate::files::TextView::default();
        if let Page::File(path) = &page {
            view = crate::files::first_view(&self.preferences, path);
        } else if page.target().is_some() {
            view.wrap = self.preferences.on(&crate::files::WRAP);
            view.split = self.preferences.on(&crate::diff::SPLIT);
        }
        self.current_mut().open_as(page, view);
    }

    pub fn open_right(&mut self, row: Option<usize>) -> Result<(), String> {
        self.remember();
        self.focus_right = true;
        let w = self.current_mut();
        let page = match w.panel {
            Panel::Files => {
                if let Some(i) = row
                    && !w.files.select_row(i)
                {
                    return Ok(());
                }
                if !w.files.open()? {
                    return Ok(());
                }
                Page::File(w.files.path().unwrap().to_owned())
            }
            Panel::Agents => {
                let i = row.unwrap_or(w.agent);
                let Some(page) = w.agent_page(i) else {
                    return Ok(());
                };
                w.agent = i;
                page
            }
            Panel::Changes => {
                let i = row.unwrap_or(w.change);
                let Some(line) = w.change_rows().selected(i) else {
                    return Ok(());
                };
                if w.change_rows().lines[line].folded {
                    w.toggle_changes(line);
                    w.change_view.follow();
                    return Ok(());
                }
                let Some(c) = w.changes.items.get(i) else {
                    return Ok(());
                };
                w.change = i;
                Page::Diff(c.key.clone())
            }
        };
        self.open_page(page);
        self.load()
    }

    /// Scroll the active tab by keyboard. A terminal has the wheel for that.
    pub fn scroll(&mut self, delta: i32) {
        if let Some(i) = self.current().active
            && self.terminal().is_none()
        {
            let page = self.current().tabs[i].page.clone();
            page.scroll(self, i, self.layout.body.height, delta);
        }
    }
}

#[cfg(test)]
mod tests;
