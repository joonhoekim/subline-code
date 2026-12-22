//! Pull requests: the page of one, the list, and what the user sends.
use super::*;

use crate::{
    forge::{
        compose::{Composer, Field, Preparing, What},
        requests::{Address, Place, tag},
    },
    pages::request,
    widgets::{Ask, Prompt},
};
use overlay::Flow;
use subline_forge::{
    Act, Pull, Reference, Subject,
    act::Order,
    change::{Outcome, Role, State},
    issue::Which,
    pull::{Fate, Gate},
};

/// The first value names the tab, and a second one a thread or a job by its
/// `tag`, so that an answer that arrives meanwhile moves nothing below a
/// click.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RequestAction {
    // The list.
    List,
    Open(u64),
    /// A pull request among the links of the worktree.
    Link(usize),
    Row(i32),
    Which(Which),
    Role(Role),
    Everywhere,
    Search,
    More,
    // One pull request.
    Step(usize, i32),
    Turn(usize, u64),
    Files(usize),
    Browser(usize),
    Web(usize, u64),
    Log(usize, u64),
    WholeLog(usize),
    Create,
    Comment(usize),
    Reply(usize, u64),
    Resolve(usize, u64, bool),
    Rerun(usize, u64),
    RerunFailed(usize),
    Ready(usize),
    Close(usize),
    Reopen(usize),
    Merge(usize),
    CancelAuto(usize),
    Dismiss(usize),
    Worktree(usize),
    // The dialog for texts handles this one.
    Field(Field),
}

pub const LIST: Command = Command {
    id: "requests.list",
    name: "Pull requests of the project",
    place: crate::keys::Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| in_git(app).then_some(Action::Request(RequestAction::List)),
    available: in_git,
};

fn in_git(app: &App) -> bool {
    app.trees.get(app.selected).is_some_and(|w| w.tree.git)
}

impl RequestAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Browser(_) | Self::Web(..))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        let project = app.current().tree.project.clone();
        match self {
            Self::List => app.show_forge(Page::Requests)?,
            Self::Open(name) => {
                let list = app.forge.requests.list(&project);
                let mut rows = list.rows.iter().map(|(address, _)| address);
                let at = rows.position(|a| crate::pages::requests::name(a) == name);
                if let Some(at) = at {
                    list.list.select(at);
                    let address = list.rows[at].0.clone();
                    app.show_forge(Page::Request(address))?;
                }
            }
            Self::Link(i) => {
                let links = app.forge.pulls.links.get(&app.current().tree.root);
                let link = links.and_then(|l| l.get(i));
                let (repo, number) = link
                    .and_then(|l| Some((l.repo.clone()?, l.number?)))
                    .ok_or("The link is not there any more")?;
                let own = app.own_request(app.selected);
                let address = Address { repo, number };
                let page = if own.as_ref() == Some(&address) {
                    Page::Pull
                } else {
                    Page::Request(address)
                };
                app.show_forge(page)?;
            }
            Self::Row(delta) => {
                let list = app.forge.requests.list(&project);
                list.list.step(delta as isize, list.rows.len());
            }
            Self::Which(which) => {
                let list = app.forge.requests.list(&project);
                list.ask(|l| l.query.which = which);
            }
            Self::Role(role) => {
                let list = app.forge.requests.list(&project);
                list.ask(|l| l.query.role = role);
            }
            Self::Everywhere => {
                let list = app.forge.requests.list(&project);
                list.ask(|l| l.everywhere = !l.everywhere);
            }
            Self::More => {
                let list = app.forge.requests.list(&project);
                let at = list.list.index;
                let most = crate::pages::requests::MOST;
                list.ask(|l| l.query.limit = (l.query.limit * 2).min(most));
                list.list.select(at);
            }
            Self::Search => app.search_requests(),
            Self::Create => app.create_request(false)?,
            Self::Step(tab, delta) => request::step(app, tab, delta),
            Self::Field(_) => {}
            Self::Dismiss(tab) => {
                let place = app.place(tab);
                app.forge.requests.reports.remove(&place);
            }
            Self::Turn(tab, part) => {
                if let Some(address) = app.request_at(tab)
                    && let Some(detail) = app.forge.requests.details.get_mut(&address)
                    && !detail.turned.remove(&part)
                {
                    detail.turned.insert(part);
                }
            }
            Self::Files(tab) => {
                let address = app.known(tab)?.0;
                let scope = crate::changes::load::Scope {
                    dir: PathBuf::new(),
                    set: crate::changes::load::Set::Pull(address),
                };
                app.show_forge(Page::Review(scope))?;
            }
            Self::Browser(tab) => {
                let url = app.known(tab)?.1.change.url.clone();
                app.open_url(&url)?;
            }
            Self::Web(tab, job) => {
                let url = app.job(tab, job)?.1.url.clone();
                app.open_url(&url)?;
            }
            Self::Log(tab, job) => {
                let (address, job) = app.job(tab, job)?;
                app.show_forge(Page::Log(address, job.id))?;
            }
            Self::WholeLog(tab) => app.turn_log(tab),
            Self::Worktree(tab) => app.request_worktree(tab)?,
            Self::Comment(tab) => {
                let (address, pull) = app.known(tab)?;
                let heading = format!("Comment on {}", address.full());
                let context = vec![pull.change.title.clone()];
                app.compose(What::Comment, address, pull, heading, context)?;
            }
            Self::Reply(tab, thread) => {
                let (address, pull) = app.known(tab)?;
                let mut threads = pull.threads.iter();
                let thread = threads.find(|t| tag(&t.id) == thread);
                let thread = thread.ok_or("The thread is not there any more")?;
                let heading = format!("Reply in {}", address.full());
                let context = request::context(thread);
                let what = What::Reply {
                    thread: thread.id.clone(),
                };
                app.compose(what, address, pull, heading, context)?;
            }
            Self::Resolve(tab, thread, resolved) => {
                let (address, pull) = app.known(tab)?;
                let mut threads = pull.threads.iter();
                let thread = threads.find(|t| tag(&t.id) == thread);
                let thread = thread.ok_or("The thread is not there any more")?;
                let act = Act::Resolve {
                    thread: thread.id.clone(),
                    resolved,
                };
                app.transmit(address, &pull, act)?;
            }
            Self::Rerun(tab, job) => {
                let (address, job) = app.job(tab, job)?;
                let handle = job.handle.ok_or("The service cannot run it again")?;
                let act = Act::Rerun {
                    repo: handle.repo,
                    job: handle.job,
                };
                let items = vec![job.name];
                app.confirm(
                    address,
                    act,
                    "Run this job again?",
                    ('r', "Run again"),
                    items,
                )?;
            }
            Self::RerunFailed(tab) => {
                let (address, pull) = app.known(tab)?;
                let (repo, run, names) =
                    request::failed_run(&pull).ok_or("No failed run of several jobs")?;
                let act = Act::RerunFailed { repo, run };
                app.confirm(
                    address,
                    act,
                    "Run the failed jobs again?",
                    ('r', "Run again"),
                    names,
                )?;
            }
            Self::Ready(tab) => {
                let address = app.known(tab)?.0;
                let title = "Mark it as ready for review?";
                app.confirm(address, Act::Ready, title, ('m', "Mark ready"), vec![])?;
            }
            Self::Close(tab) => {
                let address = app.known(tab)?.0;
                let title = "Close it without merging?";
                app.confirm(address, Act::Close, title, ('c', "Close it"), vec![])?;
            }
            Self::Reopen(tab) => {
                let address = app.known(tab)?.0;
                let title = "Open it again?";
                app.confirm(address, Act::Reopen, title, ('o', "Reopen"), vec![])?;
            }
            Self::CancelAuto(tab) => {
                let (address, pull) = app.known(tab)?;
                let act = Act::CancelAuto {
                    queue: pull.merge.queued,
                };
                let title = "Stop the automatic merge?";
                app.confirm(address, act, title, ('s', "Stop"), vec![])?;
            }
            Self::Merge(tab) => {
                let (address, pull) = app.known(tab)?;
                app.ask_merge(address, pull, None);
            }
        }
        Ok(())
    }
}

impl App {
    /// Open the dialog for a new pull request, perhaps with a draft on its way.
    pub fn create_request(&mut self, draft: bool) -> Result<(), String> {
        let root = self.current().tree.root.clone();
        self.forge.requests.free(&Place::New(root.clone()))?;
        self.hands.look();
        let programs = self.forge.requests.programs.clone();
        self.overlay.open(Preparing::new(&root, programs, draft));
        Ok(())
    }

    /// What a tab sends its changes about.
    pub fn place(&self, tab: usize) -> Place {
        match self.request_at(tab) {
            Some(address) => Place::Request(address),
            None => Place::New(self.current().tree.root.clone()),
        }
    }

    /// The pull request of a tab, once the service has described it.
    pub fn known(&self, tab: usize) -> Result<(Address, Pull), String> {
        let address = self.request_at(tab).ok_or("No pull request here")?;
        let pull = self.forge.requests.pull(&address).cloned();
        let pull = pull.ok_or("Still asking the service. Try again in a moment")?;
        Ok((address, pull))
    }

    fn job(&self, tab: usize, job: u64) -> Result<(Address, subline_forge::pull::Job), String> {
        let (address, pull) = self.known(tab)?;
        let mut jobs = pull.jobs.into_iter();
        let job = jobs.find(|j| tag(&j.id) == job);
        Ok((
            address,
            job.ok_or("This check was replaced by a newer one")?,
        ))
    }

    /// The worktree that has this pull request.
    pub fn holder_of(&self, address: &Address) -> Option<usize> {
        (0..self.trees.len()).find(|i| self.own_request(*i).as_ref() == Some(address))
    }

    fn compose(
        &mut self,
        what: What,
        address: Address,
        pull: Pull,
        heading: String,
        context: Vec<String>,
    ) -> Result<(), String> {
        let client = address.client(&self.forge.requests.programs);
        let subject = Subject::of(&pull);
        let place = Place::Request(address);
        // The text that is on its way would stand here again.
        self.forge.requests.free(&place)?;
        let form = Composer::new(self, what, place, (client, subject), heading, context);
        self.overlay.open(form);
        Ok(())
    }

    fn transmit(&mut self, address: Address, pull: &Pull, act: Act) -> Result<(), String> {
        let client = address.client(&self.forge.requests.programs);
        self.send_change(
            Place::Request(address),
            client,
            Subject::of(pull),
            act,
            None,
        )
    }

    /// Ask before `act`. The dialog names what it is about. Enter pressed the
    /// button on the page, so a second Enter does not answer here.
    fn confirm(
        &mut self,
        address: Address,
        act: Act,
        title: &str,
        choice: (char, &'static str),
        items: Vec<String>,
    ) -> Result<(), String> {
        let pull = self.forge.requests.pull(&address).cloned();
        let pull = pull.ok_or("Still asking the service")?;
        let mut all = vec![format!("{}  {}", address.short(), pull.change.title)];
        all.extend(items);
        let note = address.full();
        let ask = Ask::new(title, note, all, vec![choice], move |app, choice| {
            if choice.is_some() {
                app.transmit(address, &pull, act)?;
            }
            Ok(true)
        });
        self.overlay.open(ask);
        Ok(())
    }

    /// The question before a merge: how, what is missing, and what happens to
    /// the branch. `delete` is the user's choice where there is one.
    fn ask_merge(&mut self, address: Address, pull: Pull, delete: Option<bool>) {
        let merge = &pull.merge;
        let change = &pull.change;
        let later = merge.gate == Gate::Shut;
        let mut text = vec![
            change.title.clone(),
            format!("{} into {}", change.branch, change.base),
            String::new(),
        ];
        match merge.gate {
            Gate::Open => text.push("Nothing is missing".into()),
            Gate::Unknown => text.push("The service is still checking whether it can merge".into()),
            Gate::Shut => {
                text.push("It is merged by the service once it has:".into());
                text.extend(merge.needs.iter().map(|n| format!("  · {n}")));
            }
        }
        for (outcome, word) in [(Outcome::Failed, "Failed"), (Outcome::Pending, "Running")] {
            let jobs = pull.jobs.iter();
            let jobs = jobs.filter(|j| j.outcome == outcome && !j.required);
            let names: Vec<_> = jobs.map(|j| j.name.as_str()).collect();
            if !names.is_empty() && !later {
                text.push(format!("{word}, but not required: {}", names.join(", ")));
            }
        }
        if pull.change.unresolved > 0 && !later {
            text.push(format!("{} threads are not resolved", change.unresolved));
        }
        text.push(String::new());
        let queue = merge.queue && !later;
        let delete = delete.or(match merge.branch {
            Fate::Choice(on) => Some(on),
            _ => None,
        });
        let gone = match merge.branch {
            Fate::Deleted => true,
            Fate::Stays => false,
            Fate::Choice(_) => delete == Some(true),
        };
        text.push(if gone {
            format!("The service deletes {} there afterwards", change.branch)
        } else {
            format!("{} stays on the service", change.branch)
        });
        if queue {
            text.push("The merge queue decides how it is merged".into());
        } else if merge.auto && later {
            text.push("It goes ahead without asking again".into());
        }
        let mut choices: Vec<(char, &'static str)> = if queue {
            vec![('q', "Add to queue")]
        } else {
            let methods = merge.methods.iter().map(|m| match m {
                subline_forge::pull::Method::Merge => ('m', "Merge"),
                subline_forge::pull::Method::Squash => ('s', "Squash"),
                subline_forge::pull::Method::Rebase => ('r', "Rebase"),
            });
            methods.collect()
        };
        let ways = choices.len();
        if let Some(delete) = delete {
            choices.push(('d', if delete { "Keep it" } else { "Delete it" }));
        }
        let title = if later {
            format!("Merge {} when it is ready?", address.short())
        } else {
            format!("Merge {}?", address.short())
        };
        let note = address.full();
        self.overlay
            .open(Ask::new(title, note, text, choices, move |app, choice| {
                let Some(choice) = choice else {
                    return Ok(true);
                };
                if choice >= ways {
                    app.ask_merge(address, pull, delete.map(|d| !d));
                    return Ok(true);
                }
                let order = Order {
                    method: pull.merge.methods[choice],
                    head: pull.change.head.clone(),
                    delete_branch: delete,
                    queue,
                    base: pull.change.base.clone(),
                };
                let act = if later {
                    Act::Auto(order)
                } else {
                    Act::Merge(order)
                };
                app.transmit(address, &pull, act)?;
                Ok(true)
            }));
    }

    fn search_requests(&mut self) {
        let project = self.current().tree.project.clone();
        let typed = self.forge.requests.list(&project).typed.as_str().into();
        self.overlay.open(Prompt {
            title: "Search pull requests".into(),
            note: "Words in the title or the text. Empty shows all.".into(),
            field: typed,
            button: "Search",
            run: Box::new(move |app, text| {
                let list = app.forge.requests.list(&project);
                text.clone_into(&mut list.typed);
                list.ask(|l| l.query.words = text.trim().to_owned());
                Ok(Flow::Close)
            }),
        });
    }

    fn open_url(&mut self, url: &str) -> Result<(), String> {
        // The address comes from the service.
        if subline_forge::text::address(url).is_empty() {
            return Err("No web address to open".into());
        }
        self.browse(url)
    }

    /// Show all lines or only the ones around the failure, without moving the
    /// line at the top.
    fn turn_log(&mut self, tab: usize) {
        let Page::Log(address, id) = &self.current().tabs[tab].page else {
            return;
        };
        let key = (address.clone(), id.clone());
        let Some(view) = self.forge.requests.logs.get_mut(&key) else {
            return;
        };
        let Some(log) = &view.log else { return };
        let start = log.excerpt().start;
        view.all = !view.all;
        let all = view.all;
        let top = &mut self.current_mut().tabs[tab].top;
        *top = if all {
            *top + start
        } else {
            top.saturating_sub(start)
        };
    }

    /// Go to the worktree of the pull request, or offer to create one.
    fn request_worktree(&mut self, tab: usize) -> Result<(), String> {
        let (address, pull) = self.known(tab)?;
        if let Some(i) = self.holder_of(&address) {
            self.switch(i)?;
            return self.show_forge(Page::Pull);
        }
        // The commits have to come from the same repository.
        let owner = |w: &Worktree| {
            let project = self.forge.pulls.projects.get(&w.tree.project);
            project.and_then(|p| p.repo.as_ref()) == Some(&address.repo)
        };
        let source = self.trees.iter().find(|w| w.tree.git && owner(w));
        let source = source.unwrap_or_else(|| self.current()).tree.clone();
        let reference = Reference::parse(&pull.change.url)?;
        self.prepare_worktree(source, reference);
        Ok(())
    }

    /// Whether the worktree at `i` has served its purpose.
    pub fn is_finished(&self, i: usize, pull: &Pull) -> bool {
        let tree = &self.trees[i].tree;
        let project = self.forge.pulls.projects.get(&tree.project);
        pull.change.state == State::Merged
            && worktrees::linked(tree)
            && project.is_some_and(|p| p.done.contains(&tree.root))
    }
}

#[cfg(test)]
mod tests;
