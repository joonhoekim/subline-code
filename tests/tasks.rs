//! What a lead with many tasks has: texts from files, objectives, changes,
//! reports with an outcome, and a start in a new worktree.
mod support;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use support::*;

const ODD: &str = "Fix `x` and $(y)\n\n  \"it's\" \\ done $HOME";

fn json(root: &Path, args: &[&str]) -> Value {
    let text = ok(root, args);
    assert_eq!(text.lines().count(), 1, "{text}");
    serde_json::from_str(&text).unwrap()
}

fn refused(root: &Path, args: &[&str]) -> String {
    let output = cli(root, args);
    assert!(!output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stderr).unwrap()
}

const TASK: &str = "task state worktree goal owner files expected after follow_up parent_run \
                    objective run outcome progress";

#[test]
fn a_text_comes_from_a_file_or_standard_input_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("goal.md"), format!("{ODD}\n")).unwrap();
    assert_eq!(ok(root, &["task", "new", "--file", "goal.md"]), "T1");
    let mut child = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .args(["task", "new", "--owner", "me", "--file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(ODD.as_bytes()).unwrap();
    drop(stdin);
    assert!(child.wait().unwrap().success());
    for task in ["T1", "T2"] {
        assert_eq!(json(root, &["task", "show", task, "--json"])["goal"], ODD);
    }
    assert_eq!(ok(root, &["task", "new", "x"]), "T3");
    ok(root, &["task", "update", "T3", "--file", "goal.md"]);
    assert_eq!(json(root, &["task", "show", "T3", "--json"])["goal"], ODD);
    fs::write(root.join("long"), "x".repeat(65537)).unwrap();
    let error = refused(root, &["task", "new", "--file", "long"]);
    assert!(error.contains("65536 bytes"), "{error}");
    fs::write(root.join("empty"), "\n").unwrap();
    assert!(refused(root, &["task", "new", "--file", "empty"]).contains("empty"));
    assert!(refused(root, &["task", "new", "goal", "--file", "goal.md"]).contains("not both"));

    // Longer than a text may be, and cut inside a character.
    fs::write(root.join("long"), format!("x{}", "가".repeat(90_000))).unwrap();
    assert!(refused(root, &["task", "new", "--file", "long"]).contains("is longer than"));
    fs::write(root.join("bytes"), b"a\xff").unwrap();
    assert!(refused(root, &["task", "new", "--file", "bytes"]).contains("not UTF-8"));
}

#[test]
fn unstarted_tasks_are_grouped_changed_and_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(ok(root, &["task", "objective", "new", "Release 2"]), "O1");
    ok(root, &["task", "new", "first", "--objective", "O1"]);
    ok(root, &["task", "new", "second", "--after", "T1"]);
    ok(root, &["task", "new", "third"]);
    ok(root, &["task", "update", "T2", "--objective", "O1"]);
    let list = ok(root, &["task", "list", "--objective", "O1"]);
    assert!(list.contains("first") && list.contains("second") && !list.contains("third"));
    let objectives = json(root, &["task", "objective", "list", "--json"]);
    members(&objectives, "objectives");
    let first = &objectives["objectives"][0];
    members(first, "objective title open tasks");
    assert_eq!(first["tasks"]["pending"], 1);
    assert_eq!(first["tasks"]["blocked"], 1);

    assert!(refused(root, &["task", "cancel", "T1", "no"]).contains("T2 would wait"));
    ok(root, &["task", "update", "T2", "--after", "none"]);
    ok(root, &["task", "cancel", "T1", "not needed"]);
    assert!(!ok(root, &["task", "list"]).contains("first"));
    assert!(ok(root, &["task", "show", "T1"]).contains("Cancelled  not needed"));
    let events = ok(root, &["task", "watch", "--kinds", "cancelled,update"]);
    assert_eq!(events.matches("cancelled").count(), 1, "{events}");
    assert!(events.contains("update") && !events.contains("create"));
    assert!(refused(root, &["task", "watch", "--kinds", "nothing"]).contains("review"));
    assert!(refused(root, &["task", "update", "T2"]).contains("name what changes"));
    assert!(refused(root, &["task", "list", "--objective", "O7"]).contains("unknown objective"));
}

#[test]
fn what_programs_read_has_the_promised_members() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(root, &["task", "new", "first"]);
    let list = json(root, &["task", "list", "--json"]);
    members(&list, "tasks");
    members(&list["tasks"][0], TASK);
    let task = json(root, &["task", "show", "T1", "--json"]);
    members(&task, &format!("{TASK} runs cancelled"));
    assert_eq!(
        json(root, &["task", "inbox", "--json"])["items"],
        Value::Array(vec![])
    );
}

/// A worker that works, reports and stays.
const WORKER: &str = r#"printf '%s' "$1" > "brief-$SUBLINE_CODE_RUN"
slc() { "$SUBLINE_CODE_BIN" "$@"; }
slc context > "context-$SUBLINE_CODE_RUN"
slc progress 'half way'
slc children --json > children
touch said; until [ -e go ]; do sleep 0.05; done
mkdir -p src; echo long > notes.md; echo x > 'src/a b.rs'
slc finish --file - --evidence none --failed --changed 'src/a b.rs' src/gone.rs --report notes.md <<'END'
No `access`
END
touch reported; sleep 60"#;

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_worker_says_where_it_is_and_that_it_failed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let root = root.as_path();
    let _daemon = daemon(root);
    fs::write(root.join("worker.sh"), WORKER).unwrap();
    fs::write(
        root.join("goal"),
        format!("Start here. {}THE END", "x ".repeat(3000)),
    )
    .unwrap();
    ok(root, &["task", "new", "--file", "goal"]);
    ok(root, &["task", "start", "T1", "--", "sh", "worker.sh"]);
    until(|| root.join("said").exists());
    // The argument has the start and the command, which prints all of it.
    let brief = fs::read_to_string(root.join("brief-1")).unwrap();
    assert!(brief.contains("Start here") && !brief.contains("THE END"));
    assert!(brief.contains("context --run R1"), "{brief}");
    let context = fs::read_to_string(root.join("context-1")).unwrap();
    assert!(context.contains("THE END"));
    assert!(ok(root, &["task", "list"]).contains("[half way, "));
    let workers = json(root, &["task", "workers", "--json"]);
    members(
        &workers,
        "scope need_attention working stopped accepted workers",
    );
    members(
        &workers["workers"][0],
        "run task state worktree owner goal parent_run session unread outcome progress resets_ms \
         process activity activity_seconds output_seconds background last_event needs",
    );
    members(&workers["workers"][0]["last_event"], "kind seconds");
    assert_eq!(workers["workers"][0]["progress"]["text"], "half way");
    let children: Value =
        serde_json::from_str(&fs::read_to_string(root.join("children")).unwrap()).unwrap();
    members(&children, "remaining children");
    let watch = json(root, &["task", "watch", "--json"]);
    members(&watch, "cursor timed_out events");
    members(&watch["events"][0], "seq kind task run question");
    let kinds = ok(root, &["task", "watch"]);
    assert!(!kinds.contains("progress"), "{kinds}");

    fs::write(root.join("go"), "").unwrap();
    until(|| root.join("reported").exists());
    let inbox = json(root, &["task", "inbox", "--json"]);
    members(&inbox, "items");
    let item = &inbox["items"][0];
    members(
        item,
        "kind task run worktree owner goal outcome result evidence changed_files report_file \
         preview live_tab",
    );
    assert_eq!(item["outcome"], "failed");
    assert_eq!(item["result"], "No `access`");
    assert_eq!(item["changed_files"][0], "src/a b.rs");
    assert_eq!(item["changed_files"][1], "src/gone.rs");
    assert_eq!(item["report_file"], root.join("notes.md").to_str().unwrap());
    let text = ok(root, &["task", "inbox"]);
    assert!(text.contains("could not finish"), "{text}");
    let task = json(root, &["task", "show", "T1", "--json"]);
    members(
        &task["runs"][0],
        "run state session process outcome result evidence changed_files report_file preview \
         live_tab decision questions instructions progress stall delegated",
    );
    assert!(refused(root, &["task", "accept", "R1", "ok"]).contains("could not finish"));
    ok(root, &["task", "stop", "R1", "no access", "--end"]);
    ok(root, &["task", "cancel", "T1", "not possible"]);
    assert_eq!(ok(root, &["task", "inbox"]), "");
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?} {output:?}");
}

/// A repository with one commit, whose worktrees go into `trees`, and an
/// invented agent that writes down what it was started with.
fn project(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let r = ["--repo", "repo"];
    let trees = root.join("trees/{branch}");
    let set = ["project", "settings", "set"];
    ok(
        root,
        &[&set[..], &["worktrees", trees.to_str().unwrap()], &r].concat(),
    );
    let agent = root.join("agent.sh");
    fs::write(
        &agent,
        "#!/bin/sh\nprintf '%s' \"$1\" > brief\n[ -z \"${SLC_BRANCH-}\" ] && ls > started\nsleep 60\n",
    )
    .unwrap();
    git(root, &["init", "-q", "unused"]);
    Command::new("chmod")
        .arg("+x")
        .arg(&agent)
        .status()
        .unwrap();
    fs::create_dir_all(root.join("config/slc")).unwrap();
    fs::write(
        root.join("config/slc/agents.json"),
        serde_json::json!({"agents": [{"id": "made-up", "command": [agent], "prompt": {"option": "--first"}}]})
            .to_string(),
    )
    .unwrap();
    repo
}

fn setup(root: &Path, text: &str) {
    ok(
        root,
        &[
            "project", "settings", "set", "setup", text, "--repo", "repo",
        ],
    );
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_start_creates_the_worktree_and_runs_its_setup_first() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    project(root);
    setup(root, "echo \"$SLC_BRANCH\" > prepared");
    for goal in ["first", "second"] {
        ok(root, &["task", "new", goal, "--repo", "repo"]);
    }
    let start = [
        "task",
        "start",
        "T1",
        "--worktree",
        "one",
        "--agent",
        "made-up",
        "--request",
        "k",
    ];
    assert_eq!(ok(root, &start), "R1");
    let tree = root.join("trees/one");
    until(|| tree.join("started").exists());
    assert_eq!(fs::read_to_string(tree.join("prepared")).unwrap(), "one\n");
    let brief = fs::read_to_string(tree.join("brief")).unwrap();
    assert!(
        brief.starts_with("--first=") && brief.contains("for T1"),
        "{brief}"
    );
    let shown = json(root, &["task", "show", "T1", "--json"]);
    assert_eq!(shown["worktree"], tree.to_str().unwrap());
    // The same request again starts and creates nothing.
    assert_eq!(ok(root, &start), "R1");
    assert_eq!(fs::read_dir(root.join("trees")).unwrap().count(), 1);

    setup(root, "echo about to fail; exit 7");
    ok(
        root,
        &[
            "task",
            "start",
            "T2",
            "--worktree",
            "two",
            "--agent",
            "made-up",
        ],
    );
    until(|| ok(root, &["task", "show", "T2"]).contains("  stopped  "));
    let shown = ok(root, &["task", "show", "T2"]);
    assert!(
        shown.contains("setup command failed") && shown.contains("about to fail"),
        "{shown}"
    );
    assert!(!root.join("trees/two/started").exists());
    assert!(
        shown.contains("slc worktree setup") && shown.contains("trees/two"),
        "{shown}"
    );
    let again = [
        "task",
        "start",
        "T2",
        "--worktree",
        "three",
        "--agent",
        "made-up",
    ];
    assert!(refused(root, &again).contains("already has its worktree"));
    ok(root, &["task", "stop", "R1", "enough", "--end"]);
}

#[test]
fn a_task_cancelled_while_its_worktree_is_made_names_what_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let repo = project(root);
    ok(root, &["task", "new", "first", "--repo", "repo"]);
    // Git runs this in the middle of the start.
    let hook = repo.join(".git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    let slc = env!("CARGO_BIN_EXE_subline-code");
    fs::write(&hook, format!("#!/bin/sh\n'{slc}' task cancel T1 no\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&hook, mode).unwrap();
    let start = [
        "task",
        "start",
        "T1",
        "--worktree",
        "one",
        "--agent",
        "made-up",
    ];
    let error = refused(root, &start);
    let tree = root.join("trees/one");
    assert!(
        tree.exists() && error.contains(tree.to_str().unwrap()),
        "{error}"
    );
    assert!(
        error.contains("T1 was not started in it: T1 was cancelled"),
        "{error}"
    );
}

#[test]
fn a_task_that_cannot_start_leaves_no_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let repo = project(root);
    ok(root, &["task", "new", "first", "--repo", "repo"]);
    ok(
        root,
        &["task", "new", "second", "--after", "T1", "--repo", "repo"],
    );
    let start = |task, more: &[&str]| {
        let args = ["task", "start", task, "--worktree", "one"];
        refused(root, &[&args[..], more].concat())
    };
    start("T2", &["--agent", "made-up"]);
    assert!(start("T1", &["--agent", "nobody"]).contains("Unknown agent"));
    assert!(start("T1", &[]).contains("--agent NAME or -- PROGRAM"));
    // Nobody approved what the repository wants to run.
    fs::write(repo.join(".slc.toml"), "setup = \"touch ran\"\n").unwrap();
    assert!(start("T1", &["--agent", "made-up"]).contains("not approved"));
    assert!(!root.join("trees").exists());
    let error = refused(
        root,
        &["task", "start", "T1", "--base", "x", "--agent", "made-up"],
    );
    assert!(error.contains("--worktree"), "{error}");
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn an_agent_starts_with_the_users_options_and_those_of_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    let repo = project(root);
    // Under the name of a known program, so that slc knows its options.
    let program = root.join("claude");
    fs::write(
        &program,
        "#!/bin/sh\nprintf '%s\\n' \"$KIND\" \"$1\" \"$2\" \"$3\" > got\nmv got \"got-$SUBLINE_CODE_RUN\"\nsleep 60\n",
    )
    .unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&program, mode).unwrap();
    let agents = serde_json::json!({"agents": [
        {"id": "mine", "command": [program], "prompt": "argument"}]});
    fs::write(root.join("config/slc/agents.json"), agents.to_string()).unwrap();
    ok(root, &["agent", "set", "mine", "model", "one"]);
    ok(root, &["agent", "set", "mine", "env.KIND", "own"]);
    // A repository can suggest an effort and cannot switch the questions off.
    let shared = "[agents.mine]\neffort = \"low\"\npermissions = \"skip\"\n";
    fs::write(repo.join(".slc.toml"), shared).unwrap();
    for goal in ["first", "second", "third"] {
        ok(root, &["task", "new", goal, "--repo", "repo"]);
    }
    let got = |run: u32| {
        let path = repo.join(format!("got-{run}"));
        until(|| path.exists());
        fs::read_to_string(path).unwrap()
    };
    let start = |args: &[&str]| {
        let all = [&["task", "start"], args, &["--agent", "mine"]].concat();
        let out = cli(root, &all);
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stderr).unwrap()
    };
    assert!(!start(&["T1"]).contains("NEVER ASKS"));
    let first = got(1);
    assert!(
        first.starts_with("own\n--model=one\n--effort=low\n"),
        "{first}"
    );
    assert!(!first.contains("permission-mode"), "{first}");

    let chosen = [
        "T2",
        "--model",
        "two",
        "--effort",
        "high",
        "--permissions",
        "plan",
    ];
    assert!(!start(&chosen).contains("NEVER ASKS"));
    let second = "own\n--model=two\n--effort=high\n--permission-mode=plan\n";
    assert_eq!(got(2), second);
    assert!(start(&["T3", "--permissions", "skip"]).contains("NEVER ASKS PERMISSION"));
    assert!(got(3).contains("--permission-mode=bypassPermissions"));

    ok(root, &["task", "new", "fourth", "--repo", "repo"]);
    let wrong = [
        "task",
        "start",
        "T4",
        "--agent",
        "mine",
        "--permissions",
        "all",
    ];
    assert!(refused(root, &wrong).contains("one of plan, ask"));
    let wrong = ["task", "start", "T4", "--model", "x", "--", "sh"];
    assert!(refused(root, &wrong).contains("go with --agent"));
    for run in ["R1", "R2", "R3"] {
        ok(root, &["task", "stop", run, "enough", "--end"]);
    }
}
