//! Issues and pull requests in the window.
use super::*;

use crate::{forge, widgets::Prompt};
use overlay::Flow;
use subline_forge::issue::Which;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ForgeAction {
    Issues,
    Issue(u64),
    /// Move the selection of the list.
    Step(i32),
    Which(Which),
    Mine,
    Search,
    More,
    Open(Target),
}

/// A page to open in the browser, by its place in what is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Issue(u64),
}

pub const ISSUES: Command = Command {
    name: "Issues",
    key: "I",
    bindings: &[char('I')],
    help: HelpRow::Group(|_| ("I", "Issues of the project")),
    action: |app| in_git(app).then_some(Action::Forge(ForgeAction::Issues)),
    available: in_git,
};
pub const SEARCH: Command = Command {
    name: "Search issues",
    key: "/",
    bindings: &[char('/')],
    help: HelpRow::Group(|_| ("/", "Search the list of issues")),
    action: |app| in_issues(app).then_some(Action::Forge(ForgeAction::Search)),
    available: in_issues,
};

fn in_git(app: &App) -> bool {
    app.trees.get(app.selected).is_some_and(|w| w.tree.git)
}

fn in_issues(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    tree.is_some_and(|w| w.page() == Some(&Page::Issues))
}

impl ForgeAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Open(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        let project = app.current().tree.project.clone();
        match self {
            Self::Issues => app.open_page(Page::Issues)?,
            Self::Issue(number) => app.open_page(Page::Issue(number))?,
            Self::Step(delta) => {
                let list = app.forge.issues.list(&project);
                list.list.step(delta as isize, list.rows.len());
            }
            Self::Which(which) => app.forge.issues.list(&project).ask(|q| q.which = which),
            Self::Mine => app.forge.issues.list(&project).ask(|q| q.mine = !q.mine),
            Self::More => {
                let list = app.forge.issues.list(&project);
                let at = list.list.index;
                list.ask(|q| q.limit = (q.limit * 2).min(MOST_ISSUES));
                list.list.select(at);
            }
            Self::Search => app.search_issues(),
            Self::Open(target) => {
                let address = app.address(target).ok_or("No page to open")?;
                forge::browse(&address)?;
            }
        }
        Ok(())
    }
}

/// The services answer at most this many in one request.
pub const MOST_ISSUES: u32 = 100;

impl App {
    fn open_page(&mut self, page: Page) -> Result<(), String> {
        if !self.current().tree.git {
            return Err("Choose a Git project".into());
        }
        self.remember();
        self.focus_right = false;
        self.current_mut().open(page);
        self.load()
    }

    fn search_issues(&mut self) {
        let project = self.current().tree.project.clone();
        let typed = self.forge.issues.list(&project).typed.as_str().into();
        self.overlay.open(Prompt {
            title: "Search issues".into(),
            note: "Words, label:bug, author:NAME, assignee:me, is:closed. Empty shows all.".into(),
            field: typed,
            button: "Search",
            run: Box::new(move |app, text| {
                let list = app.forge.issues.list(&project);
                text.clone_into(&mut list.typed);
                list.ask(|q| *q = q.clone().search(text));
                Ok(Flow::Close)
            }),
        });
    }

    fn address(&self, target: Target) -> Option<String> {
        let tree = &self.current().tree;
        Some(match target {
            Target::Issue(number) => {
                let key = (tree.project.clone(), number);
                self.forge
                    .issues
                    .details
                    .get(&key)?
                    .issue
                    .as_ref()?
                    .url
                    .clone()
            }
        })
    }
}

#[cfg(test)]
mod tests;
