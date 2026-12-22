//! The commands about issues and pull requests, with stand-ins for `gh` and
//! for the server that Git fetches from.
#![recursion_limit = "256"]
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct World {
    temp: tempfile::TempDir,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_owned()
}

impl World {
    /// A clone of `o/r` in `work`, and `fork/r` with one more commit.
    fn new() -> Self {
        let world = Self {
            temp: tempfile::tempdir().unwrap(),
        };
        let ssh = world.path("ssh");
        // Called with a host and a command such as git-upload-pack 'o/r.git'.
        fs::write(
            &ssh,
            "#!/bin/sh\nfor last; do :; done\ncd \"$FAKE_FORGE/server\" && eval \"$last\"\n",
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let work = world.path("work");
        let server = world.path("server/o/r.git");
        fs::create_dir_all(&server).unwrap();
        fs::create_dir(&work).unwrap();
        world.git(&server, &["init", "-q", "--bare", "-b", "main"]);
        world.git(&work, &["init", "-q", "-b", "main"]);
        world.git(
            &work,
            &["remote", "add", "origin", "git@github.com:o/r.git"],
        );
        world.commit("first");
        world.git(&work, &["push", "-q", "origin", "main"]);
        world
    }

    fn path(&self, name: &str) -> PathBuf {
        self.temp.path().canonicalize().unwrap().join(name)
    }

    fn command(&self, program: &str, dir: &Path) -> Command {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake");
        let old = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(fake).chain(std::env::split_paths(&old));
        let mut command = Command::new(program);
        command
            .current_dir(dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("FAKE_FORGE", self.temp.path())
            .env("GIT_SSH_COMMAND", self.path("ssh"))
            .env("SUBLINE_CODE_STATE_DIR", self.path("state"))
            .env("SUBLINE_TERMINAL_SOCKET", self.path("daemon.sock"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("HOME", self.temp.path());
        command
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.command("git", dir).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?} {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn commit(&self, name: &str) -> String {
        let work = self.path("work");
        let who = ["-c", "user.name=T", "-c", "user.email=t@example.org"];
        let commit = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", name];
        self.git(&work, &[&who[..], &commit[..]].concat());
        self.git(&work, &["rev-parse", "HEAD"])
    }

    fn answer(&self, value: &Value) {
        self.script(&format!("cat <<'END'\n{value}\nEND\n"));
    }

    fn script(&self, script: &str) {
        fs::write(self.temp.path().join("gh"), script).unwrap();
    }

    fn slc(&self, args: &[&str]) -> Output {
        let program = env!("CARGO_BIN_EXE_subline-code");
        let mut command = self.command(program, &self.path("work"));
        command.args(args).output().unwrap()
    }

    fn done(&self, args: &[&str]) -> String {
        let output = self.slc(args);
        assert!(output.status.success(), "{args:?} {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn pull(&self, number: u64, branch: &str, head: &str, source: &str) {
        self.answer(&json!({"data": {"repository": {"parent": null, "n": {
            "__typename": "PullRequest", "number": number, "title": "Fix",
            "url": format!("https://github.com/o/r/pull/{number}"),
            "state": "OPEN", "isDraft": false, "author": {"login": "ann"},
            "headRefName": branch, "headRefOid": head, "baseRefName": "main",
            "mergeable": "MERGEABLE", "reviewDecision": null,
            "updatedAt": "2026-12-22T09:24:02Z", "maintainerCanModify": source != "o/r",
            "isCrossRepository": source != "o/r",
            "headRepository": {"nameWithOwner": source},
            "baseRepository": {"nameWithOwner": "o/r"},
            "reviewThreads": {"nodes": []}, "statusCheckRollup": null
        }}}}));
    }
}

#[test]
fn status_names_the_command_that_fixes_the_login() {
    let world = World::new();
    world.script("echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4");
    let output = world.slc(&["forge", "status"]);
    assert!(!output.status.success());
    let said = text(&output.stdout);
    assert!(said.contains("Repository  github.com/o/r"), "{said}");
    assert!(
        said.contains("Fix         gh auth login --hostname github.com"),
        "{said}"
    );
    let output = world.slc(&["forge", "status", "--json"]);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["problem"]["code"], "not_logged_in");
    assert_eq!(value["ok"], false);
}

#[test]
fn links_are_stored_without_the_network() {
    let world = World::new();
    world.script("echo 'error connecting to api.github.com' >&2; exit 1");
    world.done(&["worktree", "link", "#7"]);
    world.done(&["worktree", "link", "https://github.com/other/x/pull/3?a=b"]);
    let links = world.done(&["worktree", "links"]);
    assert!(
        links.contains("o/r#7") && links.contains("other/x/pull/3"),
        "{links}"
    );
    world.done(&["worktree", "unlink", "7"]);
    let links: Value = serde_json::from_str(&world.done(&["worktree", "links", "--json"])).unwrap();
    assert_eq!(links.as_array().unwrap().len(), 1);
    assert!(!world.slc(&["worktree", "unlink", "7"]).status.success());
}

#[test]
fn a_worktree_for_an_issue_gets_a_name_and_the_link_and_is_offered_again() {
    let world = World::new();
    world.answer(&json!({"data": {"repository": {"parent": null, "n": {
        "__typename": "Issue", "number": 12, "title": "Crash on Start!", "state": "OPEN",
        "url": "https://github.com/o/r/issues/12", "updatedAt": "2026-12-22T09:24:02Z",
        "author": {"login": "ann"}
    }}}}));
    let path = world.done(&["worktree", "add", "--from", "#12"]);
    assert_eq!(path, world.path("work-12-crash-on-start").to_str().unwrap());
    let links = world.done(&["worktree", "links", "--repo", &path]);
    assert!(links.starts_with("o/r#12  issue"), "{links}");
    let again = world.slc(&["worktree", "add", "--from", "12"]);
    assert_eq!(text(&again.stdout), path);
    assert!(text(&again.stderr).contains("already has a worktree"));
    world.git(&world.path("work"), &["worktree", "remove", &path]);
    let output = world.slc(&["worktree", "add", "--from", "12"]);
    assert_eq!(text(&output.stdout), path);
    let said = text(&output.stderr);
    assert!(said.contains("existing branch 12-crash-on-start"), "{said}");
}

#[test]
fn a_worktree_for_a_pull_request_has_its_commits_and_pushes_to_its_branch() {
    let world = World::new();
    let work = world.path("work");
    let head = world.commit("their work");
    world.git(
        &work,
        &[
            "push",
            "-q",
            "origin",
            "HEAD:refs/heads/fix",
            "HEAD:refs/pull/7/head",
        ],
    );
    let other = world.commit("from a fork");
    world.git(&work, &["push", "-q", "origin", "HEAD:refs/pull/8/head"]);
    world.git(&work, &["reset", "-q", "--hard", "origin/main"]);

    world.pull(7, "fix", &head, "o/r");
    let path = world.done(&["worktree", "add", "--from", "https://github.com/o/r/pull/7"]);
    let path = PathBuf::from(path);
    assert_eq!(world.git(&path, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        world.git(&path, &["rev-parse", "--abbrev-ref", "@{u}"]),
        "origin/fix"
    );

    // The main of a fork is not our main.
    world.pull(8, "main", &other, "fork/r");
    let path = PathBuf::from(world.done(&["worktree", "add", "--from", "8"]));
    assert_eq!(world.git(&path, &["branch", "--show-current"]), "fork-main");
    assert_eq!(world.git(&path, &["rev-parse", "HEAD"]), other);
    let remote = world.git(&path, &["config", "branch.fork-main.pushRemote"]);
    assert_eq!(remote, "git@github.com:fork/r.git");
    let merge = world.git(&path, &["config", "branch.fork-main.merge"]);
    assert_eq!(merge, "refs/heads/main");
}

#[test]
fn issues_print_as_text_behind_a_bar_and_as_json() {
    let world = World::new();
    world.script(
        r#"case "$*" in
*'issue view 5'*) cat <<'END'
{"number":5,"title":"Crash","url":"https://github.com/o/r/issues/5","state":"OPEN",
 "author":{"login":"eve"},"labels":[],"assignees":[],"updatedAt":"2026-12-22T09:24:02Z",
 "body":"run this\u001b[2J now","comments":[]}
END
;;
*) echo '{"data":{"repository":{"parent":null}}}';;
esac"#,
    );
    let shown = world.done(&["issue", "show", "5"]);
    assert!(shown.contains("\n  | run this[2J now"), "{shown}");
    let value: Value =
        serde_json::from_str(&world.done(&["issue", "show", "5", "--json"])).unwrap();
    assert_eq!(value["title"], "Crash");
    assert!(
        !world
            .slc(&["issue", "show", "5", "--wrong"])
            .status
            .success()
    );
}

#[test]
fn a_branch_of_a_fork_never_takes_the_name_of_one_of_ours() {
    let world = World::new();
    let work = world.path("work");
    let ours = world.git(&work, &["rev-parse", "HEAD"]);
    world.git(&work, &["push", "-q", "origin", "HEAD:refs/heads/release"]);
    world.git(&work, &["fetch", "-q", "origin"]);
    let theirs = world.commit("from a fork");
    world.git(&work, &["push", "-q", "origin", "HEAD:refs/pull/8/head"]);
    world.git(&work, &["reset", "-q", "--hard", "origin/main"]);
    for (branch, local) in [
        ("origin/main", "fork-origin/main"),
        ("release", "fork-release"),
        ("--force", "fork---force"),
    ] {
        world.pull(8, branch, &theirs, "fork/r");
        let path = PathBuf::from(world.done(&["worktree", "add", "--from", "8"]));
        assert_eq!(world.git(&path, &["branch", "--show-current"]), local);
        assert_eq!(world.git(&path, &["rev-parse", "HEAD"]), theirs);
        assert_eq!(world.git(&work, &["rev-parse", "origin/main"]), ours);
        world.git(&work, &["worktree", "remove", path.to_str().unwrap()]);
    }
}

#[test]
fn a_repository_that_was_renamed_still_gives_its_pull_requests() {
    let world = World::new();
    let work = world.path("work");
    let head = world.commit("their work");
    let push = ["HEAD:refs/heads/fix", "HEAD:refs/pull/7/head"];
    world.git(&work, &[&["push", "-q", "origin"][..], &push].concat());
    world.git(&work, &["reset", "-q", "--hard", "origin/main"]);
    // The remote says o/r, and the service calls it new/name.
    world.pull(7, "fix", &head, "new/name");
    let script = fs::read_to_string(world.temp.path().join("gh")).unwrap();
    world.script(&script.replace(r#""nameWithOwner":"o/r""#, r#""nameWithOwner":"new/name""#));
    let path = PathBuf::from(world.done(&["worktree", "add", "--from", "7"]));
    assert_eq!(world.git(&path, &["branch", "--show-current"]), "fix");
    assert_eq!(
        world.git(&path, &["rev-parse", "--abbrev-ref", "@{u}"]),
        "origin/fix"
    );
}

#[test]
fn project_settings_apply_but_a_fork_gets_no_files_and_runs_no_setup_command() {
    let world = World::new();
    let work = world.path("work");
    fs::write(work.join(".git/info/exclude"), ".env\n").unwrap();
    fs::write(work.join(".env"), "KEY=1").unwrap();
    let set = |args: &[&str]| world.done(&[&["project", "settings", "set"], args].concat());
    set(&["copy", ".env"]);
    set(&["worktrees", "../trees/{branch}"]);
    world.answer(&json!({"data": {"repository": {"parent": null, "n": {
        "__typename": "Issue", "number": 12, "title": "Crash",
        "url": "https://github.com/o/r/issues/12", "state": "OPEN"
    }}}}));
    let path = PathBuf::from(world.done(&["worktree", "add", "--from", "12"]));
    assert_eq!(path.parent(), Some(&*world.path("trees")));
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "KEY=1");

    let theirs = world.commit("from a fork");
    world.git(&work, &["push", "-q", "origin", "HEAD:refs/pull/8/head"]);
    world.git(&work, &["reset", "-q", "--hard", "origin/main"]);
    set(&["setup", "touch ran"]);
    world.pull(8, "fix", &theirs, "fork/r");
    let output = world.slc(&["worktree", "add", "--from", "8", "--copy-all"]);
    let said = text(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("Setup command not run"), "{said}");
    assert!(
        said.contains("1 ignored file, 5 B not copied") && said.contains("from a fork"),
        "{said}"
    );
    assert!(!said.contains("session #"), "{said}");
    let path = PathBuf::from(text(&output.stdout));
    assert_eq!(world.git(&path, &["rev-parse", "HEAD"]), theirs);
    assert!(!path.join("ran").exists() && !path.join(".env").exists());

    // Later it takes a decision. Nobody can be asked here.
    let setup = |folder: &Path, args: &[&str]| {
        let folder = folder.to_str().unwrap();
        let output = world.slc(&[&["worktree", "setup", folder], args].concat());
        (output.status.success(), text(&output.stderr))
    };
    let (done, said) = setup(&path, &[]);
    assert!(!done && said.contains("--no-copy"), "{said}");
    assert!(said.contains("    .env\n"), "{said}");
    assert!(!path.join(".env").exists());
    // Without a setup command the files are all there is.
    world.done(&["project", "settings", "unset", "setup"]);
    let (done, said) = setup(&path, &["--no-copy"]);
    assert!(!done && said.contains("no setup command"), "{said}");
    let (done, said) = setup(&path, &["--copy"]);
    assert!(done, "{said}");
    assert_eq!(fs::read_to_string(path.join(".env")).unwrap(), "KEY=1");
    // Once is enough.
    let (done, said) = setup(&path, &[]);
    assert!(!done && said.contains("no setup command"), "{said}");
}

/// A request has a time limit only as long as somebody measures it.
#[cfg(target_os = "linux")]
#[test]
fn a_request_ends_with_the_command_that_made_it() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let world = World::new();
    world.script("echo $$ > \"$FAKE_FORGE/pid.new\"; mv \"$FAKE_FORGE/pid.new\" \"$FAKE_FORGE/pid\"; exec sleep 300");
    let program = env!("CARGO_BIN_EXE_subline-code");
    let mut command = world.command(program, &world.path("work"));
    let mut slc = command.args(["issue", "list"]).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        while !done() {
            assert!(Instant::now() < end, "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    };
    let pid = world.path("pid");
    wait("the request starts", &|| pid.exists());
    let process = format!("/proc/{}", text(&fs::read(&pid).unwrap()));
    slc.kill().unwrap();
    slc.wait().unwrap();
    wait("the request ends", &|| {
        // It can stay as a zombie until init collects it.
        let stat = fs::read_to_string(format!("{process}/stat"));
        stat.is_err() || stat.is_ok_and(|s| s.contains(") Z "))
    });
}

/// Everything `slc pr` reads about a pull request with a failed check.
fn whole() -> Value {
    let page = json!({"hasPreviousPage": false});
    json!({"data": {"viewer": {"login": "me"}, "repository": {
    "parent": null, "mergeCommitAllowed": true, "squashMergeAllowed": true,
    "rebaseMergeAllowed": false, "viewerDefaultMergeMethod": "SQUASH",
    "deleteBranchOnMerge": false, "autoMergeAllowed": false, "viewerPermission": "WRITE",
    "defaultBranchRef": {"name": "main"},
    "pullRequest": {
        "number": 7, "title": "Fix", "url": "https://github.com/o/r/pull/7",
        "state": "OPEN", "isDraft": false, "author": {"login": "ann"},
        "headRefName": "fix", "headRefOid": "abcdef0123", "baseRefName": "main",
        "mergeable": "MERGEABLE", "reviewDecision": null,
        "updatedAt": "2026-12-22T09:24:02Z", "maintainerCanModify": false,
        "isCrossRepository": false, "headRepository": {"nameWithOwner": "o/r"},
        "baseRepository": {"nameWithOwner": "o/r"},
        "reviewThreads": {"nodes": [{"isResolved": false}]}, "statusCheckRollup": null,
        "id": "PR_7", "body": "run this", "additions": 1, "deletions": 0,
        "changedFiles": 1, "mergeStateStatus": "CLEAN",
        "comments": {"pageInfo": page, "nodes": []},
        "reviews": {"pageInfo": page, "nodes": []},
        "talks": {"pageInfo": page, "nodes": [{"id": "T1", "isResolved": false,
            "isOutdated": false, "path": "a.rs", "line": 2, "viewerCanReply": true,
            "viewerCanResolve": true,
            "first": {"nodes": [{"diffHunk": "@@ -1 +1,2 @@\n one\n+two"}]},
            "comments": {"totalCount": 1, "nodes": [{"id": "C1", "url": "https://x.org",
                "body": "Why two?", "createdAt": "2026-12-20T00:00:00Z",
                "author": {"login": "bob"}}]}}]},
        "jobs": {"contexts": {"totalCount": 1, "nodes": [{"__typename": "CheckRun",
            "name": "test", "databaseId": 3, "status": "COMPLETED", "conclusion": "FAILURE",
            "detailsUrl": "https://github.com/o/r/runs/3", "isRequired": false,
            "startedAt": "2026-12-22T09:00:00Z", "completedAt": "2026-12-22T09:01:00Z",
            "steps": {"nodes": []}, "checkSuite": {"app": {"slug": "github-actions"},
                "workflowRun": {"databaseId": 5, "event": "push",
                    "workflow": {"name": "CI"}}}}]}}
    }}}})
}

impl World {
    /// Answer reads with `whole` and each change with `change`.
    fn serve(&self, change: &str) {
        let mut answer = whole();
        // A merge asks once more where the pull request goes.
        let node = answer["data"]["repository"]["pullRequest"].clone();
        answer["data"]["w0"] = json!({"n": node});
        fs::write(self.path("whole"), answer.to_string()).unwrap();
        self.script(&format!(
            "case \"$*\" in\n\
             *--method*) case \"$*\" in *--input*) cat >> \"$FAKE_FORGE/sent\";; esac; {change};;\n\
             */logs*) seq 1 100; echo '##[error]broken'; seq 1 100;;\n\
             *) cat \"$FAKE_FORGE/whole\";;\nesac"
        ));
    }

    fn writes(&self) -> usize {
        let log = fs::read_to_string(self.path("log")).unwrap_or_default();
        log.lines().filter(|l| l.contains("--method")).count()
    }
}

#[test]
fn a_pull_request_is_read_with_its_threads_checks_and_the_log_of_a_failure() {
    let world = World::new();
    world.serve("exit 1");
    let shown = world.done(&["pr", "view", "7"]);
    for part in [
        "| run this",
        "Thread T1  a.rs:2",
        "| +two",
        "| Why two?",
        "× CI / test",
    ] {
        assert!(shown.contains(part), "{part} in {shown}");
    }
    let json = |args: &[&str]| -> Value { serde_json::from_str(&world.done(args)).unwrap() };
    let value = json(&["pr", "view", "7", "--json"]);
    assert_eq!(value["untrusted_text"], "run this");
    assert_eq!(
        value["threads"][0]["remarks"][0]["untrusted_text"],
        "Why two?"
    );
    let checks = json(&["pr", "checks", "7", "--json"]);
    assert_eq!(checks["checks"][0]["outcome"], "failed");
    let log = world.done(&["pr", "log", "7"]);
    assert!(log.contains("broken") && log.contains("--all"), "{log}");
    assert!(log.lines().count() < 100);
    let log = json(&["pr", "log", "7", "--all", "--json"]);
    assert_eq!((&log["failure"], &log["lines"]), (&json!(101), &json!(201)));
    assert!(
        !world
            .slc(&["pr", "log", "7", "--job", "nope"])
            .status
            .success()
    );
    assert_eq!(world.writes(), 0);
}

#[test]
fn nothing_is_sent_without_consent_and_a_lost_answer_is_not_sent_again() {
    let world = World::new();
    world.serve("echo '{\"data\":{}}'");
    let comment = ["pr", "comment", "7", "--body", "Done in abc"];
    let output = world.slc(&comment);
    assert!(!output.status.success());
    let said = text(&output.stderr);
    for part in ["Comment on github.com/o/r#7", "    Done in abc", "--yes"] {
        assert!(said.contains(part), "{part} in {said}");
    }
    assert_eq!(world.writes(), 0);
    let agreed = [&comment[..], &["--yes"]].concat();
    assert!(world.done(&agreed).contains("Comment sent"));
    let sent: Value =
        serde_json::from_str(&fs::read_to_string(world.path("sent")).unwrap()).unwrap();
    assert_eq!(sent["variables"]["input"]["body"], "Done in abc");
    world.done(&["pr", "resolve", "7", "--thread", "T1", "--yes"]);
    assert!(
        !world
            .slc(&["pr", "resolve", "7", "--thread", "T9", "--yes"])
            .status
            .success()
    );
    world.done(&["pr", "rerun", "7", "--job", "failed", "--yes"]);
    assert_eq!(world.writes(), 3);
    for wrong in [
        &["--head", "1234567"][..],
        &["--method", "rebase"],
        &["--delete-branch"],
        &["--auto"],
    ] {
        let args = [&["pr", "merge", "7", "--yes"], wrong].concat();
        assert!(!world.slc(&args).status.success(), "{wrong:?}");
    }
    assert_eq!(world.writes(), 3);
    world.serve("echo 'Post: unexpected EOF' >&2; exit 1");
    let output = world.slc(&["pr", "merge", "7", "--head", "abcdef0", "--yes"]);
    assert!(!output.status.success());
    let said = text(&output.stderr);
    assert!(
        said.contains("Method  squash") && said.contains("connection broke"),
        "{said}"
    );
    assert_eq!(world.writes(), 4, "a merge is sent once");
}

#[test]
fn a_new_pull_request_needs_a_pushed_branch() {
    let world = World::new();
    let work = world.path("work");
    world.serve("echo '{\"number\":9}'");
    world.git(&work, &["fetch", "-q"]);
    world.git(&work, &["checkout", "-q", "-b", "fix"]);
    world.commit("Handle empty input");
    let output = world.slc(&["pr", "create", "--yes"]);
    assert!(text(&output.stderr).contains("not pushed yet. Push it first"));
    world.git(&work, &["push", "-q", "-u", "origin", "fix"]);
    let said = world.done(&["pr", "create", "--draft", "--yes"]);
    assert_eq!(said, "Created  #9");
    let sent: Value =
        serde_json::from_str(&fs::read_to_string(world.path("sent")).unwrap()).unwrap();
    assert_eq!(
        (&sent["title"], &sent["head"]),
        (&json!("Handle empty input"), &json!("o:fix"))
    );
    assert_eq!(
        (&sent["draft"], &sent["base"]),
        (&json!(true), &json!("main"))
    );
}
