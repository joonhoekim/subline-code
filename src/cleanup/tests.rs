use super::*;
use crate::{labels::Edit, testing::*};
use std::path::PathBuf;

struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    app: App,
}

/// `done` is merged, `dirty` too but has a new file, `fresh` has nothing yet
/// and `open` has a commit of its own.
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let repo = base.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    let commit = ["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "x"];
    git(&repo, &commit);
    for name in ["done", "dirty", "fresh", "open"] {
        let path = format!("../{name}");
        git(&repo, &["worktree", "add", "-q", "-b", name, &path]);
        if name != "fresh" {
            git(&base.join(name), &commit);
        }
        if ["done", "dirty"].contains(&name) {
            let merge = ["merge", "-q", "--no-ff", "--no-gpg-sign", "-m", "m", name];
            git(&repo, &merge);
        }
    }
    fs::write(base.join("dirty/new"), "mine").unwrap();
    let mut app = App::new(vec![repo]).unwrap();
    app.stores = Stores::at(&base);
    draw(&mut app, 120, 24);
    Fixture {
        _temp: temp,
        base,
        app,
    }
}

impl Fixture {
    fn settle(&mut self) {
        let mut updates = crate::sync::Updates::start();
        let looks = |app: &App| {
            let dialog = app.overlay.get::<Dialog>();
            dialog.is_none_or(|d| d.waiting == 0) && !app.overlay.has(|o| o.waits())
        };
        wait_until(&mut self.app, &mut updates, looks);
    }

    fn text(&mut self) -> String {
        screen(&mut self.app, 100, 24).join("\n")
    }
}

#[test]
fn only_what_is_finished_is_proposed_and_work_is_never_picked() {
    let mut f = fixture();
    f.app
        .act(Action::Listing(crate::app::ListingAction::CleanUp))
        .unwrap();
    f.settle();
    let dialog = f.app.overlay.get::<Dialog>().unwrap();
    let mut shown: Vec<_> = dialog.shown.iter().map(|&i| &dialog.rows[i]).collect();
    shown.sort_by_key(|row| &row.name);
    let names: Vec<_> = shown.iter().map(|r| (&*r.name, r.picked)).collect();
    assert_eq!(names, [("dirty", false), ("done", true)]);
    let text = f.text();
    assert!(text.contains("Merged into main"), "{text}");
    assert!(text.contains("nothing is lost"), "{text}");
    assert!(text.contains("1 uncommitted change"), "{text}");
    // Neither a click nor the key for all picks the one with work.
    let at = |app: &App, name: &str| {
        let dialog = app.overlay.get::<Dialog>().unwrap();
        let mut shown = dialog.shown.iter();
        shown.position(|&i| dialog.rows[i].name == name).unwrap()
    };
    let dirty = at(&f.app, "dirty");
    draw(&mut f.app, 120, 24);
    click(&mut f.app, Action::Choice(ROW + dirty));
    key(&mut f.app, Key::Char('a'));
    key(&mut f.app, Key::Char('a'));
    assert_eq!(f.app.overlay.get::<Dialog>().unwrap().picked(), 1);

    key(&mut f.app, Key::Enter);
    let text = f.text();
    assert!(text.contains("Remove 1 worktree?"), "{text}");
    assert!(
        f.base.join("done").exists(),
        "nothing goes before the answer"
    );
    key(&mut f.app, Key::Char('b'));
    f.settle();
    let gone = |app: &App| !app.overlay.is_open();
    let mut updates = crate::sync::Updates::start();
    wait_until(&mut f.app, &mut updates, gone);
    assert!(!f.base.join("done").exists());
    assert_eq!(fs::read(f.base.join("dirty/new")).unwrap(), b"mine");
    let branches = crate::changes::output(&f.base.join("repo"), &["branch"]).unwrap();
    assert!(!String::from_utf8_lossy(&branches).contains("done"));
    assert_eq!(f.app.trees.len(), 4);
}

#[test]
fn chosen_ones_are_all_listed_and_what_changed_since_stays() {
    let mut f = fixture();
    let roots = ["done", "fresh", "open", "repo"].map(|name| f.base.join(name));
    f.app.labels.edit(&roots[1], Edit::Used(5));
    let dialog = Dialog::of(&f.app, &roots);
    f.app.overlay.open(dialog);
    f.settle();
    let dialog = f.app.overlay.get::<Dialog>().unwrap();
    // The main checkout cannot go.
    assert_eq!(dialog.shown.len(), 3);
    assert_eq!(dialog.picked(), 3);
    key(&mut f.app, Key::Enter);
    let text = f.text();
    assert!(text.contains("1 with commits of their own stay"), "{text}");
    fs::write(roots[2].join("late"), "new").unwrap();
    key(&mut f.app, Key::Char('b'));
    let mut updates = crate::sync::Updates::start();
    let asks = |app: &App| app.overlay.is::<crate::widgets::Ask>();
    wait_until(&mut f.app, &mut updates, asks);
    let text = f.text();
    assert!(text.contains("1 worktree could not be removed"), "{text}");
    assert!(
        text.contains("Its files changed since you looked"),
        "{text}"
    );
    assert_eq!(fs::read(roots[2].join("late")).unwrap(), b"new");
    assert!(!roots[0].exists() && !roots[1].exists());
    assert_eq!(f.app.labels.used(&roots[1]), 0);
}

#[test]
fn a_long_unused_worktree_is_proposed_but_not_picked() {
    let f = fixture();
    let i = f
        .app
        .roots
        .iter()
        .position(|r| r.ends_with("fresh"))
        .unwrap();
    let mut question = Question {
        index: 0,
        tree: f.app.trees[i].tree.clone(),
        merged: None,
        used: 0,
        chosen: false,
    };
    let now = crate::tasks::observe::now();
    assert_eq!(reason(&question, now), None);
    let later = now + 40 * DAY;
    let old = reason(&question, later).unwrap();
    assert!(old.text.starts_with("Unused for ") && !old.over, "{old:?}");
    question.used = later - DAY;
    assert_eq!(reason(&question, later), None);
    // An empty or missing place can be that of a disk nobody mounted.
    fs::create_dir(f.base.join("disk")).unwrap();
    for (path, over) in [
        ("nowhere", true),
        ("disk/tree", false),
        ("no/disk/tree", false),
    ] {
        question.tree.root = f.base.join(path);
        assert_eq!(reason(&question, now).unwrap().over, over, "{path}");
    }
}

#[test]
fn a_small_window_keeps_the_buttons_and_the_list_scrolls() {
    let mut f = fixture();
    let roots = f.app.roots.clone();
    let dialog = Dialog::of(&f.app, &roots);
    f.app.overlay.open(dialog);
    f.settle();
    let text = screen(&mut f.app, 44, 10).join("\n");
    assert!(text.contains("Remove 3…"), "{text}");
    assert!(text.contains("Close"), "{text}");
    for _ in 0..3 {
        key(&mut f.app, Key::Down);
    }
    let text = screen(&mut f.app, 44, 10).join("\n");
    assert!(text.contains("open"), "{text}");
}

#[test]
fn a_squashed_branch_counts_as_finished_and_can_go_with_its_branch() {
    let mut f = fixture();
    let (repo, open) = (f.base.join("repo"), f.base.join("open"));
    fs::write(open.join("work"), "text").unwrap();
    git(&open, &["add", "."]);
    git(&open, &["commit", "-q", "--no-gpg-sign", "-m", "work"]);
    git(&repo, &["merge", "-q", "--squash", "open"]);
    git(&repo, &["commit", "-q", "--no-gpg-sign", "-m", "work (#7)"]);
    let dialog = Dialog::propose(&f.app);
    f.app.overlay.open(dialog);
    f.settle();
    let dialog = f.app.overlay.get::<Dialog>().unwrap();
    let row = dialog.rows.iter().find(|r| r.name == "open").unwrap();
    assert_eq!(row.reason, "main has its changes");
    assert!(row.picked);
    key(&mut f.app, Key::Enter);
    key(&mut f.app, Key::Char('b'));
    let mut updates = crate::sync::Updates::start();
    let closed = |app: &App| !app.overlay.is_open();
    wait_until(&mut f.app, &mut updates, closed);
    assert!(!open.exists());
    let branches = crate::changes::output(&repo, &["branch"]).unwrap();
    assert!(!String::from_utf8_lossy(&branches).contains("open"));
}

impl Fixture {
    /// Each proposed worktree: its name, its reason, and whether it is picked.
    fn proposed(&mut self) -> Vec<(String, String, bool)> {
        let dialog = Dialog::propose(&self.app);
        self.app.overlay.open(dialog);
        self.settle();
        let dialog = self.app.overlay.get::<Dialog>().unwrap();
        let shown = dialog.shown.iter().map(|&i| &dialog.rows[i]);
        let row = |r: &Row| (r.name.clone(), r.reason.clone(), r.picked);
        let mut shown: Vec<_> = shown.map(row).collect();
        shown.sort();
        shown
    }

    fn row(&mut self, name: &str) -> (String, bool) {
        let rows = self.proposed();
        let row = rows.into_iter().find(|r| r.0 == name).unwrap();
        (row.1, row.2)
    }

    fn commit(&self, tree: &str, message: &str) {
        let args = ["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m"];
        git(&self.base.join(tree), &[&args[..], &[message]].concat());
    }
}

#[test]
fn a_worktree_whose_folder_is_gone_is_found_and_its_record_can_go() {
    let mut f = fixture();
    let repo = f.base.join("repo");
    fs::create_dir(f.base.join("disk")).unwrap();
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "far", "../disk/far"],
    );
    fs::remove_dir_all(f.base.join("fresh")).unwrap();
    fs::remove_dir_all(f.base.join("disk/far")).unwrap();
    // The list has neither of them.
    f.app.rediscover().unwrap();
    assert_eq!(f.app.trees.len(), 4);
    assert_eq!(f.row("fresh"), ("The folder is gone".into(), true));
    let (reason, picked) = f.row("far");
    assert!(reason.contains("disk") && !picked, "{reason}");

    key(&mut f.app, Key::Enter);
    let text = f.text();
    assert!(text.contains("Its folder is not there"), "{text}");
    key(&mut f.app, Key::Char('r'));
    let mut updates = crate::sync::Updates::start();
    wait_until(&mut f.app, &mut updates, |app| !app.overlay.is_open());
    let list = crate::changes::output(&repo, &["worktree", "list"]).unwrap();
    let list = String::from_utf8_lossy(&list).into_owned();
    assert!(!list.contains("fresh") && list.contains("far"), "{list}");
}

#[test]
fn a_merged_pull_request_with_newer_commits_is_no_reason() {
    use subline_forge::change::State;
    let mut f = fixture();
    let (repo, open) = (f.base.join("repo"), f.base.join("open"));
    let change = subline_forge::Change {
        number: 7,
        title: "Work".into(),
        url: "https://example.invalid/7".into(),
        repo: "o/r".into(),
        author: "a".into(),
        state: State::Merged,
        branch: "open".into(),
        source: None,
        base: "main".into(),
        head: "0".repeat(40),
        checks: Default::default(),
        review: Default::default(),
        unresolved: 0,
        conflict: None,
        editable: true,
        updated: 0,
    };
    let pulls = f.app.forge.pulls.projects.entry(repo.clone()).or_default();
    pulls.changes.insert(open.clone(), change);
    let index = |app: &App| app.roots.iter().position(|r| *r == open).unwrap();
    assert!(!f.app.is_merged(index(&f.app)));
    assert!(f.proposed().iter().all(|r| r.0 != "open"));
    let pulls = f.app.forge.pulls.projects.get_mut(&repo).unwrap();
    pulls.done.insert(open.clone());
    assert!(f.app.is_merged(index(&f.app)));
    assert_eq!(f.row("open"), ("#7 is merged".into(), true));
}

#[test]
fn ignored_files_of_the_user_are_named_and_not_picked() {
    let mut f = fixture();
    let (repo, done) = (f.base.join("repo"), f.base.join("done"));
    let rules = "notes.txt\nnode_modules/\nshared\n";
    fs::write(repo.join(".git/info/exclude"), rules).unwrap();
    fs::create_dir(done.join("node_modules")).unwrap();
    fs::write(done.join("node_modules/x"), "").unwrap();
    for root in [&repo, &done] {
        fs::write(root.join("shared"), "same").unwrap();
    }
    assert!(f.row("done").1, "nothing here is the user's");
    fs::write(done.join("notes.txt"), "mine").unwrap();
    assert!(!f.row("done").1);
    let text = f.text();
    assert!(text.contains("ignored files go: notes.txt"), "{text}");
    // Chosen all the same, the question says it.
    key(&mut f.app, Key::Char('a'));
    key(&mut f.app, Key::Enter);
    let text = f.text();
    assert!(text.contains("Ignored files go too: notes.txt"), "{text}");
    assert!(text.contains("Nothing else is lost"), "{text}");
}

#[test]
fn a_merge_or_rebase_that_waits_keeps_its_worktree() {
    let mut f = fixture();
    f.commit("repo", "later");
    let done = f.base.join("done");
    // Nothing differs, so that `git status` prints nothing.
    git(
        &done,
        &[
            "merge",
            "-q",
            "--no-commit",
            "--no-ff",
            "-s",
            "ours",
            "main",
        ],
    );
    let status = crate::changes::output(&done, &["status", "--porcelain"]).unwrap();
    assert!(status.is_empty());
    assert!(!f.row("done").1);
    let text = f.text();
    assert!(text.contains("A merge is not finished"), "{text}");
}

#[test]
fn what_only_looks_merged_is_not_proposed_as_finished() {
    let mut f = fixture();
    let (repo, open) = (f.base.join("repo"), f.base.join("open"));
    let work = |text: &str| {
        fs::write(open.join("work"), text).unwrap();
        git(&open, &["add", "."]);
        git(&open, &["commit", "-q", "--no-gpg-sign", "-m", "work"]);
    };
    // The commit of the fixture changes nothing, so no base can have it.
    assert!(f.proposed().iter().all(|r| r.0 != "open"));
    work("one");
    git(&repo, &["merge", "-q", "--squash", "open"]);
    git(&repo, &["commit", "-q", "--no-gpg-sign", "-m", "work (#7)"]);
    assert!(f.row("open").1);
    // More work after the merge.
    work("two");
    assert!(f.proposed().iter().all(|r| r.0 != "open"));
    git(&open, &["reset", "-q", "--hard", "HEAD~1"]);
    assert!(f.row("open").1);
    // The base took it back.
    git(&repo, &["revert", "--no-edit", "HEAD"]);
    assert!(f.proposed().iter().all(|r| r.0 != "open"));
}

#[test]
fn the_same_commits_on_two_branches_never_go_with_both() {
    let mut f = fixture();
    let repo = f.base.join("repo");
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "twin", "../twin", "open"],
    );
    f.app.rediscover().unwrap();
    let roots = ["open", "twin"].map(|name| f.base.join(name));
    let dialog = Dialog::of(&f.app, &roots);
    f.app.overlay.open(dialog);
    f.settle();
    key(&mut f.app, Key::Enter);
    key(&mut f.app, Key::Char('b'));
    let mut updates = crate::sync::Updates::start();
    let asks = |app: &App| app.overlay.is::<crate::widgets::Ask>();
    wait_until(&mut f.app, &mut updates, asks);
    let text = f.text();
    assert!(text.contains("1 worktree could not be removed"), "{text}");
    let branches = crate::changes::output(&repo, &["branch"]).unwrap();
    let branches = String::from_utf8_lossy(&branches).into_owned();
    let left = ["open", "twin"].iter().filter(|b| branches.contains(*b));
    assert_eq!(left.count(), 1, "{branches}");
}

#[test]
fn one_that_cannot_go_does_not_stop_the_others() {
    let mut f = fixture();
    let roots = ["done", "fresh", "open"].map(|name| f.base.join(name));
    let dialog = Dialog::of(&f.app, &roots);
    f.app.overlay.open(dialog);
    f.settle();
    key(&mut f.app, Key::Enter);
    // In the middle of the list.
    let lock = ["worktree", "lock", "../fresh"];
    git(&f.base.join("repo"), &lock);
    key(&mut f.app, Key::Char('r'));
    let mut updates = crate::sync::Updates::start();
    let asks = |app: &App| app.overlay.is::<crate::widgets::Ask>();
    wait_until(&mut f.app, &mut updates, asks);
    let text = f.text();
    assert!(text.contains("2 worktrees removed"), "{text}");
    assert!(text.contains("The worktree is locked"), "{text}");
    assert_eq!(roots.map(|r| r.exists()), [false, true, false]);
}
