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
    let now = labels::now();
    assert_eq!(reason(&question, now), None);
    let later = now + 40 * DAY;
    let text = reason(&question, later).unwrap();
    assert!(text.starts_with("Unused for "), "{text}");
    question.used = later - DAY;
    assert_eq!(reason(&question, later), None);
    question.tree.root = f.base.join("nowhere");
    assert_eq!(reason(&question, now).unwrap(), "The folder is gone");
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
