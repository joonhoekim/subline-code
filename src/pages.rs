//! The kinds of tabs. A new kind is a variant of `Page`, a file under `pages`
//! and one line in each match here. The compiler names a match that misses it.
//! Keys and buttons on a tab are commands and actions of its area.
mod blame;
mod branch;
mod commit;
mod conversation;
mod diff;
mod file;
mod history;
mod issue;
mod issues;
mod log;
mod past;
pub mod request;
pub mod requests;
mod resources;
mod saved;
mod search;
mod terminal;
mod tokens;

pub use conversation::Record;
#[cfg(test)]
pub use past::RESTS;
pub use saved::Saved;
pub use tokens::{dollars, short};

use crate::{
    Action, App, Worktree,
    app::{ForgeAction, RequestAction, ResourceAction},
    blame::Subject,
    changes::{
        self,
        load::{Scope, Target},
    },
    find::Text,
    forge::requests::Address,
    panes::Passive,
    sessions::Session,
    transcript::turns::Turn,
    ui::Layout,
    workspace::Tab,
};
use ratatui::{Frame, layout::Rect};
use std::path::PathBuf;

/// What a tab shows. Two tabs with equal pages are the same tab, so keep view
/// state such as a scroll position in `Tab` or in the area's own state.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    File(PathBuf),
    Terminal(u64),
    Diff(changes::Key),
    /// All changed files of a section.
    Review(Scope),
    Conversation(Record),
    /// The edits of one turn of a conversation.
    Turn(Turn),
    /// The issues of the project.
    Issues,
    Issue(u64),
    /// The pull request of the worktree.
    Pull,
    /// Any other pull request.
    Request(Address),
    /// The pull requests of the project, or of all projects.
    Requests,
    /// The log of a job, by the identity of the check.
    Log(Address, String),
    /// The checkout by its folder name, or empty for the worktree itself.
    Commit(PathBuf),
    /// The branch of a checkout, named the same way.
    Branch(PathBuf),
    /// The search of the worktree, which has one.
    Search,
    /// The commits of a checkout, by its folder name like `Commit`.
    History(PathBuf),
    /// A file with the commit of each line.
    Blame(Subject),
    /// All conversations of the agents on this machine.
    Past,
    /// The tokens they took.
    Tokens,
    /// What the sessions and worktrees of all projects use.
    Resources,
}

impl Page {
    /// What the Git reader loads for a diff.
    pub fn target(&self) -> Option<Target> {
        match self {
            Self::Diff(key) => Some(Target::File(key.clone())),
            Self::Review(scope) => Some(Target::All(scope.clone())),
            Self::Turn(turn) => Some(Target::Turn(turn.clone())),
            Self::File(_)
            | Self::Terminal(_)
            | Self::Conversation(_)
            | Self::Commit(_)
            | Self::Branch(_)
            | Self::Issues
            | Self::Issue(_)
            | Self::Pull
            | Self::Request(_)
            | Self::Requests
            | Self::Log(..)
            | Self::Past
            | Self::Tokens
            | Self::Resources
            | Self::Search
            | Self::History(_)
            | Self::Blame(_) => None,
        }
    }

    /// The label of the tab.
    pub fn title(&self, w: &Worktree) -> String {
        match self {
            Self::File(path) => file::title(path),
            Self::Terminal(id) => terminal::title(w, *id),
            Self::Diff(key) => diff::title(w, key),
            Self::Review(scope) => diff::review_title(scope),
            Self::Turn(_) => "± Turn".into(),
            Self::Commit(dir) => commit::title(dir),
            Self::Branch(dir) => branch::title(dir),
            Self::Conversation(record) => conversation::title(record),
            Self::Issues => "Issues".into(),
            Self::Issue(number) => format!("#{number}"),
            Self::Pull => "Pull request".into(),
            Self::Request(address) => address.short(),
            Self::Requests => "Pull requests".into(),
            Self::Log(address, _) => format!("Log {}", address.short()),
            Self::Search => search::title(w),
            Self::History(dir) => history::title(dir),
            Self::Blame(subject) => blame::title(subject),
            Self::Past => "Past conversations".into(),
            Self::Tokens => "Tokens".into(),
            Self::Resources => "Resources".into(),
        }
    }

    /// The longer name in the line above the page.
    pub fn heading(&self, w: &Worktree) -> String {
        match self {
            Self::File(path) => file::heading(w, path),
            Self::Terminal(id) => terminal::heading(w, *id),
            Self::Diff(key) => diff::heading(key),
            Self::Review(scope) => diff::review_heading(w, scope),
            Self::Turn(turn) => format!("Edits of one turn · {}", turn.kind.name()),
            Self::Commit(dir) => commit::heading(w, dir),
            Self::Branch(dir) => branch::heading(w, dir),
            Self::Conversation(record) => conversation::title(record),
            Self::Issues => "Issues".into(),
            Self::Issue(number) => format!("Issue #{number}"),
            Self::Pull => "Pull request".into(),
            Self::Request(address) => address.full(),
            Self::Requests => "Pull requests".into(),
            Self::Log(address, id) => log::heading(address, id),
            Self::Search => "Search in files".into(),
            Self::History(dir) => history::heading(w, dir),
            Self::Blame(subject) => blame::heading(subject),
            Self::Past => "Past conversations".into(),
            Self::Tokens => "Tokens and cost".into(),
            Self::Resources => "Resources of all projects".into(),
        }
    }

    /// Buttons at the right of the line above the page. Returns what is left
    /// of the line for the heading.
    pub fn controls(
        &self,
        f: &mut Frame,
        layout: &mut Layout,
        app: &App,
        index: usize,
        line: Rect,
    ) -> Rect {
        match self {
            Self::File(_) => file::controls(f, layout, app, index, line),
            Self::Terminal(id) => terminal::controls(f, layout, app, index, *id, line),
            Self::Conversation(_) => conversation::controls(f, layout, app, index, line),
            Self::Diff(_) | Self::Review(_) | Self::Turn(_) => {
                diff::controls(f, layout, app, index, line)
            }
            Self::Commit(_)
            | Self::Branch(_)
            | Self::Search
            | Self::History(_)
            | Self::Blame(_) => line,
            Self::Past => past::controls(f, layout, line),
            Self::Tokens => tokens::controls(f, layout, line),
            Self::Issues => issues::controls(f, layout, app, line),
            Self::Issue(number) => issue::controls(f, layout, app, *number, line),
            Self::Pull | Self::Request(_) => request::controls(f, layout, app, index, line),
            Self::Requests => requests::controls(f, layout, line),
            Self::Log(address, id) => log::controls(f, layout, app, index, (address, id), line),
            Self::Resources => resources::controls(f, layout, app, line),
        }
    }

    /// Draw tab `index` in `layout.body`.
    pub fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App, index: usize) {
        let area = layout.body;
        match self {
            Self::File(_) => file::draw(f, layout, app, index, area),
            Self::Terminal(id) => terminal::draw(f, app, index, *id, area),
            Self::Diff(_) | Self::Review(_) | Self::Turn(_) => {
                diff::draw(f, layout, app, index, area)
            }
            Self::Conversation(record) => conversation::draw(f, layout, app, index, record, area),
            Self::Commit(dir) => commit::draw(f, layout, app, index, dir, area),
            Self::Branch(_) => branch::draw(f, layout, app, index, area),
            Self::Issues => issues::draw(f, layout, app, area),
            Self::Issue(number) => issue::draw(f, layout, app, index, *number, area),
            Self::Pull | Self::Request(_) => request::draw(f, layout, app, index, area),
            Self::Requests => requests::draw(f, layout, app, area),
            Self::Log(address, id) => log::draw(f, app, index, (address, id), area),
            Self::Search => search::draw(f, layout, app, index, area),
            Self::History(dir) => history::draw(f, layout, app, index, dir, area),
            Self::Blame(subject) => blame::draw(f, layout, app, index, subject, area),
            Self::Past => past::draw(f, layout, app, index, area),
            Self::Tokens => tokens::draw(f, layout, app, area),
            Self::Resources => resources::draw(f, layout, app, area),
        }
    }

    /// Load the page as it becomes the active tab. To keep it current while
    /// it shows, add a background job.
    pub fn show(&self, app: &mut App, index: usize) -> Result<(), String> {
        match self {
            Self::File(path) => file::show(app, index, path),
            Self::Diff(_) | Self::Review(_) | Self::Turn(_) => diff::show(app),
            Self::Commit(dir) => {
                app.show_commit(dir);
                Ok(())
            }
            Self::History(dir) => {
                history::show(app, dir);
                Ok(())
            }
            Self::Terminal(_) | Self::Conversation(_) | Self::Search | Self::Blame(_) => Ok(()),
            Self::Branch(dir) => {
                app.show_branch(dir);
                Ok(())
            }
            Self::Past | Self::Tokens => Ok(()),
            Self::Issues | Self::Issue(_) | Self::Pull | Self::Resources => Ok(()),
            Self::Request(_) | Self::Requests | Self::Log(..) => Ok(()),
        }
    }

    /// The contents for a visible pane that is not the active one. None when
    /// drawing needs nothing but the page itself.
    pub fn beside(&self, tab: &Tab) -> Option<Result<Passive, String>> {
        match self {
            Self::File(path) => Some(file::beside(path, tab)),
            Self::Terminal(_) => Some(Ok(Passive::Terminal(Box::default()))),
            Self::Diff(_)
            | Self::Review(_)
            | Self::Turn(_)
            | Self::Conversation(_)
            | Self::Commit(_)
            | Self::Branch(_)
            | Self::Search
            | Self::History(_)
            | Self::Blame(_)
            | Self::Past
            | Self::Tokens
            | Self::Issues
            | Self::Issue(_)
            | Self::Resources
            | Self::Request(_)
            | Self::Requests
            | Self::Log(..)
            | Self::Pull => None,
        }
    }

    /// What a search in the page reads, when the page has text to search.
    pub fn text<'a>(&self, app: &'a App, index: usize) -> Option<&'a dyn Text> {
        match self {
            Self::File(_) => file::text(app, index),
            Self::Terminal(_)
            | Self::Diff(_)
            | Self::Review(_)
            | Self::Turn(_)
            | Self::Conversation(_)
            | Self::Commit(_)
            | Self::History(_)
            | Self::Blame(_)
            | Self::Branch(_)
            | Self::Past
            | Self::Tokens
            | Self::Search => None,
            Self::Issues | Self::Issue(_) | Self::Pull | Self::Resources => None,
            Self::Request(_) | Self::Requests | Self::Log(..) => None,
        }
    }

    /// Scroll tab `index`, active or not, by rows.
    pub fn scroll(&self, app: &mut App, index: usize, height: u16, delta: i32) {
        match self {
            Self::File(_) => file::scroll(app, index, delta),
            Self::Terminal(_) => terminal::scroll(app, index, delta),
            Self::Diff(_) | Self::Review(_) | Self::Turn(_) => diff::scroll(app, index, delta),
            Self::Conversation(record) => conversation::scroll(app, record, delta),
            Self::Commit(dir) => commit::scroll(app, dir, delta),
            Self::Branch(_) => branch::scroll(app, index, delta),
            Self::Issues => issues::scroll(app, delta),
            Self::Issue(number) => issue::scroll(app, index, *number, height, delta),
            Self::Pull | Self::Request(_) => request::scroll(app, index, height, delta),
            Self::Requests => requests::scroll(app, delta),
            Self::Log(address, id) => log::scroll(app, index, (address, id), delta),
            Self::Search => search::scroll(app, delta),
            Self::History(dir) => history::scroll(app, dir, delta),
            Self::Blame(subject) => blame::scroll(app, subject, delta),
            Self::Past => past::scroll(app, delta),
            Self::Tokens => tokens::scroll(app, delta),
            Self::Resources => app.resources.list.scroll(delta),
        }
    }

    /// What identifies the page in a saved layout. None leaves the tab out.
    pub fn save(&self, w: &Worktree) -> Option<Saved> {
        match self {
            Self::File(path) => file::save(w, path),
            Self::Terminal(id) => terminal::save(w, *id),
            Self::Diff(key) => diff::save(key),
            Self::Review(scope) => diff::save_review(scope),
            Self::Commit(dir) => commit::save(dir),
            Self::Conversation(_) | Self::Search | Self::Resources | Self::Blame(_) => None,
            Self::History(dir) => history::save(dir),
            Self::Branch(dir) => branch::save(dir),
            Self::Log(..) => None,
            Self::Request(address) => Some(Saved::Request(address.clone())),
            Self::Requests => Some(Saved::Requests {}),
            Self::Turn(_) => None,
            Self::Past => Some(Saved::Past {}),
            Self::Tokens => Some(Saved::Tokens {}),
            Self::Issues => Some(Saved::Issues {}),
            Self::Issue(number) => Some(Saved::Issue { number: *number }),
            Self::Pull => Some(Saved::Pull {}),
        }
    }

    /// What ↑ and ↓ do on the page itself. None leaves them to the sidebar.
    pub fn step(&self, app: &App, delta: i32) -> Option<Action> {
        match self {
            Self::Issues => Some(Action::Forge(ForgeAction::Step(delta))),
            Self::Branch(_) => branch::step(app, delta),
            Self::Requests => Some(Action::Request(RequestAction::Row(delta))),
            Self::Pull | Self::Request(_) => {
                let tab = app.current().active?;
                Some(Action::Request(RequestAction::Step(tab, delta)))
            }
            Self::Resources => Some(Action::Resources(ResourceAction::Step(delta))),
            _ => None,
        }
    }

    /// What Enter does on the page itself.
    pub fn enter(&self, app: &App) -> Option<Action> {
        match self {
            Self::Branch(_) => branch::enter(app),
            Self::Pull | Self::Request(_) => request::enter(app),
            Self::Requests => {
                let name = requests::name(requests::selected(app)?);
                Some(Action::Request(RequestAction::Open(name)))
            }
            Self::Issues => issues::selected(app).map(|n| Action::Forge(ForgeAction::Issue(n))),
            Self::Resources => Some(Action::Resources(ResourceAction::Enter)),
            _ => None,
        }
    }
}

impl Saved {
    /// None when the target no longer exists. The tab is then skipped.
    pub fn restore(&self, w: &mut Worktree, sessions: &[Session]) -> Option<Page> {
        match self {
            Self::File(path) => file::restore(w, path),
            Self::Terminal { id, identity } => terminal::restore(w, sessions, *id, identity),
            Self::Diff { path, section } => diff::restore(path, section),
            Self::Review(scope) => diff::restore_review(scope),
            Self::Issues {} => w.tree.git.then_some(Page::Issues),
            Self::Issue { number } => w.tree.git.then_some(Page::Issue(*number)),
            Self::Pull {} => w.tree.git.then_some(Page::Pull),
            Self::Requests {} => w.tree.git.then_some(Page::Requests),
            Self::Request(address) => address.valid().then(|| Page::Request(address.clone())),
            Self::Past {} => Some(Page::Past),
            Self::Tokens {} => Some(Page::Tokens),
            Self::Commit(dir) => commit::restore(w, dir),
            Self::History(dir) => history::restore(dir),
            Self::Branch(dir) => branch::restore(w, dir),
            Self::Unknown(_) => None,
        }
    }
}
