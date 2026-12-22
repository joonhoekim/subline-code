//! What Git says about worktrees that are not selected: how far a branch is
//! from its upstream, how much is uncommitted and whether it is merged.
use crate::{
    Action, App,
    app::{WorktreeAction, worktrees::linked},
    background::{Job, Pace},
    changes::output,
    listing,
    sessions::clean,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::activity::State;

/// How soon a worktree is read again, from the first after a change to the
/// last while nothing changes.
type Rest = [Duration; 2];
const fn secs(least: u64, most: u64) -> Rest {
    [Duration::from_secs(least), Duration::from_secs(most)]
}
/// An agent works there.
const BUSY: Rest = secs(10, 10);
/// The user is at the window.
const WATCHED: Rest = secs(10, 30);
const LEFT_OPEN: Rest = secs(10, 120);
/// One that is not on screen only decides whether it is listed.
const SELDOM: Rest = secs(60, 900);
const BATCH: usize = 6;
/// A folder on a disk that does not answer must not keep the others waiting.
const PATIENCE: Duration = Duration::from_secs(10);
/// Where finished work goes.
const TARGETS: [&str; 5] = [
    "refs/remotes/origin/HEAD",
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub ahead: u32,
    pub behind: u32,
    /// Changed and new files.
    pub changes: usize,
    /// The branch that has all commits of this one.
    pub merged: Option<String>,
    /// Seconds since the Unix epoch of the newest commit.
    pub commit: u64,
}

/// What stays true while a branch is at the same commit.
#[derive(Clone, Debug, PartialEq)]
pub struct Tip {
    branch: String,
    head: String,
    commit: u64,
    untouched: bool,
}

struct Entry {
    facts: Option<Facts>,
    tip: Option<Tip>,
    at: Instant,
    took: Duration,
    /// How long nothing has to change before it is read again.
    idle: Duration,
}

impl Entry {
    fn due(&self, [least, most]: Rest) -> bool {
        // A large repository rests for longer than it works.
        self.at.elapsed() >= self.idle.clamp(least, most).max(self.took * 40)
    }
}

#[derive(Default)]
pub struct Known {
    facts: HashMap<PathBuf, Entry>,
    /// Reads that have not come back, perhaps from a disk that hangs.
    stuck: Arc<Mutex<HashSet<PathBuf>>>,
}

impl Known {
    pub fn of(&self, root: &Path) -> Option<&Facts> {
        self.facts.get(root)?.facts.as_ref()
    }

    #[cfg(test)]
    pub fn set(&mut self, root: &Path, facts: Facts) {
        let read = Entry {
            facts: Some(facts),
            tip: None,
            at: Instant::now(),
            took: Duration::ZERO,
            idle: Duration::ZERO,
        };
        self.facts.insert(root.to_owned(), read);
    }
}

/// Whether the branch is still at the commit it was made from. Then `main`
/// has all of it without any work being done.
fn untouched(root: &Path, branch: &str, head: &str) -> bool {
    let log = format!("logs/refs/heads/{branch}");
    let args = ["rev-parse", "--git-path", &log];
    let Ok(path) = output(root, &args) else {
        return true;
    };
    let path = String::from_utf8_lossy(&path);
    let Ok(file) = fs::File::open(root.join(path.trim_end())) else {
        return true;
    };
    let mut line = vec![];
    let first = BufReader::new(file.take(4096)).read_until(b'\n', &mut line);
    let line = String::from_utf8_lossy(&line);
    let mut words = line.split(' ');
    match (first, words.next(), words.next()) {
        (Ok(_), Some(old), Some(new)) => old.bytes().all(|b| b == b'0') && new == head,
        _ => true,
    }
}

fn merged(root: &Path, branch: &str, head: &str) -> Option<String> {
    let mut args = vec!["for-each-ref", "--format=%(refname)", "--contains", head];
    args.extend(TARGETS);
    let refs = String::from_utf8_lossy(&output(root, &args).ok()?).into_owned();
    let own = format!("refs/heads/{branch}");
    let found: Vec<_> = refs.lines().filter(|name| *name != own).collect();
    // The name of a branch says more than what the remote's default points at.
    let named = found.iter().find(|name| !name.ends_with("/HEAD"));
    let name = named.or(found.first())?;
    Some(clean(crate::changes::base::short(name)))
}

/// Read one worktree. None when Git cannot.
pub fn read(root: &Path) -> Option<Facts> {
    read_from(root, None).map(|(facts, _)| facts)
}

/// `known` is from an earlier read. While the branch is at the same commit,
/// most of it needs no Git command.
fn read_from(root: &Path, known: Option<Tip>) -> Option<(Facts, Option<Tip>)> {
    let args = ["status", "--porcelain=v2", "--branch", "-z"];
    let status = output(root, &args).ok()?;
    let mut facts = Facts::default();
    let (mut head, mut branch) = (String::new(), String::new());
    let mut parts = status.split(|b| *b == 0);
    while let Some(part) = parts.next() {
        match part.first() {
            Some(b'#') => {
                let line = String::from_utf8_lossy(part);
                let text = |name| line.strip_prefix(name);
                if let Some(oid) = text("# branch.oid ") {
                    head = oid.to_owned();
                } else if let Some(name) = text("# branch.head ") {
                    branch = name.to_owned();
                } else if let Some((ahead, behind)) =
                    text("# branch.ab +").and_then(|ab| ab.split_once(" -"))
                {
                    facts.ahead = ahead.parse().unwrap_or(0);
                    facts.behind = behind.parse().unwrap_or(0);
                }
            }
            Some(kind) => {
                facts.changes += 1;
                if *kind == b'2' {
                    // The name before a rename follows.
                    parts.next();
                }
            }
            None => {}
        }
    }
    if head.starts_with('(') {
        return Some((facts, None));
    }
    let known = known.filter(|tip| tip.branch == branch && tip.head == head);
    let tip = known.unwrap_or_else(|| {
        let time = output(root, &["log", "-1", "--format=%ct", &head]);
        let time = time.ok().and_then(|t| String::from_utf8(t).ok());
        Tip {
            commit: time.and_then(|t| t.trim().parse().ok()).unwrap_or(0),
            // Without a branch nothing can be merged.
            untouched: branch.starts_with('(') || untouched(root, &branch, &head),
            branch,
            head,
        }
    });
    facts.commit = tip.commit;
    if !tip.untouched {
        facts.merged = merged(root, &tip.branch, &tip.head);
    }
    Some((facts, Some(tip)))
}

impl App {
    /// Whether everything on the branch is where it was to go. A pull request
    /// also tells of one that was squashed, unless commits came after it.
    pub fn is_merged(&self, index: usize) -> bool {
        let tree = &self.trees[index].tree;
        self.forge.pulls.is_done(&tree.project, &tree.root)
            || self
                .facts
                .of(&tree.root)
                .is_some_and(|f| f.merged.is_some())
    }

    /// The worktrees whose facts are shown or decide what is shown, those on
    /// screen first.
    fn wants_facts(&self) -> Vec<(&Path, Rest)> {
        let hides = self.preferences.choice(&listing::SHOWN) == 1;
        let mut seen = HashSet::new();
        if self.preferences.on(&listing::DETAILS) {
            let targets = self.layout.targets.iter();
            let targets = targets.filter(|(area, _)| self.layout.left.intersects(*area));
            seen.extend(targets.filter_map(|(_, action)| match action {
                Action::Worktrees(WorktreeAction::Switch(i)) => Some(*i),
                _ => None,
            }));
        }
        let watched = self.listing.is_watched();
        let git = |(_, w): &(usize, &crate::Worktree)| w.tree.git;
        let trees = || self.trees.iter().enumerate().filter(git);
        let shown = trees().filter(|(i, _)| seen.contains(i)).map(|(_, w)| {
            let mut states = w.sessions.iter().map(|s| s.activity.state);
            let rest = if states.any(|s| s == Some(State::Working)) {
                BUSY
            } else if watched {
                WATCHED
            } else {
                LEFT_OPEN
            };
            (w.tree.root.as_path(), rest)
        });
        let others = trees().filter(|(i, w)| hides && linked(&w.tree) && !seen.contains(i));
        shown
            .chain(others.map(|(_, w)| (w.tree.root.as_path(), SELDOM)))
            .collect()
    }
}

pub struct FactsJob {
    roots: Vec<(PathBuf, Option<Tip>)>,
    stuck: Arc<Mutex<HashSet<PathBuf>>>,
}

type Answer = Option<(Facts, Option<Tip>)>;

/// Read on a thread of its own and wait only so long for it.
fn patiently(
    root: &Path,
    stuck: &Arc<Mutex<HashSet<PathBuf>>>,
    patience: Duration,
    read: impl FnOnce(&Path) -> Answer + Send + 'static,
) -> Answer {
    let (send, reply) = mpsc::channel();
    let (path, open) = (root.to_owned(), stuck.clone());
    stuck.lock().unwrap().insert(root.to_owned());
    thread::spawn(move || {
        let facts = read(&path);
        open.lock().unwrap().remove(&path);
        let _ = send.send(facts);
    });
    reply.recv_timeout(patience).ok().flatten()
}

impl Job for FactsJob {
    type Reply = Vec<(PathBuf, Answer, Duration)>;
    const PACE: Pace = Pace::fixed(Duration::from_millis(100));

    fn visible(app: &App) -> Option<Self> {
        let known = &app.facts;
        let stuck = known.stuck.lock().unwrap();
        let due = |(root, rest): &(&Path, Rest)| {
            let entry = known.facts.get(*root);
            entry.is_none_or(|e| e.due(*rest)) && !stuck.contains(*root)
        };
        let due = app.wants_facts().into_iter().filter(due).take(BATCH);
        let tip = |root| known.facts.get(root).and_then(|e| e.tip.clone());
        let roots: Vec<_> = due.map(|(root, _)| (root.to_owned(), tip(root))).collect();
        (!roots.is_empty()).then(|| Self {
            roots,
            stuck: known.stuck.clone(),
        })
    }

    fn read(self) -> Self::Reply {
        let one = |(root, tip): (PathBuf, Option<Tip>)| {
            let start = Instant::now();
            let read = |root: &Path| read_from(root, tip);
            let facts = patiently(&root, &self.stuck, PATIENCE, read);
            (root, facts, start.elapsed())
        };
        self.roots.into_iter().map(one).collect()
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        let mut changed = false;
        for (root, read, took) in reply {
            let (facts, tip) = read.unzip();
            let old = app.facts.facts.get(&root);
            let same = old.is_some_and(|e| e.facts == facts);
            changed |= !same;
            let idle = match old {
                Some(old) if same => (old.idle.max(BUSY[0]) * 2).min(SELDOM[1]),
                _ => Duration::ZERO,
            };
            let entry = Entry {
                facts,
                tip: tip.flatten(),
                at: Instant::now(),
                took,
                idle,
            };
            app.facts.facts.insert(root, entry);
        }
        let roots: HashSet<_> = app.roots.iter().collect();
        app.facts.facts.retain(|root, _| roots.contains(root));
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::git;

    fn commit(root: &Path, message: &str) {
        let args = ["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m"];
        git(root, &[&args[..], &[message]].concat());
    }

    #[test]
    fn a_branch_is_merged_only_when_it_had_something_to_merge() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let repo = base.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        commit(&repo, "one");
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "topic/a", "../topic"],
        );
        let topic = base.join("topic");
        assert_eq!(read(&topic).unwrap().merged, None, "nothing was done yet");
        commit(&topic, "two");
        assert_eq!(read(&topic).unwrap().merged, None);
        git(&repo, &["merge", "-q", "topic/a"]);
        let facts = read(&topic).unwrap();
        assert_eq!(facts.merged.as_deref(), Some("main"));
        assert!(facts.commit > 0);
        assert_eq!(read(&repo).unwrap().merged, None, "main is not in itself");
        git(&topic, &["checkout", "-q", "--detach"]);
        assert_eq!(read(&topic).unwrap().merged, None);
    }

    #[test]
    fn distances_and_changed_files_are_counted() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (one, two) = (base.join("one"), base.join("two"));
        fs::create_dir(&one).unwrap();
        git(&one, &["init", "-q", "-b", "main"]);
        assert_eq!(read(&one), Some(Facts::default()), "no commit yet");
        fs::write(one.join("a b"), "x\n".repeat(20)).unwrap();
        git(&one, &["add", "."]);
        commit(&one, "one");
        git(&base, &["clone", "-q", "one", "two"]);
        commit(&one, "two");
        commit(&two, "mine");
        commit(&two, "mine too");
        git(&two, &["fetch", "-q"]);
        git(&two, &["mv", "a b", "c"]);
        fs::write(two.join("new"), "").unwrap();
        let facts = read(&two).unwrap();
        assert_eq!((facts.ahead, facts.behind, facts.changes), (2, 1, 2));
        assert_eq!(read(&base), None);
    }

    #[test]
    fn a_folder_that_does_not_answer_is_left_alone_until_it_does() {
        let stuck = Arc::new(Mutex::new(HashSet::new()));
        let root = Path::new("/far/away");
        let (answer, wait) = mpsc::channel::<()>();
        let hangs = move |_: &Path| {
            let _ = wait.recv();
            Some((Facts::default(), None))
        };
        assert_eq!(patiently(root, &stuck, Duration::ZERO, hangs), None);
        assert!(stuck.lock().unwrap().contains(root));
        answer.send(()).unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        while stuck.lock().unwrap().contains(root) {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        let reads = |_: &Path| Some((Facts::default(), None));
        assert!(patiently(root, &stuck, PATIENCE, reads).is_some());
    }

    #[test]
    fn a_worktree_where_nothing_changes_is_read_less_and_less() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut app = App::new(vec![root.clone()]).unwrap();
        let reply = |changes| {
            let facts = Facts {
                changes,
                ..Facts::default()
            };
            vec![(root.clone(), Some((facts, None)), Duration::ZERO)]
        };
        let idle = |app: &App| app.facts.facts[&root].idle.as_secs();
        assert!(FactsJob::apply(reply(0), &mut app));
        assert_eq!(idle(&app), 0);
        for expected in [20, 40, 80, 160, 320, 640, 900, 900] {
            assert!(!FactsJob::apply(reply(0), &mut app));
            assert_eq!(idle(&app), expected);
        }
        let entry = &mut app.facts.facts.get_mut(&root).unwrap();
        entry.at = Instant::now().checked_sub(LEFT_OPEN[1]).unwrap();
        assert!(entry.due(BUSY) && entry.due(WATCHED) && entry.due(LEFT_OPEN));
        assert!(!entry.due(SELDOM));
        assert!(FactsJob::apply(reply(1), &mut app));
        assert_eq!(idle(&app), 0);
    }

    #[test]
    fn what_an_earlier_read_knew_is_used_only_at_the_same_commit() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let repo = base.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        commit(&repo, "one");
        git(&repo, &["worktree", "add", "-q", "-b", "topic", "../topic"]);
        let topic = base.join("topic");
        let (_, tip) = read_from(&topic, None).unwrap();
        assert!(tip.as_ref().unwrap().untouched);
        commit(&topic, "two");
        git(&repo, &["merge", "-q", "topic"]);
        let (facts, tip) = read_from(&topic, tip).unwrap();
        assert_eq!(facts.merged.as_deref(), Some("main"));
        // The base can move without the branch.
        git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
        let (facts, _) = read_from(&topic, tip).unwrap();
        assert_eq!(facts.merged, None);
    }
}
