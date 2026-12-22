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
    name: "Previous row",
    key: "↑",
    bindings: &[Binding::new(Key::Up), char('k')],
    help: HelpRow::Shared,
    action: |app| Some(step(app, -1)),
    available: |_| true,
};
pub const DOWN: Command = Command {
    name: "Next row",
    key: "↓",
    bindings: &[Binding::new(Key::Down), char('j')],
    help: HelpRow::Group(|_| ("↑ ↓  /  k j", "Navigate the active sidebar")),
    action: |app| Some(step(app, 1)),
    available: |_| true,
};
pub const SIDEBAR: Command = Command {
    name: "Switch sidebar",
    key: "Tab",
    bindings: &[Binding::new(Key::Tab), Binding::new(Key::BackTab)],
    help: HelpRow::Group(|_| ("Tab", "Switch sidebar")),
    action: |_| Some(Action::View(ViewAction::Sidebar)),
    available: |_| true,
};
pub const FILES: Command = Command {
    name: "Files",
    key: "1",
    bindings: &[char('1'), char('f')],
    help: HelpRow::Group(|_| ("1  2  3", "Files, Agents, Changes")),
    action: |_| Some(Action::View(ViewAction::Select(Panel::Files))),
    available: |_| true,
};
pub const AGENTS: Command = Command {
    name: "Agents",
    key: "2",
    bindings: &[char('2'), char('a')],
    help: HelpRow::Shared,
    action: |_| Some(Action::View(ViewAction::Select(Panel::Agents))),
    available: |_| true,
};
pub const CHANGES: Command = Command {
    name: "Changes",
    key: "3",
    bindings: &[char('3'), char('g')],
    help: HelpRow::Shared,
    action: |_| Some(Action::View(ViewAction::Select(Panel::Changes))),
    available: |_| true,
};
/// In the order of the panel's tabs.
pub const PANELS: [&Command; 3] = [&FILES, &AGENTS, &CHANGES];
pub const ENTER: Command = Command {
    name: "Open or focus the terminal",
    key: "Enter",
    bindings: &[Binding::new(Key::Enter)],
    help: HelpRow::Group(|_| ("Enter", "Open or focus the terminal")),
    action: enter,
    available: |_| true,
};
pub const PAGE_UP: Command = Command {
    name: "Page up",
    key: "PgUp",
    bindings: &[Binding::new(Key::PageUp)],
    help: HelpRow::Group(|_| ("PgUp PgDn", "Scroll file or diff")),
    action: |_| Some(Action::View(ViewAction::Page(-1))),
    available: |app| {
        app.trees
            .get(app.selected)
            .is_some_and(|w| w.active.is_some())
    },
};
pub const PAGE_DOWN: Command = Command {
    name: "Page down",
    key: "PgDn",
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
    name: "Toggle full width",
    key: "Space",
    bindings: &[char(' ')],
    help: HelpRow::Group(|_| ("Space", "Toggle full width")),
    action: |_| Some(Action::View(ViewAction::Wide)),
    available: |_| true,
};
pub const HOME: Command = Command {
    name: "Overview",
    key: "Esc",
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Group(|_| ("Esc  /  q", "Overview / quit")),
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
    let next = app.selected.saturating_add_signed(delta as isize);
    let last = app.trees.len().saturating_sub(1);
    Action::Worktrees(WorktreeAction::Switch(next.min(last)))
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
    Some(if app.focus_right && !(terminal && shown) {
        Action::View(ViewAction::OpenSelected)
    } else if terminal {
        Action::Sessions(SessionAction::Connect)
    } else {
        Action::View(ViewAction::Select(w.panel))
    })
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
