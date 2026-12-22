//! Issues and pull requests in the window.
use super::*;

use crate::{
    forge::{links, start},
    widgets::Prompt,
};
use overlay::Flow;
use subline_forge::{Link, Reference, issue::Which, link::What};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ForgeAction {
    /// Show the pull request of the selected worktree, or of another one.
    Pull,
    PullOf(usize),
    Issues,
    Issue(u64),
    /// Move the selection of the list.
    Step(i32),
    Which(Which),
    Mine,
    Search,
    More,
    /// Create a worktree for an issue of the project.
    Start(u64),
    Open(Target),
    AddLink,
    Unlink(usize),
}

/// A page to open in the browser, by its place in what is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Pull,
    Check(usize),
    Link(usize),
    Issue(u64),
}

pub const PULL: Command = Command {
    id: "forge.pull",
    name: "Pull request",
    place: Place::Window,
    bindings: &[char('R')],
    help: HelpRow::Row(
        &["forge.pull", "forge.issues"],
        "Pull request / issues of the project",
    ),
    action: |app| in_git(app).then_some(Action::Forge(ForgeAction::Pull)),
    available: in_git,
};
pub const ISSUES: Command = Command {
    id: "forge.issues",
    name: "Issues",
    place: Place::Window,
    bindings: &[char('I')],
    help: HelpRow::Shared,
    action: |app| in_git(app).then_some(Action::Forge(ForgeAction::Issues)),
    available: in_git,
};
pub const SEARCH: Command = Command {
    id: "forge.search",
    name: "Search issues",
    place: Place::Issues,
    bindings: &[char('/')],
    help: HelpRow::Row(&["forge.search"], "Search the list of issues"),
    action: |app| in_issues(app).then_some(Action::Forge(ForgeAction::Search)),
    available: in_issues,
};

fn in_git(app: &App) -> bool {
    app.trees.get(app.selected).is_some_and(|w| w.tree.git)
}

pub fn in_issues(app: &App) -> bool {
    let tree = app.trees.get(app.selected);
    tree.is_some_and(|w| w.page() == Some(&Page::Issues))
}

impl ForgeAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Open(_) | Self::Unlink(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        let project = app.current().tree.project.clone();
        match self {
            Self::Pull => app.show_forge(Page::Pull)?,
            Self::PullOf(i) => {
                if i != app.selected {
                    app.switch(i)?;
                }
                app.show_forge(Page::Pull)?;
            }
            Self::Issues => app.show_forge(Page::Issues)?,
            Self::Issue(number) => app.show_forge(Page::Issue(number))?,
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
            Self::Start(number) => {
                let tree = app.current().tree.clone();
                app.prepare_worktree(tree, Reference::Number(number));
            }
            Self::Open(target) => {
                let address = app.address(target).ok_or("No page to open")?;
                // The address comes from the service.
                if subline_forge::text::address(&address).is_empty() {
                    return Err("No web address to open".into());
                }
                app.browse(&address)?;
            }
            Self::AddLink => app.add_link(),
            Self::Unlink(i) => {
                let root = app.current().tree.root.clone();
                let links = app.forge.pulls.links.get(&root);
                if let Some(link) = links.and_then(|l| l.get(i)).cloned() {
                    links::remove(&root, &link).map_err(|e| clean(&e.to_string()))?;
                    app.relink(root)?;
                }
            }
        }
        Ok(())
    }
}

/// The services answer at most this many in one request.
pub const MOST_ISSUES: u32 = 100;

impl App {
    /// Show a page of the forge in front. It takes the keys.
    pub fn show_forge(&mut self, page: Page) -> Result<(), String> {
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

    fn add_link(&mut self) {
        let root = self.current().tree.root.clone();
        self.overlay.open(Prompt {
            title: "Link an issue or a pull request".into(),
            note: "An address, #12, or !12 for a merge request".into(),
            field: Default::default(),
            button: "Link",
            run: Box::new(move |app, text| {
                let reference = Reference::parse(text)?;
                let link = match reference {
                    Reference::Address(link) => link,
                    // The page knows the repository from its last answer.
                    other => {
                        let project = &app.current().tree.project;
                        let known = app.forge.pulls.projects.get(project);
                        let repo = known.and_then(|p| p.repo.clone());
                        let missing = "The repository is not known yet. Use the whole address";
                        Link::resolve(other, || repo.ok_or(missing.into()))?
                    }
                };
                links::add(&root, link).map_err(|e| clean(&e.to_string()))?;
                app.relink(root.clone())?;
                Ok(Flow::Close)
            }),
        });
    }

    /// Show the stored links and look at what they add.
    fn relink(&mut self, root: PathBuf) -> Result<(), String> {
        let links = links::read(&root).map_err(|e| clean(&e.to_string()))?;
        let project = self.current().tree.project.clone();
        self.forge.pulls.links.insert(root, links);
        self.forge.pulls.hurry(&project);
        Ok(())
    }

    fn address(&self, target: Target) -> Option<String> {
        let tree = &self.current().tree;
        let change = || self.forge.pulls.change(&tree.project, &tree.root);
        Some(match target {
            Target::Pull => change()?.url.clone(),
            Target::Check(i) => change()?.checks.failing.get(i)?.url.clone(),
            Target::Link(i) => self.forge.pulls.links.get(&tree.root)?.get(i)?.url.clone(),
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

    /// What a click on a stored link does. A pull request and an issue of this
    /// project have a page here, and everything else opens in the browser.
    pub fn link_action(&self, i: usize, link: &Link) -> Action {
        let known = self.forge.pulls.projects.get(&self.current().tree.project);
        let here = known.and_then(|p| p.repo.as_ref()) == link.repo.as_ref();
        match link.number {
            Some(number) if here && link.what == What::Issue => {
                Action::Forge(ForgeAction::Issue(number))
            }
            Some(_) if link.what == What::Pull && link.repo.is_some() => {
                Action::Request(RequestAction::Link(i))
            }
            _ => Action::Forge(ForgeAction::Open(Target::Link(i))),
        }
    }

    pub fn prepare_worktree(&mut self, source: crate::projects::Tree, reference: Reference) {
        let form = crate::add::Form::new(source, self.stores.clone());
        self.overlay
            .open(start::Prepare::new(form, false, reference));
    }
}

#[cfg(test)]
mod tests;
