use super::*;
use crate::{project_settings::Stores, testing::git};
use std::{fs, path::PathBuf};

struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    repo: PathBuf,
    /// A linked worktree on the branch `topic`.
    tree: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (repo, tree) = (base.join("repo"), base.join("tree"));
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        fs::write(repo.join(".gitignore"), ".env\nbuild/\n").unwrap();
        fs::write(repo.join("file"), "one\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "--no-gpg-sign", "-m", "initial"]);
        git(&repo, &["worktree", "add", "-b", "topic", "../tree"]);
        Self {
            _temp: temp,
            base,
            repo,
            tree,
        }
    }
    fn state(&self) -> PathBuf {
        self.base.join("state")
    }
    fn settings(&self) -> Settings {
        Stores::at(&self.base).load(&self.repo)
    }
    fn look(&self, path: &Path) -> Result<Report, String> {
        look(path, Some(&self.repo), &self.settings(), &self.state())
    }
    fn run(&self, report: &Report, choice: &Choice) -> Result<Vec<String>, Failure> {
        let progress = Progress::default();
        run(report, choice, &self.settings(), &self.state(), &progress)
    }
    fn commit(&self, message: &str) {
        let args = ["commit", "--no-gpg-sign", "--allow-empty", "-m", message];
        git(&self.tree, &args);
    }
    fn branch(&self, name: &str) -> bool {
        create::run(create::git(&self.repo).args(["rev-parse", "--verify", "-q", name])).is_ok()
    }
}

fn kinds(report: &Report, delete_branch: bool) -> Vec<Kind> {
    let losses = report.losses(delete_branch).into_iter();
    losses.map(|l| l.kind).collect()
}

fn with_branch() -> Choice {
    Choice {
        delete_branch: true,
        ..Choice::default()
    }
}

#[test]
fn a_clean_merged_worktree_loses_nothing_and_keeps_its_branch_unless_asked() {
    let f = Fixture::new();
    fs::create_dir(f.tree.join("build")).unwrap();
    fs::write(f.tree.join("build/out"), "made").unwrap();
    // The same secret as in the main checkout is no loss.
    fs::write(f.repo.join(".env"), "KEY=1").unwrap();
    fs::write(f.tree.join(".env"), "KEY=1").unwrap();
    let report = f.look(&f.tree).unwrap();
    assert_eq!(kinds(&report, true), []);
    assert_eq!(f.run(&report, &Choice::default()).unwrap(), [""; 0]);
    assert!(!f.tree.exists() && f.branch("topic"));
    git(&f.repo, &["worktree", "add", "../tree", "topic"]);
    let report = f.look(&f.tree).unwrap();
    f.run(&report, &with_branch()).unwrap();
    assert!(!f.tree.exists() && !f.branch("topic") && f.branch("main"));
}

#[test]
fn everything_that_would_go_is_named() {
    let f = Fixture::new();
    fs::write(f.tree.join("file"), "stashed\n").unwrap();
    git(&f.tree, &["stash", "push", "-m", "later"]);
    f.commit("only here");
    fs::write(f.tree.join("file"), "changed\n").unwrap();
    fs::write(f.tree.join("새 파일"), "x").unwrap();
    fs::write(f.tree.join(".env"), "KEY=2").unwrap();
    git(&f.repo, &["init", "-q", "../tree/build/clone"]);
    let report = f.look(&f.tree).unwrap();
    assert_eq!(kinds(&report, false), [Kind::Changes, Kind::Ignored]);
    let all = [Kind::Changes, Kind::Commits, Kind::Ignored];
    assert_eq!(kinds(&report, true), all);
    let text = report.lines(true).join("\n");
    for part in [
        "2 uncommitted changes",
        " M file",
        "new  새 파일",
        "only here",
        ".env",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    let notes = report.notes(false).join("\n");
    assert!(notes.contains("topic stays, with 1 commit that") && notes.contains("1 stash"));
    // On a detached HEAD no branch keeps the commits.
    git(&f.tree, &["checkout", "-q", "--detach"]);
    git(&f.repo, &["branch", "-D", "topic"]);
    assert!(kinds(&f.look(&f.tree).unwrap(), false).contains(&Kind::Commits));
    git(&f.repo, &["tag", "kept", report.head.as_str()]);
    assert!(!kinds(&f.look(&f.tree).unwrap(), false).contains(&Kind::Commits));
}

#[test]
fn a_change_after_the_look_stops_the_removal() {
    let f = Fixture::new();
    let report = f.look(&f.tree).unwrap();
    fs::write(f.tree.join("draft"), "x").unwrap();
    let changed = f.run(&report, &Choice::default()).unwrap_err();
    assert!(matches!(changed, Failure::Changed(what) if what.contains("files")));
    git(&f.tree, &["add", "."]);
    f.commit("work");
    let error = f.run(&report, &Choice::default()).unwrap_err();
    assert!(matches!(error, Failure::Changed(what) if what.contains("commits")));
    fs::write(f.tree.join("draft"), "y").unwrap();
    let report = f.look(&f.tree).unwrap();
    f.run(&report, &Choice::default()).unwrap();
    assert!(!f.tree.exists());
}

#[test]
fn refuses_what_is_not_a_plain_linked_worktree() {
    let f = Fixture::new();
    let refused = |path: &Path, part: &str| {
        let error = f.look(path).unwrap_err();
        assert!(error.contains(part), "{part}: {error}");
    };
    refused(&f.repo, "main checkout");
    std::os::unix::fs::symlink(&f.tree, f.base.join("link")).unwrap();
    refused(&f.base.join("link"), "leads through a link");
    std::os::unix::fs::symlink(&f.base, f.base.join("up")).unwrap();
    refused(&f.base.join("up/tree"), "leads through a link");
    fs::create_dir(f.base.join("plain")).unwrap();
    refused(&f.base.join("plain"), "not a worktree of this repository");
    refused(&f.tree.join("missing"), "not a worktree of this repository");
    // A worktree of another repository is judged by its own.
    git(&f.base, &["init", "-b", "main", "other"]);
    let other = f.base.join("other");
    git(
        &other,
        &["commit", "--no-gpg-sign", "--allow-empty", "-m", "x"],
    );
    git(&other, &["worktree", "add", "../foreign"]);
    let report = f.look(&f.base.join("foreign")).unwrap();
    assert_eq!(report.tree.project, other);
    git(&f.repo, &["worktree", "add", "../tree/build/inner"]);
    refused(&f.tree, "contains the worktree");
    git(&f.repo, &["worktree", "remove", "../tree/build/inner"]);
    git(
        &f.repo,
        &["worktree", "lock", "--reason", "on a disk", "../tree"],
    );
    refused(&f.tree, "locked (on a disk)");
    assert!(f.tree.join("file").exists());
}

#[test]
fn an_interrupted_removal_continues_but_only_with_the_same_folder() {
    let f = Fixture::new();
    let report = f.look(&f.tree).unwrap();
    record::add(&f.state(), &report, true).unwrap();
    // Git drops its entry before the last files are gone.
    let aside = f.base.join("aside");
    fs::rename(&f.tree, &aside).unwrap();
    git(&f.repo, &["worktree", "prune"]);
    fs::create_dir(&f.tree).unwrap();
    fs::write(f.tree.join("mine"), "unrelated").unwrap();
    assert!(f.look(&f.tree).unwrap_err().contains("another folder"));
    assert!(record::leftover(&f.state(), &f.tree).is_err());
    assert!(f.tree.join("mine").exists());
    fs::remove_dir_all(&f.tree).unwrap();
    fs::rename(&aside, &f.tree).unwrap();
    let report = f.look(&f.tree).unwrap();
    assert_eq!(kinds(&report, true), [Kind::Leftover]);
    assert!(report.resumed_branch);
    f.run(&report, &with_branch()).unwrap();
    assert!(!f.tree.exists() && !f.branch("topic"));
    assert!(record::find(&f.state(), &f.tree).unwrap().is_none());
}

#[test]
fn a_folder_that_is_gone_is_only_unregistered() {
    let f = Fixture::new();
    fs::remove_dir_all(&f.tree).unwrap();
    let report = f.look(&f.tree).unwrap();
    assert!(report.missing);
    f.run(&report, &Choice::default()).unwrap();
    assert_eq!(look::entries(&f.repo).unwrap().len(), 1);
}

#[test]
fn the_archive_command_runs_first_and_its_failure_keeps_the_worktree() {
    let f = Fixture::new();
    let report = f.look(&f.tree).unwrap();
    let choice = |text: &str| Choice {
        archive: Some(text.into()),
        ..Choice::default()
    };
    let failure = f
        .run(&report, &choice("echo why; false; echo no"))
        .unwrap_err();
    let Failure::Archive(output) = failure else {
        panic!("{failure:?}");
    };
    assert!(output.contains("exit status: 1\nwhy") && !output.contains("no"));
    assert!(f.tree.join("file").exists());
    let progress = Progress::default();
    progress.cancel.store(true, Relaxed);
    let slow = choice("sleep 60 & wait");
    let stopped = run(&report, &slow, &f.settings(), &f.state(), &progress);
    assert_eq!(stopped, Err(Failure::Archive("Stopped\n".into())));
    let text = "echo \"$SLC_BRANCH $PWD\" > \"$SLC_MAIN_CHECKOUT/log\"";
    f.run(&report, &choice(text)).unwrap();
    let log = fs::read_to_string(f.repo.join("log")).unwrap();
    assert_eq!(log, format!("topic {}\n", f.tree.display()));
    assert!(!f.tree.exists());
}
