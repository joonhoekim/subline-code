use super::{
    conflict::Side,
    inspect::{Snapshot, inspect},
    operation::Kind,
    status,
    task::{End, Order, Outcome, Run, Start, Step, Task, With},
    *,
};
use crate::{
    changes::{base, repo, repo::Repo},
    testing::{Duration, Instant, fs, git},
};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};

/// A bare remote on this disk, the user's clone and somebody else's.
pub struct Remote {
    pub base: PathBuf,
    pub root: PathBuf,
    pub other: PathBuf,
    _temp: tempfile::TempDir,
}

pub fn commit(root: &Path, file: &str, text: &str) -> String {
    fs::write(root.join(file), text).unwrap();
    git(root, &["add", "--", file]);
    git(
        root,
        &["commit", "-q", "-m", &format!("write {file} {text}")],
    );
    line(root, &["rev-parse", "HEAD"])
}

pub fn line(root: &Path, args: &[&str]) -> String {
    repo::line(root, args).unwrap_or_default()
}

fn settle(root: &Path) {
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.org"),
        ("commit.gpgsign", "false"),
        ("push.default", "simple"),
    ] {
        git(root, &["config", key, value]);
    }
}

pub fn remote() -> Remote {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (root, other) = (base.join("work"), base.join("other"));
    git(&base, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&base, &["init", "-q", "-b", "main", "work"]);
    settle(&root);
    git(&root, &["remote", "add", "origin", "../origin.git"]);
    commit(&root, "file", "one\n");
    git(&root, &["push", "-q", "-u", "origin", "main"]);
    git(&root, &["remote", "set-head", "origin", "main"]);
    git(&base, &["clone", "-q", "origin.git", "other"]);
    settle(&other);
    Remote {
        base,
        root,
        other,
        _temp: temp,
    }
}

impl Remote {
    pub fn look(&self) -> Arc<Snapshot> {
        Arc::new(inspect(&self.root, None).unwrap())
    }

    fn order(&self, task: Task, shown: Arc<Snapshot>) -> Order {
        Order {
            repo: Repo::below(&self.root, Path::new("")),
            task,
            shown,
        }
    }

    fn end(&self, run: &Run) -> Outcome {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(end) = run.end() {
                return end;
            }
            assert!(Instant::now() < deadline, "timed out: {:?}", run.task);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn run(&self, task: Task) -> End {
        self.run_shown(task, self.look())
    }

    fn run_shown(&self, task: Task, shown: Arc<Snapshot>) -> End {
        self.end(&Run::start(self.order(task, shown))).end
    }

    /// The commit of a branch on the remote.
    pub fn there(&self, branch: &str) -> String {
        let name = format!("refs/heads/{branch}");
        line(
            &self.base.join("origin.git"),
            &["rev-parse", "--verify", "-q", &name],
        )
    }

    pub fn head(&self) -> String {
        line(&self.root, &["rev-parse", "HEAD"])
    }

    pub fn topic(&self) {
        git(&self.root, &["switch", "-q", "--no-track", "-c", "topic"]);
    }

    /// Somebody else pushes a commit to a branch.
    pub fn arrives(&self, branch: &str, file: &str, text: &str) -> String {
        git(&self.other, &["fetch", "-q"]);
        git(&self.other, &["switch", "-q", branch]);
        git(&self.other, &["merge", "-q", "--ff-only", "@{upstream}"]);
        fs::write(self.other.join(file), text).unwrap();
        git(&self.other, &["add", "--", file]);
        let (name, email) = ("user.name=Colleague", "user.email=colleague@example.org");
        let subject = format!("write {file} {text}");
        let who = ["-c", name, "-c", email];
        git(
            &self.other,
            &[&who[..], &["commit", "-q", "-m", &subject]].concat(),
        );
        let id = line(&self.other, &["rev-parse", "HEAD"]);
        git(&self.other, &["push", "-q", "origin", branch]);
        id
    }

    fn target(&self) -> Target {
        self.look().target().unwrap().clone()
    }
}

fn done(end: &End) -> &str {
    match end {
        End::Done(text) => text,
        other => panic!("{other:?}"),
    }
}

fn changed(end: &End) -> &str {
    match end {
        End::Changed(text) => text,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_first_push_publishes_the_branch_and_makes_it_follow_the_remote_one() {
    let r = remote();
    r.topic();
    let head = commit(&r.root, "a", "1");
    let shown = r.look();
    assert_eq!((shown.upstream.as_ref(), shown.outgoing.count), (None, 1));
    let end = r.run(Task::Push(r.target()));
    assert!(done(&end).starts_with("Published origin/topic with 1 commit"));
    assert_eq!(r.there("topic"), head);
    let shown = r.look();
    assert!(shown.central() && shown.known_upstream().is_some());
    assert_eq!((shown.ahead, shown.outgoing.count), (0, 0));
    // Later pushes leave it at that.
    let head = commit(&r.root, "a", "2");
    let end = r.run(Task::Push(r.target()));
    assert_eq!(done(&end), "Pushed 1 commit to origin/topic");
    assert_eq!(r.there("topic"), head);
}

#[test]
fn a_push_sends_the_commits_that_were_shown_and_no_others() {
    let r = remote();
    commit(&r.root, "a", "1");
    let (shown, before) = (r.look(), r.there("main"));
    commit(&r.root, "a", "2");
    let to = shown.target().unwrap().clone();
    let end = r.run_shown(Task::Push(to), shown);
    assert!(changed(&end).contains("other commits"));
    assert_eq!(r.there("main"), before);
}

#[test]
fn a_push_to_a_fork_keeps_the_upstream() {
    let r = remote();
    git(&r.base, &["init", "-q", "--bare", "fork.git"]);
    git(&r.root, &["remote", "add", "fork", "../fork.git"]);
    git(&r.root, &["config", "remote.pushDefault", "fork"]);
    git(
        &r.root,
        &["switch", "-q", "-c", "topic", "--track", "origin/main"],
    );
    commit(&r.root, "a", "1");
    let to = r.target();
    assert_eq!(to.label(), "fork/topic");
    done(&r.run(Task::Push(to)));
    let up = line(&r.root, &["rev-parse", "--abbrev-ref", "@{upstream}"]);
    assert_eq!(up, "origin/main");
    assert_eq!(
        line(&r.base.join("fork.git"), &["rev-parse", "topic"]),
        r.head()
    );
    assert_eq!(r.there("topic"), "");
}

#[test]
fn a_remote_that_got_commits_refuses_the_push_and_says_so() {
    let r = remote();
    let theirs = r.arrives("main", "b", "1");
    commit(&r.root, "a", "1");
    let End::Failed(why) = r.run(Task::Push(r.target())) else {
        panic!()
    };
    assert!(why.contains("has commits that are not here"), "{why}");
    assert_eq!(r.there("main"), theirs);
}

#[test]
fn a_force_push_replaces_only_the_commits_that_were_shown() {
    let r = remote();
    r.topic();
    commit(&r.root, "a", "1");
    done(&r.run(Task::Push(r.target())));
    git(&r.root, &["commit", "-q", "--amend", "-m", "better"]);
    let shown = r.look();
    assert_eq!((shown.lost.count, shown.outgoing.count), (1, 1));
    // The old commit was here, so it is the user's own.
    assert!(shown.lost.commits[0].fate != Fate::Foreign);
    assert!(!shown.shared);
    let force = Task::Force(shown.target().unwrap().clone());

    // The remote moved. No fetch happened, so only the lease can tell.
    let theirs = r.arrives("topic", "b", "1");
    let End::Failed(why) = r.run_shown(force.clone(), shown.clone()) else {
        panic!()
    };
    assert!(why.contains("Nothing was replaced"), "{why}");
    assert_eq!(r.there("topic"), theirs);

    // A fetch in between must not renew the lease.
    git(&r.root, &["fetch", "-q"]);
    let end = r.run_shown(force, shown);
    assert!(changed(&end).contains("moved"));
    assert_eq!(r.there("topic"), theirs);

    // Now the foreign commit is shown and can be replaced.
    let shown = r.look();
    let fates: Vec<_> = shown.lost.commits.iter().map(|c| c.fate).collect();
    assert_eq!(fates[0], Fate::Foreign);
    assert!(fates[1] != Fate::Foreign);
    let end = r.run(Task::Force(shown.target().unwrap().clone()));
    assert_eq!(
        done(&end),
        "Replaced 2 commits on origin/topic with 1 commit"
    );
    assert_eq!(r.there("topic"), r.head());
}

#[test]
fn the_base_branch_is_marked_as_shared() {
    let r = remote();
    assert!(r.look().shared);
    r.topic();
    assert!(!r.look().shared);
}

#[test]
fn a_pull_fetches_and_only_goes_forward() {
    let r = remote();
    let theirs = r.arrives("main", "b", "1");
    // Nothing is known of it before the fetch.
    assert_eq!(r.look().incoming.count, 0);
    assert_eq!(done(&r.run(Task::Pull)), "Pulled 1 commit from origin/main");
    assert_eq!(r.head(), theirs);
    assert!(r.look().fetched.is_some());
    assert_eq!(done(&r.run(Task::Pull)), "Everything is up to date");

    r.arrives("main", "b", "2");
    let mine = commit(&r.root, "a", "1");
    assert_eq!(r.run(Task::Pull), End::Ask(With::Upstream, None));
    assert_eq!(r.head(), mine);
}

#[test]
fn a_sync_pulls_or_pushes_and_asks_when_both_are_due() {
    let r = remote();
    let mine = commit(&r.root, "a", "1");
    assert_eq!(done(&r.run(Task::Sync)), "Pushed 1 commit to origin/main");
    assert_eq!(r.there("main"), mine);
    let theirs = r.arrives("main", "b", "1");
    done(&r.run(Task::Sync));
    assert_eq!(r.head(), theirs);
    r.arrives("main", "b", "2");
    commit(&r.root, "a", "2");
    let there = r.there("main");
    assert_eq!(r.run(Task::Sync), End::Ask(With::Upstream, None));
    assert_eq!(r.there("main"), there);
}

#[test]
fn branches_that_went_apart_are_joined_by_a_rebase_or_a_merge() {
    for with_merge in [false, true] {
        let r = remote();
        let theirs = r.arrives("main", "b", "1");
        commit(&r.root, "a", "1");
        assert!(matches!(r.run(Task::Pull), End::Ask(..)));
        let task = if with_merge {
            Task::Merge
        } else {
            Task::Rebase
        };
        done(&r.run(task(With::Upstream)));
        let parents = line(&r.root, &["log", "-1", "--format=%P"]);
        assert_eq!(parents.contains(' '), with_merge);
        assert!(parents.contains(&theirs));
        assert!(!r.look().apart());
    }
}

#[test]
fn a_rebase_refuses_a_target_that_moved_since_it_was_shown() {
    let r = remote();
    commit(&r.root, "a", "1");
    r.arrives("main", "b", "1");
    git(&r.root, &["fetch", "-q"]);
    let shown = r.look();
    r.arrives("main", "b", "2");
    git(&r.root, &["fetch", "-q"]);
    let head = r.head();
    let end = r.run_shown(Task::Rebase(With::Upstream), shown);
    assert!(changed(&end).contains("moved"));
    assert_eq!(r.head(), head);
}

#[test]
fn changed_files_are_never_stashed_even_if_git_is_set_to() {
    let r = remote();
    git(&r.root, &["config", "rebase.autoStash", "true"]);
    git(&r.root, &["config", "merge.autoStash", "true"]);
    r.arrives("main", "file", "theirs\n");
    commit(&r.root, "a", "1");
    git(&r.root, &["fetch", "-q"]);
    fs::write(r.root.join("file"), "mine\n").unwrap();
    let head = r.head();
    for task in [Task::Rebase(With::Upstream), Task::Merge(With::Upstream)] {
        assert!(matches!(r.run(task), End::Failed(_)));
        assert_eq!(r.head(), head);
        assert_eq!(fs::read_to_string(r.root.join("file")).unwrap(), "mine\n");
        assert_eq!(line(&r.root, &["stash", "list"]), "");
    }
}

/// A topic branch and main that changed the same line.
fn conflicted(r: &Remote) {
    r.topic();
    commit(&r.root, "file", "topic\n");
    commit(&r.root, "later", "1");
    r.arrives("main", "file", "main\n");
    assert_eq!(r.run(Task::Look(With::Base)), End::Ask(With::Base, None));
}

#[test]
fn a_rebase_stops_at_a_conflict_with_the_sides_named_by_branch() {
    let r = remote();
    conflicted(&r);
    let End::Paused(text) = r.run(Task::Rebase(With::Base)) else {
        panic!()
    };
    assert!(text.contains("1 file in conflict"), "{text}");
    let shown = r.look();
    let operation = shown.operation.as_ref().unwrap();
    assert_eq!(operation.kind, Kind::Rebase);
    assert_eq!(operation.branch.as_deref(), Some("topic"));
    assert_eq!(operation.step, Some((1, 2)));
    // In a rebase "ours" is the branch below, not the user's own.
    assert_eq!(shown.sides, ["origin/main", "topic"]);
    assert_eq!(status::read(&r.root).unwrap().busy, Some(Kind::Rebase));

    let path = PathBuf::from("file");
    let end = r.run(Task::Take(path, Side::Second));
    assert_eq!(done(&end), "file is as on topic");
    assert_eq!(fs::read_to_string(r.root.join("file")).unwrap(), "topic\n");
    assert!(r.look().conflicts.is_empty());
    done(&r.run(Task::Go(Kind::Rebase, Step::Continue)));
    let shown = r.look();
    assert_eq!(
        (shown.operation.is_none(), shown.branch.as_deref()),
        (true, Some("topic"))
    );
    assert_eq!(shown.base.as_ref().unwrap().new.count, 0);
}

#[test]
fn an_abort_returns_and_a_skip_goes_on_without_the_commit() {
    let r = remote();
    conflicted(&r);
    let head = r.head();
    assert!(matches!(r.run(Task::Rebase(With::Base)), End::Paused(_)));
    let shown = r.look();
    assert_eq!(shown.operation.as_ref().unwrap().back.as_ref(), Some(&head));
    // An edit since the question would be lost too.
    commit_nothing_but_edit(&r.root);
    let abort = Task::Go(Kind::Rebase, Step::Abort);
    let end = r.run_shown(abort.clone(), shown);
    assert!(changed(&end).contains("Nothing was done"));
    done(&r.run(abort));
    assert_eq!(r.head(), head);

    assert!(matches!(r.run(Task::Rebase(With::Base)), End::Paused(_)));
    done(&r.run(Task::Go(Kind::Rebase, Step::Skip)));
    assert_eq!(fs::read_to_string(r.root.join("file")).unwrap(), "main\n");
    assert!(r.root.join("later").exists());
}

fn commit_nothing_but_edit(root: &Path) {
    fs::write(root.join("new"), "x").unwrap();
    git(root, &["add", "new"]);
}

#[test]
fn a_merge_cherry_pick_and_revert_are_recognised_and_aborted() {
    let r = remote();
    conflicted(&r);
    let head = r.head();
    for (kind, args) in [
        (Kind::Merge, ["merge", "origin/main"]),
        (Kind::Pick, ["cherry-pick", "origin/main"]),
        (Kind::Revert, ["revert", "HEAD~1"]),
    ] {
        if kind == Kind::Revert {
            commit(&r.root, "file", "again\n");
            git(&r.root, &["switch", "-q", "-C", "topic", "HEAD"]);
        }
        let before = r.head();
        let args = if kind == Kind::Revert {
            [args[0], "HEAD~2"]
        } else {
            args
        };
        let out = repo::command(&r.root).args(args).output().unwrap();
        assert!(!out.status.success());
        let shown = r.look();
        let found = shown.operation.as_ref().unwrap();
        assert_eq!(found.kind, kind);
        assert_eq!(shown.sides[0], "topic");
        if kind == Kind::Merge {
            assert_eq!(shown.sides[1], "origin/main");
            assert_eq!(found.title(), "Merging origin/main into topic");
        }
        done(&r.run(Task::Go(kind, Step::Abort)));
        assert_eq!(r.head(), before);
        assert!(r.look().operation.is_none());
    }
    assert!(r.head() != head);
}

#[test]
fn taking_a_side_without_the_file_deletes_it() {
    let r = remote();
    r.topic();
    git(&r.root, &["rm", "-q", "file"]);
    git(&r.root, &["commit", "-q", "-m", "gone"]);
    r.arrives("main", "file", "main\n");
    git(&r.root, &["fetch", "-q"]);
    let merge = |r: &Remote| assert!(matches!(r.run(Task::Merge(With::Base)), End::Paused(_)));
    merge(&r);
    let shown = r.look();
    assert_eq!(
        shown.conflicts[0].describe(&shown.sides),
        "deleted on topic"
    );
    done(&r.run(Task::Take("file".into(), Side::First)));
    assert!(!r.root.join("file").exists());
    assert!(r.look().conflicts.is_empty());
    done(&r.run(Task::Go(Kind::Merge, Step::Continue)));
}

#[test]
fn branches_are_switched_created_and_followed() {
    let r = remote();
    git(&r.other, &["switch", "-q", "-c", "theirs"]);
    commit(&r.other, "t", "1");
    git(&r.other, &["push", "-q", "-u", "origin", "theirs"]);
    done(&r.run(Task::Fetch));
    let all = list::read(&r.root).unwrap();
    let names: Vec<_> = all.iter().map(|b| b.name()).collect();
    // The remote's main is the one that main follows, so it is not listed.
    assert_eq!(names, ["main", "origin/theirs"]);
    let start = Start::Remote {
        full: all[1].full.clone(),
        name: "theirs".into(),
    };
    done(&r.run(Task::Switch(start)));
    assert!(r.look().central());

    // A branch from another one remembers what it is compared with.
    let start = Start::New {
        name: "stacked".into(),
        at: r.head(),
        from: Some("refs/heads/theirs".into()),
    };
    done(&r.run(Task::Switch(start)));
    let base = r.look().base.clone().unwrap();
    assert_eq!((base.name(), base.chosen), ("theirs", true));

    // A file that changed after the question was not part of the answer.
    let shown = r.look();
    fs::write(r.root.join("t"), "mine").unwrap();
    let main = Task::Switch(Start::Local("main".into()));
    let end = r.run_shown(main, shown);
    assert!(changed(&end).contains("t changed in the meantime"));

    // Changes that are in the way stop the switch and stay.
    let End::Failed(why) = r.run(Task::Switch(Start::Local("main".into()))) else {
        panic!()
    };
    assert!(why.contains("overwrite") && why.contains('t'), "{why}");
    assert_eq!(fs::read_to_string(r.root.join("t")).unwrap(), "mine");
    assert_eq!(r.look().branch.as_deref(), Some("stacked"));
}

#[test]
fn the_base_is_chosen_per_branch_and_reset() {
    let r = remote();
    git(&r.root, &["branch", "release"]);
    r.topic();
    commit(&r.root, "a", "1");
    let base = |r: &Remote| {
        let base = r.look().base.clone().unwrap();
        (base.name().to_owned(), base.chosen)
    };
    assert_eq!(base(&r), ("origin/main".into(), false));
    done(&r.run(Task::Compare(Some("refs/heads/release".into()))));
    assert_eq!(base(&r), ("release".into(), true));
    assert_eq!(
        base::find(&r.root, "refs/heads/topic").unwrap().full,
        "refs/heads/release"
    );
    git(&r.root, &["branch", "-D", "release"]);
    let shown = r.look();
    assert_eq!(shown.missing.as_deref(), Some("refs/heads/release"));
    assert_eq!(base(&r).0, "origin/main");
    done(&r.run(Task::Compare(None)));
    assert_eq!(r.look().missing, None);
}

#[test]
fn a_command_that_hangs_can_be_cancelled() {
    let r = remote();
    let ready = r.base.join("ready");
    let hook = r.root.join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let script = format!("#!/bin/sh\ntouch '{}'\nexec sleep 600\n", ready.display());
    fs::write(&hook, script).unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    commit(&r.root, "a", "1");
    let before = r.there("main");
    let shown = r.look();
    let run = Run::start(r.order(Task::Push(r.target()), shown));
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready.exists() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    run.stop();
    let End::Stopped(text) = r.end(&run).end else {
        panic!()
    };
    // The remote decides alone, so nobody can say that it got nothing.
    assert!(text.contains("can have the commits already"), "{text}");
    assert_eq!(r.there("main"), before);
}

#[test]
fn the_panel_line_counts_both_directions() {
    let r = remote();
    let words = || status::read(&r.root).unwrap().words();
    assert_eq!(words(), ("main".into(), "✓".into()));
    r.arrives("main", "b", "1");
    commit(&r.root, "a", "1");
    git(&r.root, &["fetch", "-q"]);
    assert_eq!(words().1, "↑1 ↓1");
    r.topic();
    assert_eq!(words(), ("topic".into(), "Not published".into()));
    git(&r.root, &["switch", "-q", "--detach"]);
    assert!(words().0.starts_with("No branch, at "));
}

/// Run Git for a state that it ends in with a failure.
fn fails(root: &Path, args: &[&str]) {
    let out = repo::command(root).args(args).output().unwrap();
    assert!(!out.status.success(), "{args:?}");
}

#[test]
fn a_dropped_commit_of_somebody_else_is_theirs_even_if_it_was_here() {
    let r = remote();
    r.topic();
    commit(&r.root, "a", "1");
    done(&r.run(Task::Push(r.target())));
    r.arrives("topic", "b", "theirs");
    done(&r.run(Task::Pull));
    git(&r.root, &["reset", "-q", "--hard", "HEAD~1"]);
    commit(&r.root, "a", "2");
    let shown = r.look();
    assert_eq!(shown.lost.commits[0].fate, Fate::Earlier);
    assert_eq!((shown.lost.count, shown.lost.others()), (1, 1));
    assert!(!shown.rewritten());
}

#[test]
fn without_a_reflog_no_commit_counts_as_the_users_own() {
    let r = remote();
    git(&r.root, &["config", "core.logAllRefUpdates", "false"]);
    r.topic();
    commit(&r.root, "a", "1");
    done(&r.run(Task::Push(r.target())));
    commit(&r.root, "a", "2");
    git(&r.root, &["reset", "-q", "--hard", "HEAD~2"]);
    commit(&r.root, "a", "3");
    let shown = r.look();
    assert_eq!(shown.lost.commits[0].fate, Fate::Foreign);
    assert_eq!(shown.lost.others(), 1);
}

#[test]
fn a_side_of_a_submodule_is_the_commit_of_that_side() {
    let r = remote();
    let module = r.base.join("module");
    git(&r.base, &["init", "-q", "-b", "main", "module"]);
    settle(&module);
    let first = commit(&module, "x", "1");
    let ours = commit(&module, "x", "2");
    git(&module, &["switch", "-q", "-c", "other", &first]);
    let theirs = commit(&module, "y", "3");
    let link = |id: &str| format!("160000,{id},module");
    let record = |id: &str| {
        git(
            &r.root,
            &["update-index", "--add", "--cacheinfo", &link(id)],
        );
        git(&r.root, &["commit", "-q", "-m", "module"]);
    };
    git(&r.base, &["clone", "-q", "module", "work/module"]);
    record(&first);
    git(&r.root, &["push", "-q"]);
    r.topic();
    record(&ours);
    git(&r.root.join("module"), &["checkout", "-q", &ours]);
    git(&r.root, &["switch", "-q", "main"]);
    record(&theirs);
    git(&r.root, &["switch", "-q", "topic"]);
    for (side, id) in [(Side::First, &ours), (Side::Second, &theirs)] {
        fails(&r.root, &["merge", "main"]);
        assert_eq!(r.look().conflicts.len(), 1);
        done(&r.run(Task::Take("module".into(), side)));
        let staged = line(&r.root, &["rev-parse", ":module"]);
        assert_eq!(&staged, id);
        assert!(r.look().conflicts.is_empty());
        git(&r.root, &["reset", "-q", "--merge"]);
    }
}

#[test]
fn an_abort_names_only_the_files_it_resets() {
    let r = remote();
    commit(&r.root, "other", "1");
    git(&r.root, &["push", "-q"]);
    conflicted(&r);
    let path = r.root.join("other");
    for (kind, args, kept) in [
        (Kind::Merge, ["merge", "origin/main"], true),
        (Kind::Pick, ["cherry-pick", "origin/main"], true),
        (Kind::Rebase, ["rebase", "origin/main"], false),
    ] {
        fails(&r.root, &args);
        fs::write(&path, "edit").unwrap();
        let shown = r.look();
        let lost = shown.operation.as_ref().unwrap().loses(&shown);
        assert_eq!(lost.contains(&&PathBuf::from("other")), !kept, "{kind:?}");
        done(&r.run(Task::Go(kind, Step::Abort)));
        assert_eq!(fs::read_to_string(&path).unwrap() == "edit", kept);
        git(&r.root, &["checkout", "-q", "other"]);
    }
}

#[test]
fn a_skip_does_nothing_when_other_files_changed_since_the_question() {
    let r = remote();
    conflicted(&r);
    assert!(matches!(r.run(Task::Rebase(With::Base)), End::Paused(_)));
    let shown = r.look();
    commit_nothing_but_edit(&r.root);
    let end = r.run_shown(Task::Go(Kind::Rebase, Step::Skip), shown);
    assert!(changed(&end).contains("Nothing was done"));
    assert!(r.root.join("new").exists());
}

#[test]
fn a_patch_series_says_where_an_abort_returns_to() {
    let r = remote();
    r.topic();
    commit(&r.root, "new", "1");
    commit(&r.root, "file", "topic\n");
    let patches = r.base.join("patches");
    let to = patches.to_str().unwrap();
    git(&r.root, &["format-patch", "-q", "main", "-o", to]);
    git(&r.root, &["switch", "-q", "main"]);
    let before = commit(&r.root, "file", "main\n");
    let mut all: Vec<_> = fs::read_dir(&patches).unwrap().collect();
    all.sort_by_key(|e| e.as_ref().unwrap().file_name());
    let all: Vec<_> = all.into_iter().map(|e| e.unwrap().path()).collect();
    let mut args = vec!["am", "-3"];
    args.extend(all.iter().map(|p| p.to_str().unwrap()));
    fails(&r.root, &args);
    let shown = r.look();
    let found = shown.operation.as_ref().unwrap();
    assert_eq!((found.kind, found.step), (Kind::Apply, Some((2, 2))));
    // The first patch is a commit already, and the abort drops it.
    assert_eq!((found.back.as_ref(), found.made), (Some(&before), 1));
    assert_eq!(shown.sides, ["main", "the patch"]);
    done(&r.run(Task::Take("file".into(), Side::Second)));
    assert_eq!(fs::read_to_string(r.root.join("file")).unwrap(), "topic\n");
    done(&r.run(Task::Go(Kind::Apply, Step::Abort)));
    assert_eq!(r.head(), before);
    fails(&r.root, &args);
    done(&r.run(Task::Go(Kind::Apply, Step::Skip)));
    assert_ne!(r.head(), before);
}

#[test]
fn a_side_has_the_name_of_the_branch_that_was_asked_for() {
    let r = remote();
    conflicted(&r);
    // Another worktree's branch starts at the same commit.
    git(&r.root, &["branch", "--no-track", "agent", "origin/main"]);
    assert!(matches!(r.run(Task::Rebase(With::Base)), End::Paused(_)));
    assert_eq!(r.look().sides, ["origin/main", "topic"]);
    done(&r.run(Task::Go(Kind::Rebase, Step::Abort)));
    fails(&r.root, &["merge", "agent"]);
    assert_eq!(r.look().sides, ["topic", "agent"]);
}

#[test]
fn a_file_in_the_way_is_named_without_the_progress_of_the_fetch() {
    let r = remote();
    r.arrives("main", "blocked", "theirs");
    fs::write(r.root.join("blocked"), "mine").unwrap();
    let End::Failed(why) = r.run(Task::Pull) else {
        panic!()
    };
    assert!(why.contains("new here: blocked. Commit"), "{why}");
    let text = fs::read_to_string(r.root.join("blocked")).unwrap();
    assert_eq!(text, "mine");
}

#[test]
fn a_rebase_that_stops_part_way_does_not_claim_that_nothing_changed() {
    let r = remote();
    conflicted(&r);
    assert!(matches!(r.run(Task::Rebase(With::Base)), End::Paused(_)));
    fs::write(r.root.join("later"), "mine").unwrap();
    done(&r.run(Task::Take("file".into(), Side::Second)));
    let go = Task::Go(Kind::Rebase, Step::Continue);
    let End::Failed(why) = r.run(go.clone()) else {
        panic!()
    };
    assert!(
        why.contains("rebase still waits") && why.contains("later"),
        "{why}"
    );
    fs::remove_file(r.root.join("later")).unwrap();
    done(&r.run(go));
}

#[test]
fn a_pick_that_became_empty_says_to_skip_it() {
    let r = remote();
    conflicted(&r);
    fails(&r.root, &["cherry-pick", "origin/main"]);
    done(&r.run(Task::Take("file".into(), Side::First)));
    let End::Failed(why) = r.run(Task::Go(Kind::Pick, Step::Continue)) else {
        panic!()
    };
    assert!(why.contains("Skip it"), "{why}");
    done(&r.run(Task::Go(Kind::Pick, Step::Skip)));
}

#[test]
fn a_sync_says_what_it_could_not_push() {
    let r = remote();
    git(
        &r.base,
        &["clone", "-q", "--bare", "origin.git", "fork.git"],
    );
    git(&r.root, &["remote", "add", "fork", "../fork.git"]);
    git(&r.root, &["config", "remote.pushDefault", "fork"]);
    commit(&r.root, "a", "1");
    done(&r.run(Task::Push(r.target())));
    git(&r.root, &["commit", "-q", "--amend", "-m", "better"]);
    let End::Paused(text) = r.run(Task::Sync) else {
        panic!()
    };
    assert!(text.contains("1 commit not pushed. fork/main"), "{text}");
}

#[test]
fn commits_on_no_branch_are_counted_before_a_switch() {
    let r = remote();
    git(&r.root, &["switch", "-q", "--detach"]);
    assert_eq!(r.look().loose.count, 0);
    commit(&r.root, "a", "1");
    assert_eq!(r.look().loose.count, 1);
    git(&r.root, &["tag", "kept"]);
    assert_eq!(r.look().loose.count, 0);
}

#[test]
fn a_password_in_an_address_is_not_shown() {
    let address = "https://user:s3cret@127.0.0.1:1/x";
    assert_eq!(without_password(address), "https://127.0.0.1:1/x");
    for plain in ["origin", "git@host:a/b", "https://host/a@b"] {
        assert_eq!(without_password(plain), plain);
    }
    let r = remote();
    r.topic();
    git(&r.root, &["config", "branch.topic.remote", address]);
    git(
        &r.root,
        &["config", "branch.topic.merge", "refs/heads/topic"],
    );
    let run = Run::start(r.order(Task::Push(r.target()), r.look()));
    let End::Failed(why) = r.end(&run).end else {
        panic!()
    };
    let output = run.output.lock().unwrap().lines().join("\n");
    assert!(output.contains("127.0.0.1"), "{output}");
    for text in [why, output, r.target().label(), run.task.doing()] {
        assert!(!text.contains("s3cret"), "{text}");
    }
}

#[test]
fn edits_inside_a_submodule_do_not_stop_a_rebase() {
    let r = remote();
    git(&r.base, &["clone", "-q", "origin.git", "work/module"]);
    git(&r.root, &["add", "module"]);
    git(&r.root, &["commit", "-q", "-m", "module"]);
    fs::write(r.root.join("module/file"), "edit").unwrap();
    assert_eq!(r.look().changed, Vec::<PathBuf>::new());
    r.arrives("main", "b", "1");
    assert_eq!(r.run(Task::Pull), End::Ask(With::Upstream, None));
    done(&r.run(Task::Rebase(With::Upstream)));
}

#[test]
fn a_fetch_that_failed_does_not_count_as_the_last_one() {
    let r = remote();
    assert!(r.look().fetched.is_none());
    git(&r.root, &["remote", "set-url", "origin", "../nowhere"]);
    assert!(matches!(r.run(Task::Fetch), End::Failed(_)));
    assert!(r.root.join(".git/FETCH_HEAD").exists());
    assert!(r.look().fetched.is_none());
}
