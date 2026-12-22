//! Pull requests in full: the ones open in tabs, lists over repositories,
//! logs, diffs, and what the user sends to them.
use super::{drafts::Drafts, issues::Schedule};
use crate::{
    App, Page,
    background::{Job, Pace},
    changes::{
        load::{self, Loaded, Scope, Set, Target},
        patch::{Hash, Patch, shape::Shape},
    },
    diff,
    pages::request,
    widgets::List,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash as _, Hasher},
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};
use subline_forge::{
    Act, Change, Client, Log, Problem, Programs, Pull, Repo, Sent, Subject,
    change::{Outcome, Query, Role},
    clock,
    pull::Gate,
};

/// Seconds between requests while checks run or the service still thinks.
const RUNNING: u64 = 30;
/// Repositories of one list.
const REPOS: usize = 50;

/// A pull request, whichever checkout shows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    pub repo: Repo,
    pub number: u64,
}

impl Address {
    /// `change` as `host` knows it.
    pub fn of(host: &Repo, change: &Change) -> Self {
        Self {
            repo: Repo {
                path: change.repo.clone(),
                ..host.clone()
            },
            number: change.number,
        }
    }

    pub fn client(&self, programs: &Programs) -> Client {
        Client {
            repo: self.repo.clone(),
            explicit: true,
            programs: programs.clone(),
        }
    }

    /// `#7`, or `!7` on GitLab.
    pub fn short(&self) -> String {
        format!("{}{}", self.repo.kind.sign(), self.number)
    }

    /// Where something is sent, for a dialog.
    pub fn full(&self) -> String {
        format!("{}{} on {}", self.repo.path, self.short(), self.repo.host)
    }

    /// A saved layout names it, and the parts become arguments of programs.
    pub fn valid(&self) -> bool {
        let part = |text: &str, more: &str| {
            !text.is_empty()
                && !text.starts_with(['-', '/', '.'])
                && !text.contains("..")
                && text
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
        };
        part(&self.repo.host, "-.:") && part(&self.repo.path, "-._/") && self.number > 0
    }
}

/// A name of the service as a value that an action can carry. Positions would
/// point to something else after the next answer.
pub fn tag(id: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    hash.finish()
}

/// Wrapped texts by their contents and width.
type Wrapped = RefCell<HashMap<(u64, u16), Rc<Vec<String>>>>;

#[derive(Default)]
pub struct Detail {
    pub pull: Option<Pull>,
    pub checked: Option<u64>,
    pub problem: Option<Problem>,
    pub schedule: Schedule,
    /// Changes that were sent. An answer asked for before the last one shows
    /// what was there before it.
    pub sent: u32,
    /// Parts the user opened or closed against their default.
    pub turned: HashSet<u64>,
    pub wrapped: Wrapped,
}

#[derive(Default)]
pub struct JobLog {
    pub log: Option<Log>,
    pub problem: Option<Problem>,
    /// Show all lines and not only those around the failure.
    pub all: bool,
    asked: bool,
}

#[derive(Default)]
pub struct Listing {
    pub query: Query,
    /// All registered projects, not only the selected one.
    pub everywhere: bool,
    pub typed: String,
    pub rows: Vec<(Address, Change)>,
    pub list: List,
    pub checked: Option<u64>,
    /// Failures by the repository or host they are about.
    pub problems: Vec<(String, Problem)>,
    pub schedule: Schedule,
}

impl Listing {
    /// Show something else. The rows stay until the answer arrives.
    pub fn ask(&mut self, change: impl FnOnce(&mut Self)) {
        let old = (self.query.clone(), self.everywhere);
        change(self);
        if (&self.query, self.everywhere) != (&old.0, old.1) {
            self.checked = None;
            self.problems.clear();
            self.list.reset(0);
            self.schedule.restart();
        }
    }
}

/// What a change is about: a pull request, or the one that a checkout does
/// not have yet.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Request(Address),
    New(PathBuf),
}

/// What happened to the last change.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub good: bool,
    pub text: String,
}

struct Sending {
    place: Place,
    project: PathBuf,
    act: Act,
    /// What a number starts with.
    sign: char,
    /// The name of the text to forget once it arrived.
    draft: Option<String>,
    answer: Receiver<Sent>,
}

struct DiffState {
    head: Option<String>,
    hide_space: bool,
    due: u64,
}

pub struct Requests {
    /// Tests put stand-ins here.
    pub programs: Programs,
    pub details: HashMap<Address, Detail>,
    pub logs: HashMap<(Address, String), JobLog>,
    pub lists: HashMap<PathBuf, Listing>,
    pub reports: HashMap<Place, Report>,
    pub drafts: Drafts,
    /// The button of the active page that Enter presses.
    pub cursor: Option<crate::Action>,
    sending: Vec<Sending>,
    diffs: HashMap<(PathBuf, Address), DiffState>,
}

impl Default for Requests {
    fn default() -> Self {
        let mut programs = Programs::default();
        if cfg!(test) {
            // A test never reaches the user's own account.
            programs.gh = "/nonexistent/gh".into();
            programs.glab = "/nonexistent/glab".into();
        }
        Self {
            programs,
            details: HashMap::new(),
            logs: HashMap::new(),
            lists: HashMap::new(),
            reports: HashMap::new(),
            drafts: Drafts::default(),
            cursor: None,
            sending: vec![],
            diffs: HashMap::new(),
        }
    }
}

impl Requests {
    pub fn refresh(&mut self) {
        let details = self.details.values_mut().map(|d| &mut d.schedule);
        let lists = self.lists.values_mut().map(|l| &mut l.schedule);
        details.chain(lists).for_each(Schedule::restart);
        // A failure is worth another try. What arrived does not change.
        self.logs.retain(|_, l| l.log.is_some());
        self.diffs.values_mut().for_each(|d| d.due = 0);
    }

    pub fn pull(&self, address: &Address) -> Option<&Pull> {
        self.details.get(address)?.pull.as_ref()
    }

    pub fn running(&self, place: &Place) -> Option<&'static str> {
        let running = self.sending.iter().find(|s| s.place == *place);
        running.map(|s| s.act.doing())
    }

    /// Only one change of a pull request is on its way at a time.
    pub fn free(&self, place: &Place) -> Result<(), String> {
        match self.running(place) {
            Some(doing) => Err(format!("Wait for the last change ({doing})")),
            None => Ok(()),
        }
    }

    pub fn busy(&self) -> bool {
        !self.sending.is_empty()
    }
}

/// A change that left keeps running with its program for a while, so that
/// closing the window does not cut it off half way.
impl Drop for Requests {
    fn drop(&mut self) {
        let end = Instant::now() + Duration::from_secs(10);
        for sending in std::mem::take(&mut self.sending) {
            let left = end.saturating_duration_since(Instant::now());
            let Ok(sent) = sending.answer.recv_timeout(left) else {
                continue;
            };
            // Nobody reads an error here. The text says it the next time.
            let _ = sending.draft.map(|name| self.drafts.settle(&name, &sent));
        }
    }
}

impl App {
    /// Forget what no tab shows. Unsent texts stay.
    pub fn prune_requests(&mut self) {
        let requests = &self.forge.requests;
        if requests.details.is_empty() && requests.logs.is_empty() && requests.diffs.is_empty() {
            return;
        }
        let mut open = HashSet::new();
        for (i, w) in self.trees.iter().enumerate() {
            for tab in &w.tabs {
                open.extend(match &tab.page {
                    Page::Pull => self.own_request(i),
                    Page::Request(a) | Page::Log(a, _) => Some(a.clone()),
                    Page::Review(scope) => pull_of(scope).cloned(),
                    _ => None,
                });
            }
        }
        let requests = &mut self.forge.requests;
        requests.details.retain(|a, _| open.contains(a));
        requests.logs.retain(|(a, _), _| open.contains(a));
        requests.diffs.retain(|(_, a), _| open.contains(a));
    }

    /// Send a change, which the user just agreed to. The same one does not
    /// go out again while it is on its way.
    pub fn send_change(
        &mut self,
        place: Place,
        client: Client,
        subject: Subject,
        act: Act,
        draft: Option<String>,
    ) -> Result<(), String> {
        self.forge.requests.free(&place)?;
        let held = request::hold(self);
        let (send, answer) = mpsc::channel();
        let request = act.clone();
        let sign = client.repo.kind.sign();
        thread::spawn(move || send.send(client.act(&subject, &request)));
        self.forge.requests.reports.remove(&place);
        let project = self.current().tree.project.clone();
        self.forge.requests.sending.push(Sending {
            place,
            project,
            act,
            sign,
            draft,
            answer,
        });
        held.restore(self);
        Ok(())
    }

    pub fn poll_changes(&mut self) -> bool {
        let mut done = vec![];
        self.forge.requests.sending.retain_mut(|sending| {
            let sent = match sending.answer.try_recv() {
                Ok(sent) => sent,
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => Sent::Unknown {
                    problem: Problem::Other("The request stopped".into()),
                    looked: false,
                },
            };
            done.push((
                sending.place.clone(),
                sending.project.clone(),
                sending.act.clone(),
                sending.sign,
                sending.draft.clone(),
                sent,
            ));
            false
        });
        if done.is_empty() {
            return false;
        }
        let held = request::hold(self);
        for (place, project, act, sign, draft, sent) in done {
            let requests = &mut self.forge.requests;
            if let Some(name) = draft
                && let Err(error) = requests.drafts.settle(&name, &sent)
            {
                self.error = Some(error);
            }
            let report = match sent.message() {
                None => Report {
                    good: true,
                    text: match &sent {
                        Sent::Done(Some(number)) => format!("{} {sign}{number}", act.done()),
                        _ => act.done().into(),
                    },
                },
                Some(text) => {
                    self.error = Some(text.clone());
                    Report { good: false, text }
                }
            };
            requests.reports.insert(place.clone(), report);
            if let Place::Request(address) = &place
                && let Some(detail) = requests.details.get_mut(address)
            {
                detail.sent += 1;
                detail.schedule.restart();
            }
            let lists = requests.lists.values_mut();
            lists.for_each(|l| l.schedule.restart());
            self.forge.pulls.hurry(&project);
        }
        held.restore(self);
        true
    }

    /// The pull request that tab `index` shows, if the tab has one.
    pub fn request_at(&self, index: usize) -> Option<Address> {
        let w = self.trees.get(self.selected)?;
        match &w.tabs.get(index)?.page {
            Page::Pull => self.own_request(self.selected),
            Page::Request(address) | Page::Log(address, _) => Some(address.clone()),
            Page::Review(scope) => pull_of(scope).cloned(),
            _ => None,
        }
    }

    /// The pull request of a worktree.
    pub fn own_request(&self, tree: usize) -> Option<Address> {
        let tree = &self.trees.get(tree)?.tree;
        let project = self.forge.pulls.projects.get(&tree.project)?;
        let change = project.changes.get(&tree.root)?;
        Some(Address::of(project.repo.as_ref()?, change))
    }
}

/// The pull request whose changes a review shows.
pub fn pull_of(scope: &Scope) -> Option<&Address> {
    match &scope.set {
        Set::Pull(address) => Some(address),
        _ => None,
    }
}

enum What {
    One(Address, u32),
    List {
        project: PathBuf,
        query: Query,
        everywhere: bool,
        roots: Vec<PathBuf>,
    },
}

/// Reads the page of a pull request or a list, whichever is due.
pub struct RequestJob(What, Programs);

type Found = (Vec<(Address, Change)>, Vec<(String, Problem)>);

pub enum RequestUpdate {
    One(Address, u32, Box<Result<Pull, Problem>>),
    List(PathBuf, Query, bool, Found),
}

impl Job for RequestJob {
    type Reply = RequestUpdate;
    const PACE: Pace = Pace::fixed(Duration::from_millis(200));

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let now = clock::now();
        let state = &app.forge.requests;
        crate::sync::panes(app).find_map(|(i, page)| {
            if *page != Page::Requests {
                let address = app.request_at(i)?;
                let detail = state.details.get(&address);
                let due = detail.is_none_or(|d| d.schedule.is_due(now));
                let sent = detail.map_or(0, |d| d.sent);
                return due.then(|| Self(What::One(address, sent), state.programs.clone()));
            }
            let project = &w.tree.project;
            let list = state.lists.get(project);
            if !list.is_none_or(|l| l.schedule.is_due(now)) {
                return None;
            }
            let everywhere = list.is_some_and(|l| l.everywhere);
            let mut roots = vec![w.tree.root.clone()];
            if everywhere {
                let mut seen = HashSet::from([project]);
                let others = app.trees.iter().map(|w| &w.tree).filter(|t| t.git);
                let others = others.filter(|t| seen.insert(&t.project));
                roots.extend(others.map(|t| t.root.clone()).take(REPOS - 1));
            }
            let what = What::List {
                project: project.clone(),
                query: list.map(|l| l.query.clone()).unwrap_or_default(),
                everywhere,
                roots,
            };
            Some(Self(what, state.programs.clone()))
        })
    }

    fn read(self) -> RequestUpdate {
        match self.0 {
            What::One(address, sent) => {
                let answer = address.client(&self.1).pull(address.number);
                RequestUpdate::One(address, sent, Box::new(answer))
            }
            What::List {
                project,
                query,
                everywhere,
                roots,
            } => {
                let found = list(&roots, &query, &self.1);
                RequestUpdate::List(project, query, everywhere, found)
            }
        }
    }

    fn apply(reply: RequestUpdate, app: &mut App) -> bool {
        let held = request::hold(app);
        let changed = app.forge.requests.apply(reply, clock::now());
        held.restore(app);
        changed
    }
}

/// The pull requests of the repositories that the checkouts belong to. One
/// request per host is enough where the service can search. What fails is
/// named beside what was found.
pub fn list(roots: &[PathBuf], query: &Query, programs: &Programs) -> Found {
    let mut hosts: Vec<(Client, Vec<String>)> = vec![];
    let mut problems = vec![];
    for root in roots {
        let client = match Client::open(root, programs).and_then(Client::settle) {
            Ok(client) => client,
            // Projects without a service are no failure in a list of all.
            Err(
                Problem::NoRemote
                | Problem::NotGit
                | Problem::Unsupported { .. }
                | Problem::UnknownHost { .. },
            ) if roots.len() > 1 => continue,
            Err(problem) => {
                let name = crate::ui::label(root);
                problems.push((name, problem));
                continue;
            }
        };
        let host = hosts.iter().position(|(c, _)| {
            (c.repo.kind, &c.repo.host) == (client.repo.kind, &client.repo.host)
        });
        let host = host.unwrap_or_else(|| {
            hosts.push((client.clone(), vec![]));
            hosts.len() - 1
        });
        let repos = &mut hosts[host].1;
        if !repos.contains(&client.repo.path) {
            repos.push(client.repo.path);
        }
    }
    let mut rows = vec![];
    for (client, repos) in hosts {
        match client.pulls(&repos, query) {
            Ok(found) => {
                let found = found.into_iter();
                rows.extend(found.map(|c| (Address::of(&client.repo, &c), c)));
            }
            Err(problem) => problems.push((client.repo.host.clone(), problem)),
        }
    }
    rows.sort_by_key(|(_, change)| std::cmp::Reverse(change.updated));
    rows.truncate(query.limit as usize);
    (rows, problems)
}

impl Requests {
    pub fn list(&mut self, project: &std::path::Path) -> &mut Listing {
        self.lists.entry(project.to_owned()).or_default()
    }

    pub fn apply(&mut self, reply: RequestUpdate, now: u64) -> bool {
        match reply {
            RequestUpdate::One(address, sent, answer) => {
                let detail = self.details.entry(address).or_default();
                if detail.sent != sent {
                    return false;
                }
                let changed = match *answer {
                    Ok(pull) => {
                        let changed =
                            detail.pull.as_ref() != Some(&pull) || detail.problem.is_some();
                        if changed {
                            detail.wrapped.take();
                        }
                        detail.pull = Some(pull);
                        detail.checked = Some(now);
                        detail.problem = None;
                        changed
                    }
                    Err(problem) => {
                        let changed = detail.problem.as_ref() != Some(&problem);
                        detail.problem = Some(problem);
                        changed
                    }
                };
                let least = detail.pull.as_ref().filter(|p| waits(p)).map(|_| RUNNING);
                let problem = detail.problem.as_ref();
                detail.schedule.answered_from(least, changed, problem, now);
                changed
            }
            RequestUpdate::List(project, query, everywhere, (rows, problems)) => {
                let list = self.list(&project);
                if list.query != query || list.everywhere != everywhere {
                    return false;
                }
                let first = list.checked.is_none();
                // Nothing at all says less than what was there.
                let failed = rows.is_empty() && !problems.is_empty();
                let mut changed = first || list.problems != problems;
                if !failed {
                    changed |= list.rows != rows;
                    let selected = list.rows.get(list.list.index).map(|(a, _)| a);
                    let at = rows.iter().position(|(a, _)| Some(a) == selected);
                    list.list.index = at.unwrap_or(list.list.index);
                    list.list.index = list.list.index.min(rows.len().saturating_sub(1));
                    list.rows = rows;
                    list.checked = Some(now);
                }
                list.problems = problems;
                let problem = list.problems.iter().map(|(_, p)| p);
                let limit = problem
                    .clone()
                    .find(|p| matches!(p, Problem::RateLimit { .. }));
                list.schedule.answered_from(None, changed, limit, now);
                changed
            }
        }
    }
}

/// Whether the next answer is likely to differ soon.
fn waits(pull: &Pull) -> bool {
    pull.change.state.is_open()
        && (pull.merge.gate == Gate::Unknown
            || pull.merge.waiting
            || pull.jobs.iter().any(|j| j.outcome == Outcome::Pending))
}

enum Slow {
    Log(Address, String, subline_forge::pull::Handle),
    Diff(PathBuf, Address, Option<String>, bool),
}

/// Reads logs and diffs, which take longer than a page.
pub struct SlowJob(Slow, Programs);

pub enum SlowUpdate {
    Log(Address, String, Result<Log, Problem>),
    Diff(
        PathBuf,
        Address,
        (Option<String>, bool),
        Box<Result<diff::Document, Problem>>,
    ),
}

/// Whether a diff on screen has not arrived yet.
pub fn awaits_diff(app: &App) -> bool {
    let root = &app.current().tree.root;
    crate::sync::panes(app).any(|(_, page)| {
        page.target()
            .is_some_and(|t| t.is_pull() && app.diffs.get(root, &t).is_none())
    })
}

impl Job for SlowJob {
    type Reply = SlowUpdate;
    const PACE: Pace = Pace::fixed(Duration::from_millis(200));

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let state = &app.forge.requests;
        crate::sync::panes(app).find_map(|(i, page)| match page {
            Page::Log(address, id) => {
                let known = state.logs.get(&(address.clone(), id.clone()));
                if known.is_some_and(|l| l.asked) {
                    return None;
                }
                let job = state.pull(address)?.jobs.iter().find(|j| j.id == *id)?;
                let handle = job.handle.clone().filter(|_| job.has_log())?;
                let what = Slow::Log(address.clone(), id.clone(), handle);
                Some(Self(what, state.programs.clone()))
            }
            Page::Review(scope) => {
                let address = pull_of(scope)?;
                let detail = state.details.get(address);
                let head = detail.and_then(|d| Some(d.pull.as_ref()?.change.head.clone()));
                if head.is_none() && detail.is_none_or(|d| d.problem.is_none()) {
                    // Without its commit nothing tells later that it is old.
                    return None;
                }
                let hide_space = w.tabs[i].text_view.hide_space;
                let known = state.diffs.get(&(w.tree.root.clone(), address.clone()));
                let shown = app.diffs.get(&w.tree.root, &Target::All(scope.clone()));
                let due = match (known, shown) {
                    (Some(known), Some(_)) => {
                        head.is_some() && known.head != head
                            || known.hide_space != hide_space
                            || known.due <= clock::now()
                    }
                    _ => true,
                };
                due.then(|| {
                    let what = Slow::Diff(w.tree.root.clone(), address.clone(), head, hide_space);
                    Self(what, state.programs.clone())
                })
            }
            _ => None,
        })
    }

    fn read(self) -> SlowUpdate {
        match self.0 {
            Slow::Log(address, id, handle) => {
                let log = address.client(&self.1).log(&handle);
                SlowUpdate::Log(address, id, log)
            }
            Slow::Diff(root, address, head, hide_space) => {
                let read = address.client(&self.1).diff(address.number).map(|bytes| {
                    let mut patch = Patch::parse(&bytes, load::LINES);
                    for file in &mut patch.files {
                        file.fixed = true;
                        file.shape(None, None, hide_space);
                    }
                    diff::Document::new(Loaded {
                        raw: Hash::default().add(&bytes).finish(),
                        patch,
                        shape: Shape {
                            hide_space,
                            ..Shape::default()
                        },
                    })
                });
                SlowUpdate::Diff(root, address, (head, hide_space), Box::new(read))
            }
        }
    }

    fn apply(reply: SlowUpdate, app: &mut App) -> bool {
        match reply {
            SlowUpdate::Log(address, id, answer) => {
                let page = Page::Log(address.clone(), id.clone());
                let view = app.forge.requests.logs.entry((address, id)).or_default();
                view.asked = true;
                match answer {
                    Ok(log) => {
                        // Begin a little above the failure.
                        let start = log.excerpt().start;
                        let top = log.failure.map_or(0, |f| f.saturating_sub(start + 5));
                        (view.log, view.problem) = (Some(log), None);
                        let tabs = app.trees.iter_mut().flat_map(|w| &mut w.tabs);
                        for tab in tabs.filter(|t| t.page == page) {
                            tab.top = top;
                        }
                    }
                    Err(problem) => view.problem = Some(problem),
                }
                true
            }
            SlowUpdate::Diff(root, address, (head, hide_space), answer) => {
                let now = clock::now();
                let failed = answer.is_err();
                let state = DiffState {
                    head,
                    hide_space,
                    // Only a new commit changes what was read.
                    due: if failed { now + 300 } else { u64::MAX },
                };
                let key = (root.clone(), address.clone());
                app.forge.requests.diffs.insert(key, state);
                if app
                    .trees
                    .get(app.selected)
                    .is_none_or(|w| w.tree.root != root)
                {
                    return false;
                }
                let target = Target::All(Scope {
                    dir: PathBuf::new(),
                    set: Set::Pull(address),
                });
                let found = answer.map(Some).map_err(|p| p.message());
                let mut tabs = app.current().tabs.iter();
                let tab = tabs.find(|t| t.page.target().as_ref() == Some(&target));
                let Some(top) = tab.map(|t| t.top) else {
                    return false;
                };
                let book = app.book().clone();
                let new = app.diffs.install(&root, &target, found, top, &book);
                if new {
                    app.apply_viewed();
                }
                new
            }
        }
    }
}

/// The word of a role in the list.
pub fn role_word(role: Role) -> &'static str {
    match role {
        Role::Any => "everyone's",
        Role::Author => "mine",
        Role::Reviewer => "to review",
    }
}
