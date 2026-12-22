//! The pull request of each worktree on screen. One request covers a whole
//! project. It repeats rarely while nothing changes, and the last answer
//! stays with its age when a later request fails.
use super::links;
use crate::{
    App, Page,
    app::{Action, WorktreeAction},
    background::{Job, Pace},
    state_file::{Directory, StateFile},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::Duration,
};
use subline_forge::{
    Change, Client, Link, Local, Problem, Programs, Repo, Want,
    change::{Outcome, State},
    clock,
    link::What,
    local,
};

/// Seconds between requests for one project: while checks run, right after a
/// change, and at most.
const RUNNING: u64 = 30;
const LEAST: u64 = 60;
const MOST: u64 = 900;
/// While its page is open.
const WATCHED: u64 = 120;
/// Checks can wait for a person for days. Without any news for this long they
/// no longer count as running.
const STUCK: u64 = 3600;
/// How much later than the window that asked the others look for its answer.
const BEHIND: u64 = 10;
/// Requests to leave for the user's own use of the program.
const RESERVE: u64 = 100;

#[derive(Clone, Debug, Default)]
pub struct Project {
    pub repo: Option<Repo>,
    /// By worktree. A worktree without a pull request has none here.
    pub changes: HashMap<PathBuf, Change>,
    /// Worktrees whose commits were all in their merged pull request. One
    /// with newer commits is still needed.
    pub done: HashSet<PathBuf>,
    /// When `changes` was true.
    pub checked: Option<u64>,
    /// Why the last request failed. Kept until one succeeds.
    pub problem: Option<Problem>,
    asked: Vec<(PathBuf, String)>,
    due: u64,
    idle: u64,
    /// When the last news came.
    news: u64,
    /// Ask the service, however new the saved answer is.
    force: bool,
    /// Counts what `hurry` and `refresh` asked for. A request from before
    /// does not know it.
    wish: u64,
}

impl Project {
    fn hurry(&mut self) {
        self.due = 0;
        self.force = true;
        self.wish += 1;
    }

    /// The age up to which the answer of another window does as well as one
    /// of our own.
    fn patience(&self, watched: bool) -> u64 {
        let idle = self.idle.max(RUNNING);
        if watched { idle.min(WATCHED) } else { idle }
    }

    /// The page asks more often than the marks, but not after a failure.
    fn due(&self, watched: bool) -> u64 {
        match self.checked {
            Some(at) if watched && self.problem.is_none() => self.due.min(at + WATCHED),
            _ => self.due,
        }
    }
}

#[derive(Default)]
pub struct Pulls {
    pub projects: HashMap<PathBuf, Project>,
    pub links: HashMap<PathBuf, Vec<Link>>,
    /// Hosts that want no requests before a time.
    halted: HashMap<String, u64>,
}

impl Pulls {
    pub fn change(&self, project: &Path, root: &Path) -> Option<&Change> {
        self.projects.get(project)?.changes.get(root)
    }

    /// Whether a merged pull request had all commits of the worktree.
    pub fn is_done(&self, project: &Path, root: &Path) -> bool {
        let project = self.projects.get(project);
        project.is_some_and(|p| p.done.contains(root))
    }

    pub fn refresh(&mut self) {
        self.projects.values_mut().for_each(Project::hurry);
    }

    /// Ask soon, after something here changed what to ask for.
    pub fn hurry(&mut self, project: &Path) {
        let project = self.projects.entry(project.to_owned()).or_default();
        project.hurry();
    }
}

pub struct PullJob {
    project: PathBuf,
    trees: Vec<(PathBuf, String)>,
    /// The first look only reads what another window or an earlier start
    /// left, so that the marks appear at once.
    saved_only: bool,
    force: bool,
    wish: u64,
    patience: u64,
    halted: HashMap<String, u64>,
}

pub struct PullUpdate {
    project: PathBuf,
    trees: Vec<(PathBuf, String)>,
    links: Vec<(PathBuf, Vec<Link>)>,
    saved_only: bool,
    wish: u64,
    done: HashSet<PathBuf>,
    answer: Result<Answer, Failure>,
}

/// Why there is no answer, and the repository if that is known.
type Failure = Box<(Option<Repo>, Problem)>;

struct Answer {
    repo: Option<Repo>,
    changes: HashMap<PathBuf, Change>,
    checked: Option<u64>,
    /// Another window asked.
    shared: bool,
    /// Requests are nearly used up until this time.
    scarce: Option<u64>,
}

/// Compares what is written. `Path` compares part by part, which adds up in
/// the event loop with many projects and worktrees.
fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str() == b.as_os_str()
}

/// The worktrees of `project` that Git knows a branch for.
fn trees<'a>(app: &'a App, project: &'a Path) -> impl Iterator<Item = (&'a Path, &'a str)> {
    app.trees
        .iter()
        .filter(move |w| w.tree.git && same(&w.tree.project, project))
        .map(|w| (w.tree.root.as_path(), w.tree.branch.as_str()))
}

/// The projects that show pull requests now, the selected one first.
fn on_screen(app: &App) -> Vec<&Path> {
    let mut found: Vec<&Path> = vec![];
    let mut add = |i: usize| {
        if let Some(w) = app.trees.get(i)
            && w.tree.git
            && !found.iter().any(|p| same(p, &w.tree.project))
        {
            found.push(w.tree.project.as_path());
        }
    };
    let marks = app.preferences.on(&super::PULLS);
    let Some(w) = app.trees.get(app.selected) else {
        return found;
    };
    let overview = w.active.is_none() && !app.layout.body.is_empty();
    if page_visible(app) || marks && overview {
        add(app.selected);
    }
    if marks {
        for (area, action) in &app.layout.targets {
            if let Action::Worktrees(WorktreeAction::Switch(i)) = action
                && app.layout.left.intersects(*area)
            {
                add(*i);
            }
        }
    }
    found
}

fn page_visible(app: &App) -> bool {
    let Some(w) = app.trees.get(app.selected) else {
        return false;
    };
    let mut panes = app.layout.geometry.panes.iter();
    panes.any(|p| w.tabs.get(p.tab).is_some_and(|t| t.page == Page::Pull))
}

impl Job for PullJob {
    type Reply = PullUpdate;
    // Each project has a time of its own. This only spaces the projects out.
    const PACE: Pace = Pace::fixed(Duration::from_millis(500));

    fn visible(app: &App) -> Option<Self> {
        let now = clock::now();
        let pulls = &app.forge.pulls;
        let selected = page_visible(app).then(|| &app.current().tree.project);
        on_screen(app).into_iter().find_map(|project| {
            let watched = selected.is_some_and(|p| p == project);
            let known = pulls.projects.get(project);
            // A new worktree or another branch is a new question.
            let asked = |p: &Project| {
                let asked = p.asked.iter().map(|(r, b)| (r.as_os_str(), b.as_str()));
                asked.eq(trees(app, project).map(|(r, b)| (r.as_os_str(), b)))
            };
            if known.is_some_and(|p| p.due(watched) > now && asked(p)) {
                return None;
            }
            let trees = trees(app, project).map(|(root, branch)| (root.into(), branch.into()));
            Some(Self {
                project: project.to_owned(),
                trees: trees.collect(),
                saved_only: known.is_none(),
                force: known.is_some_and(|p| p.force),
                wish: known.map_or(0, |p| p.wish),
                patience: known.map_or(0, |p| p.patience(watched)),
                halted: pulls.halted.clone(),
            })
        })
    }

    fn read(self) -> PullUpdate {
        let links = self
            .trees
            .iter()
            .map(|(root, _)| (root.clone(), links::read(root).unwrap_or_default()))
            .collect::<Vec<_>>();
        let saved = load(&self.project).filter(|s| s.trees == names(&self.trees));
        let now = clock::now();
        let fresh = saved
            .as_ref()
            .is_some_and(|s| now.saturating_sub(s.checked) < self.patience);
        let answer = if self.saved_only || fresh && !self.force {
            Ok(saved.map_or_else(Answer::empty, |s| s.answer(&self.trees)))
        } else {
            self.ask(&links, now)
        };
        let done = answer.as_ref().map(|a| done(&self.trees, &a.changes));
        PullUpdate {
            done: done.unwrap_or_default(),
            project: self.project,
            trees: self.trees,
            links,
            saved_only: self.saved_only,
            wish: self.wish,
            answer,
        }
    }

    fn apply(reply: PullUpdate, app: &mut App) -> bool {
        app.forge.pulls.apply(reply, clock::now())
    }
}

impl Answer {
    fn empty() -> Self {
        Self {
            repo: None,
            changes: HashMap::new(),
            checked: None,
            shared: false,
            scarce: None,
        }
    }
}

impl PullJob {
    fn ask(&self, links: &[(PathBuf, Vec<Link>)], now: u64) -> Result<Answer, Failure> {
        // Any worktree has the same remotes. The first may be gone by now.
        let root = self.trees.iter().map(|(root, _)| root).find(|r| r.is_dir());
        let root = root.ok_or_else(|| Box::new((None, Problem::NotGit)))?;
        let local = Local::read(root).map_err(|p| Box::new((None, p)))?;
        let client = local
            .client(&Programs::default())
            .map_err(|p| Box::new((None, p)))?;
        let repo = client.repo.clone();
        if let Some(until) = self.halted.get(&repo.host)
            && *until > now
        {
            let limit = Problem::RateLimit {
                host: repo.host.clone(),
                until: Some(*until),
            };
            return Err(Box::new((Some(repo), limit)));
        }
        let (changes, remaining) = find(&client, &local, root, &self.trees, links)
            .map_err(|p| Box::new((Some(repo.clone()), p)))?;
        // Numbers and links on the page belong to the parent of a fork.
        let repo = client.settle().map_or(repo, |c| c.repo);
        let answer = Answer {
            repo: Some(repo),
            changes,
            checked: Some(now),
            shared: false,
            scarce: remaining
                .filter(|(left, _)| *left < RESERVE)
                .map(|(_, reset)| reset),
        };
        // The state file only saves other windows a request.
        let _ = save(&self.project, &self.trees, &answer);
        Ok(answer)
    }
}

/// The commit of each branch that exists, and when it was made.
fn commits(root: &Path, trees: &[(PathBuf, String)]) -> HashMap<String, (String, u64)> {
    let mut args = vec![
        "for-each-ref".to_owned(),
        "--format=%(objectname) %(committerdate:unix) %(refname)".into(),
    ];
    args.extend(trees.iter().map(|(_, b)| format!("refs/heads/{b}")));
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let listing = local::read(root, &args).unwrap_or_default();
    let lines = listing
        .lines()
        .filter_map(|line| line.split_once(" refs/heads/"));
    lines
        .filter_map(|(commit, name)| {
            let (id, time) = commit.split_once(' ')?;
            Some((name.to_owned(), (id.to_owned(), time.parse().ok()?)))
        })
        .collect()
}

/// The pull requests of all `trees` of one project, asked for now.
pub fn look(
    root: &Path,
    trees: &[(PathBuf, String)],
) -> Result<(Client, HashMap<PathBuf, Change>), Problem> {
    let local = Local::read(root)?;
    let client = local.client(&Programs::default())?;
    let links: Vec<_> = trees
        .iter()
        .map(|(root, _)| (root.clone(), links::read(root).unwrap_or_default()))
        .collect();
    let (changes, _) = find(&client, &local, root, trees, &links)?;
    Ok((client.settle()?, changes))
}

type Found = (HashMap<PathBuf, Change>, Option<(u64, u64)>);

/// One request for all worktrees. A linked pull request comes before one that
/// has the branch.
fn find(
    client: &Client,
    local: &Local,
    root: &Path,
    trees: &[(PathBuf, String)],
    links: &[(PathBuf, Vec<Link>)],
) -> Result<Found, Problem> {
    let commits = commits(root, trees);
    let mut wants: Vec<Want> = vec![];
    let mut asked: Vec<(usize, bool, Want)> = vec![];
    for (i, (path, branch)) in trees.iter().enumerate() {
        let linked = links.iter().find(|(r, _)| r == path);
        for link in linked.map_or(&[][..], |(_, links)| links) {
            if let (Some(repo), Some(number)) = (&link.repo, link.number)
                && repo.host == client.repo.host
                && matches!(link.what, What::Pull | What::Number)
            {
                let repo = repo.path.clone();
                asked.push((i, true, Want::Number { repo, number }));
            }
        }
        // A worktree without a branch shows a commit as its name.
        if commits.contains_key(branch) {
            asked.push(match local.head(branch) {
                local::Head::Branch(name) => (i, false, Want::Branch(name)),
                local::Head::Number(number) => {
                    let repo = client.clone().settle()?.repo.path;
                    (i, true, Want::Number { repo, number })
                }
            });
        }
    }
    for (_, _, want) in &asked {
        if !wants.contains(want) {
            wants.push(want.clone());
        }
    }
    if wants.is_empty() {
        return Ok(Default::default());
    }
    let answers = client.changes(&wants)?;
    let mut ours = local.repositories(&client.repo.host);
    ours.extend(answers.name.iter().map(|n| n.to_lowercase()));
    let default = default_branch(root, local);
    let mut changes: HashMap<PathBuf, Change> = HashMap::new();
    for (i, linked, want) in asked {
        let (path, branch) = &trees[i];
        if changes.contains_key(path) {
            continue;
        }
        let at = wants.iter().position(|w| *w == want).expect("asked above");
        let (head, made) = commits
            .get(branch)
            .map_or(("", 0), |(id, time)| (id.as_str(), *time));
        let followed = local.follows(&client.repo.host, branch);
        let mut candidates = answers.changes[at].iter().filter(|change| {
            linked
                || match &change.source {
                    Some(source) => {
                        let source = source.to_lowercase();
                        ours.contains(&source) || followed.as_ref() == Some(&source)
                    }
                    None => change.head == head,
                }
        });
        let open = candidates.clone().find(|c| c.state.is_open());
        // The name of a branch can be used again after its request is merged.
        let chosen = open.or_else(|| {
            candidates.find(|c| linked || *branch != default && holds(root, head, made, c))
        });
        if let Some(change) = chosen {
            changes.insert(path.clone(), change.clone());
        }
    }
    Ok((changes, answers.remaining))
}

/// The worktrees with a merged pull request that had all their commits. Unlike
/// `holds` this takes nothing for granted: a commit that is not here to
/// compare proves nothing.
fn done(trees: &[(PathBuf, String)], changes: &HashMap<PathBuf, Change>) -> HashSet<PathBuf> {
    let merged = trees.iter().filter(|(root, _)| {
        let change = changes.get(root);
        change.is_some_and(|c| c.state == State::Merged && !c.head.is_empty())
    });
    let all = merged.filter(|(root, _)| {
        let theirs = &changes[root].head;
        local::read(root, &["merge-base", "--is-ancestor", "HEAD", theirs]).is_ok()
    });
    all.map(|(root, _)| root.clone()).collect()
}

fn default_branch(root: &Path, local: &Local) -> String {
    let name = local.base().map_or("origin", |(r, _)| &r.name);
    let head = format!("refs/remotes/{name}/HEAD");
    let target = local::read(root, &["symbolic-ref", "--quiet", "--short", &head]);
    let target = target.unwrap_or_default();
    let branch = target.split_once('/').map(|(_, branch)| branch.to_owned());
    branch.unwrap_or_else(|| "main".into())
}

/// Whether the pull request had all commits of the branch, the newest of which
/// is `head`. When its own commit is not here, somebody else added to it or it
/// is an old one with the same name, and only the time tells them apart.
fn holds(root: &Path, head: &str, made: u64, change: &Change) -> bool {
    let theirs = change.head.as_str();
    if head == theirs {
        return true;
    }
    if local::read(root, &["cat-file", "-e", &format!("{theirs}^{{commit}}")]).is_err() {
        return made <= change.updated;
    }
    local::read(root, &["merge-base", "--is-ancestor", head, theirs]).is_ok()
}

impl Pulls {
    fn apply(&mut self, reply: PullUpdate, now: u64) -> bool {
        let project = self.projects.entry(reply.project).or_default();
        let mut changed = false;
        // A request from before a link was added brings the old links.
        let late = reply.wish != project.wish;
        for (root, links) in reply.links.into_iter().filter(|_| !late) {
            changed |= self
                .links
                .get(&root)
                .map_or(!links.is_empty(), |l| *l != links);
            self.links.insert(root, links);
        }
        project.asked = reply.trees;
        if reply.saved_only {
            // Then ask at once.
            project.due = 0;
        } else if !late {
            project.force = false;
        }
        match reply.answer {
            Ok(answer) => {
                let news = project.changes != answer.changes;
                changed |= news || project.problem.is_some() || project.checked.is_none();
                project.repo = answer.repo.or(project.repo.take());
                project.changes = answer.changes;
                changed |= project.done != reply.done;
                project.done = reply.done;
                project.checked = answer.checked.or(project.checked);
                if reply.saved_only {
                    return changed;
                }
                project.problem = None;
                if news || project.news == 0 {
                    project.news = now;
                }
                let running = now.saturating_sub(project.news) < STUCK
                    && project.changes.values().any(|c| {
                        c.state.is_open()
                            && (c.checks.pending > 0
                                || c.checks.outcome == Some(Outcome::Pending)
                                || c.conflict.is_none())
                    });
                project.idle = if running {
                    RUNNING
                } else if news {
                    LEAST
                } else {
                    (project.idle * 2).clamp(LEAST, MOST)
                };
                project.due = match answer.checked {
                    Some(at) if answer.shared => at + project.idle + BEHIND,
                    _ => now + project.idle,
                };
                if let (Some(until), Some(repo)) = (answer.scarce, &project.repo) {
                    self.halted.insert(repo.host.clone(), until);
                    project.due = project.due.max(until);
                    project.problem = Some(Problem::RateLimit {
                        host: repo.host.clone(),
                        until: Some(until),
                    });
                }
            }
            Err(failure) => {
                let (repo, problem) = *failure;
                changed |= project.problem.as_ref() != Some(&problem);
                project.repo = repo.or(project.repo.take());
                project.idle = (project.idle * 2).clamp(LEAST, MOST);
                project.due = now + if problem.lasts() { MOST } else { project.idle };
                if let Problem::RateLimit { host, until } = &problem {
                    let until = until.unwrap_or(now + MOST);
                    self.halted.insert(host.clone(), until);
                    project.due = project.due.max(until);
                }
                project.problem = Some(problem);
            }
        }
        if late {
            project.due = 0;
        }
        changed
    }
}

const STATES: StateFile = StateFile {
    name: "pulls.json",
    label: "Pull request states",
    limit: 8 * 1024 * 1024,
};

/// Paths as bytes, which JSON can hold only as numbers or as text.
fn name(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|b| format!("%{b:02x}")).collect(),
    }
}

fn names(trees: &[(PathBuf, String)]) -> Vec<(String, String)> {
    trees.iter().map(|(r, b)| (name(r), b.clone())).collect()
}

#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    checked: u64,
    repo: Option<Repo>,
    trees: Vec<(String, String)>,
    changes: Vec<Option<Change>>,
    /// The project's folder as bytes, to forget it once it is gone.
    folder: Vec<u8>,
}

impl Saved {
    fn answer(self, trees: &[(PathBuf, String)]) -> Answer {
        let roots = trees.iter().map(|(root, _)| root.clone());
        let changes = roots.zip(self.changes);
        Answer {
            repo: self.repo,
            changes: changes.filter_map(|(r, c)| Some((r, c?))).collect(),
            checked: Some(self.checked),
            shared: true,
            scarce: None,
        }
    }
}

fn load_all(dir: &Path) -> HashMap<String, Saved> {
    let bytes = STATES.read(dir).ok().flatten().unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn load(project: &Path) -> Option<Saved> {
    load_all(&super::state().ok()?).remove(&name(project))
}

fn save(project: &Path, trees: &[(PathBuf, String)], answer: &Answer) -> io::Result<()> {
    let dir = Directory::private(&super::state()?)?.lock()?;
    let mut all = load_all(dir.path());
    all.retain(|_, s| Path::new(&OsString::from_vec(s.folder.clone())).is_dir());
    let saved = Saved {
        checked: answer.checked.unwrap_or(0),
        repo: answer.repo.clone(),
        trees: names(trees),
        changes: trees
            .iter()
            .map(|(root, _)| answer.changes.get(root).cloned())
            .collect(),
        folder: project.as_os_str().as_bytes().to_vec(),
    };
    all.insert(name(project), saved);
    STATES.write(&dir, &serde_json::to_vec(&all)?)
}

#[cfg(test)]
mod tests;
