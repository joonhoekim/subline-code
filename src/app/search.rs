//! Searching the contents of the worktree.
use super::*;

use crate::search::{Focus, Row, Toggle};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SearchAction {
    /// Show the tab, ready for a query.
    Show,
    Focus(Focus),
    Toggle(Toggle),
    /// Open a match, or fold a file.
    Row(Row),
    /// Open the next match, or the previous one.
    Step(i32),
}

pub const SHOW: Command = Command {
    id: "search.show",
    name: "Search in files",
    place: Place::Window,
    bindings: &[char('/')],
    help: HelpRow::Own,
    // On the list of issues the key searches the issues.
    action: |app| {
        let here = has_tree(app) && !super::forge::in_issues(app);
        here.then_some(Action::Search(SearchAction::Show))
    },
    available: has_tree,
};
pub const NEXT: Command = Command {
    id: "search.next",
    name: "Next search result",
    place: Place::Window,
    bindings: &[Binding::new(Key::F(4))],
    help: HelpRow::Row(
        &["search.next", "search.previous"],
        "Open the next / previous search result",
    ),
    action: |app| has_results(app).then_some(Action::Search(SearchAction::Step(1))),
    available: has_results,
};
pub const PREVIOUS: Command = Command {
    id: "search.previous",
    name: "Previous search result",
    place: Place::Window,
    bindings: &[alt_key(Key::F(4), KeyModifiers::SHIFT)],
    help: HelpRow::Shared,
    action: |app| has_results(app).then_some(Action::Search(SearchAction::Step(-1))),
    available: has_results,
};

fn has_tree(app: &App) -> bool {
    app.trees.get(app.selected).is_some()
}

fn has_results(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    tree.is_some_and(|w| w.search.count > 0)
}

impl SearchAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Show => {
                app.remember();
                app.focus_right = false;
                let w = app.current_mut();
                w.search.focus = Focus::Query;
                w.search.query.move_to_end();
                w.search.resume();
                w.open(Page::Search);
                app.load()?;
            }
            Self::Focus(focus) => {
                app.show_search()?;
                app.current_mut().search.focus = focus;
            }
            Self::Toggle(option) => {
                app.show_search()?;
                app.current_mut().search.toggle(option);
            }
            Self::Row(row) => {
                app.show_search()?;
                let search = &mut app.current_mut().search;
                search.focus = Focus::Results;
                search.select(row);
                if row.1.is_some() {
                    return app.open_hit();
                }
                if let Some(group) = search.groups.get_mut(row.0) {
                    group.folded = !group.folded;
                }
            }
            Self::Step(delta) => app.step_hit(delta)?,
        }
        Ok(())
    }
}

impl App {
    /// A click on a search tab beside the active one selects it first.
    fn show_search(&mut self) -> Result<(), String> {
        self.focus_right = false;
        if self.current().page() != Some(&Page::Search) {
            self.remember();
            self.current_mut().open(Page::Search);
            self.load()?;
        }
        Ok(())
    }

    /// Search only below a folder of the worktree.
    pub fn search_below(&mut self, folder: &std::path::Path) -> Result<(), String> {
        let w = self.current_mut();
        let path = folder.strip_prefix(w.files.root()).ok();
        let path = path.and_then(|p| p.to_str()).filter(|p| !p.is_empty());
        let path = path.ok_or("This folder name cannot be used as a pattern")?;
        w.search.include = format!("/{}/", crate::search::pattern::escape(path)).into();
        SearchAction::Show.run(self)
    }
}
