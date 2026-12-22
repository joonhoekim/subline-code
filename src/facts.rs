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
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// A worktree is read again after this, or later when that takes long.
const AGAIN: Duration = Duration::from_secs(10);
/// One that is not on screen only decides whether it is listed.
const SELDOM: Duration = Duration::from_secs(60);
const BATCH: usize = 6;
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

struct Entry {
    facts: Option<Facts>,
    at: Instant,
    took: Duration,
}

#[derive(Default)]
pub struct Known {
    facts: HashMap<PathBuf, Entry>,
}

impl Known {
    pub fn of(&self, root: &Path) -> Option<&Facts> {
        self.facts.get(root)?.facts.as_ref()
    }

    #[cfg(test)]
    pub fn set(&mut self, root: &Path, facts: Facts) {
        let read = Entry {
            facts: Some(facts),
            at: Instant::now(),
            took: Duration::ZERO,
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
    if untouched(root, branch, head) {
        return None;
    }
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
        return Some(facts);
    }
    let time = output(root, &["log", "-1", "--format=%ct", &head]);
    let time = time.ok().and_then(|t| String::from_utf8(t).ok());
    facts.commit = time.and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    if !branch.starts_with('(') {
        facts.merged = merged(root, &branch, &head);
    }
    Some(facts)
}

impl App {
    /// Whether everything on the branch is where it was to go. A pull request
    /// also tells of one that was squashed.
    pub fn is_merged(&self, index: usize) -> bool {
        use subline_forge::change::State::Merged;
        let tree = &self.trees[index].tree;
        let change = self.forge.pulls.change(&tree.project, &tree.root);
        change.is_some_and(|c| c.state == Merged)
            || self
                .facts
                .of(&tree.root)
                .is_some_and(|f| f.merged.is_some())
    }

    /// The worktrees whose facts are shown or decide what is shown, and how
    /// old those may be.
    fn wants_facts(&self) -> Vec<(&Path, Duration)> {
        let hides = self.preferences.choice(&listing::SHOWN) == 1;
        let details = self.preferences.on(&listing::DETAILS);
        let mut found: Vec<(&Path, Duration)> = vec![];
        if details {
            for (area, action) in &self.layout.targets {
                if let Action::Worktrees(WorktreeAction::Switch(i)) = action
                    && self.layout.left.intersects(*area)
                    && let Some(w) = self.trees.get(*i)
                    && found.iter().all(|(root, _)| *root != w.tree.root)
                {
                    found.push((&w.tree.root, AGAIN));
                }
            }
        }
        if hides {
            let linked = self.trees.iter().filter(|w| linked(&w.tree));
            for w in linked {
                if found.iter().all(|(root, _)| *root != w.tree.root) {
                    found.push((&w.tree.root, SELDOM));
                }
            }
        }
        found.retain(|(root, _)| {
            let mut trees = self.trees.iter();
            trees.any(|w| w.tree.git && w.tree.root == *root)
        });
        found
    }
}

pub struct FactsJob(Vec<PathBuf>);

impl Job for FactsJob {
    type Reply = Vec<(PathBuf, Option<Facts>, Duration)>;
    const PACE: Pace = Pace::fixed(Duration::from_millis(100));

    fn visible(app: &App) -> Option<Self> {
        // A large repository rests for longer than it works.
        let due = |(root, old): &(&Path, Duration)| {
            let entry = app.facts.facts.get(*root);
            entry.is_none_or(|e| e.at.elapsed() >= (*old).max(e.took * 40))
        };
        let due = app.wants_facts().into_iter().filter(due).take(BATCH);
        let roots: Vec<_> = due.map(|(root, _)| root.to_owned()).collect();
        (!roots.is_empty()).then_some(Self(roots))
    }

    fn read(self) -> Self::Reply {
        let one = |root: PathBuf| {
            let start = Instant::now();
            let facts = read(&root);
            (root, facts, start.elapsed())
        };
        self.0.into_iter().map(one).collect()
    }

    fn apply(reply: Self::Reply, app: &mut App) -> bool {
        let mut changed = false;
        for (root, facts, took) in reply {
            changed |= app.facts.of(&root) != facts.as_ref();
            let at = Instant::now();
            app.facts.facts.insert(root, Entry { facts, at, took });
        }
        let roots = &app.roots;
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
}
