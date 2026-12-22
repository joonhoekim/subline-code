//! What a lead sees of its workers, and how it reaches them.
mod support;
use serde_json::Value;
use std::{fs, path::Path};
use subline_terminal_proto::Activity;
use support::*;

const WAIT: &str =
    "touch up-$SUBLINE_CODE_RUN; while [ ! -e done-$SUBLINE_CODE_RUN ]; do sleep 0.05; done";

fn start(root: &Path, goal: &str, script: &str) -> String {
    let task = ok(root, &["task", "new", goal]);
    let run = ok(root, &["task", "start", &task, "--", "sh", "-c", script]);
    // The launcher reports a status of its own until the program starts.
    if script.contains(WAIT) {
        until(|| root.join(format!("up-{}", &run[1..])).exists());
    }
    run
}

fn workers(root: &Path) -> Value {
    serde_json::from_str(&ok(root, &["task", "workers", "--json"])).unwrap()
}

fn worker(root: &Path, run: i64) -> Value {
    let list = workers(root);
    let found = list["workers"].as_array().unwrap();
    let row = found.iter().find(|w| w["run"] == run);
    row.unwrap_or_else(|| panic!("no R{run} in {list}")).clone()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_private_daemon_is_awaited_until_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // The file alone, as between the daemon's bind and its listen.
    drop(std::os::unix::net::UnixListener::bind(root.join("daemon.sock")).unwrap());
    let _daemon = daemon(root);
    assert!(sessions(root).is_empty());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_session_that_ends_at_once_stays_in_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    shell(root, "brief", &["true"]);
    until(|| sessions(root).iter().any(|s| s.ended.is_some()));
    let list = sessions(root);
    assert_eq!((list.len(), list[0].name.as_str()), (1, "brief"));
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn the_list_says_who_is_alive_what_they_do_and_who_needs_the_lead() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start(root, "busy one", WAIT);
    start(
        root,
        "asks",
        &format!("\"$SUBLINE_CODE_BIN\" ask 'Which tab?'; {WAIT}"),
    );
    start(root, "killed", WAIT);
    for run in 1..=3 {
        until(|| worker(root, run)["process"] == "alive");
    }
    tell(root, "slc-worker-R1", Activity::Busy);
    until(|| worker(root, 2)["needs"][0]["kind"] == "question");
    let busy = worker(root, 1);
    assert_eq!(busy["activity"], "busy");
    assert_eq!(busy["needs"].as_array().unwrap().len(), 0);

    // The supervisor cannot record its own end when it is killed.
    let pid = session(root, "slc-worker-R3").pid.unwrap();
    assert!(
        isolated(root, "kill")
            .args(["-KILL", &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
    until(|| worker(root, 3)["process"] == "ended");
    assert_eq!(worker(root, 3)["state"], "running");
    assert_eq!(worker(root, 3)["needs"][0]["kind"], "ended");

    let text = ok(root, &["task", "workers"]);
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} in {text}"));
    assert!(text.starts_with("2 need attention · 1 working"), "{text}");
    assert!(at("R2  T2") < at("R1  T1") && at("R3  T3") < at("R1  T1"));
    assert!(text.contains("slc task reply Q1 'ANSWER'"));

    fs::write(root.join("done-1"), "").unwrap();
    // Its command ended without a report, which its supervisor records.
    until(|| worker(root, 1)["state"] == "stopped");
    assert_eq!(worker(root, 1)["needs"][0]["kind"], "ended");
    fs::write(root.join("done-2"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn each_lead_sees_its_own_tree() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start(root, "from outside", WAIT);
    let slc = env!("CARGO_BIN_EXE_subline-code");
    // A lead is any session that starts work.
    fs::write(
        root.join("lead.sh"),
        format!(
            "set -eu\nt=$({slc} task new inside)\n{slc} task start $t -- sh -c '{WAIT}' \n\
             {slc} task workers --json > own.tmp; mv own.tmp own\n\
             {slc} task workers --all --json > all.tmp; mv all.tmp all\n"
        ),
    )
    .unwrap();
    shell(root, "lead", &["sh", "lead.sh"]);
    until(|| root.join("all").exists());
    let read = |name| -> Value {
        serde_json::from_str(&fs::read_to_string(root.join(name)).unwrap()).unwrap()
    };
    let runs = |v: Value| -> Vec<i64> {
        let rows = v["workers"].as_array().unwrap().clone();
        rows.iter().map(|w| w["run"].as_i64().unwrap()).collect()
    };
    assert_eq!(runs(read("own")), [2]);
    let mut all = runs(read("all"));
    all.sort();
    assert_eq!(all, [1, 2]);
    for run in 1..=2 {
        fs::write(root.join(format!("done-{run}")), "").unwrap();
    }
}

/// As the lead's command, with a worker allowed to rest for one second.
fn impatient(root: &Path, args: &[&str]) -> String {
    let output = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_IDLE_SECONDS", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn stalls(root: &Path) -> Vec<Value> {
    let batch: Value =
        serde_json::from_str(&ok(root, &["task", "watch", "--attention", "--json"])).unwrap();
    let events = batch["events"].as_array().unwrap().clone();
    events
        .into_iter()
        .filter(|e| e["kind"] == "stall")
        .collect()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_worker_that_rests_without_a_report_is_told_once_until_it_works_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start(
        root,
        "rests",
        &format!("printf 'All \\033[1mdone\\033[0m.\\n'; {WAIT}"),
    );
    tell(root, "slc-worker-R1", Activity::Busy);
    assert!(impatient(root, &["task", "inbox"]).is_empty());
    tell(root, "slc-worker-R1", Activity::Done);
    // The wait itself finds the stall. No other command runs.
    let waited = impatient(
        root,
        &[
            "task",
            "watch",
            "--after",
            "now",
            "--attention",
            "--timeout",
            "30",
        ],
    );
    assert!(waited.contains("stall  T1  R1"), "{waited}");
    assert!(waited.contains("stalled  idle: at rest for "), "{waited}");
    assert!(waited.contains("untrusted output)\n  | All done.\n"));
    for _ in 0..3 {
        assert!(impatient(root, &["task", "inbox"]).contains("stalled  idle"));
    }
    assert_eq!(stalls(root).len(), 1);

    tell(root, "slc-worker-R1", Activity::Busy);
    until(|| impatient(root, &["task", "inbox"]).is_empty());
    tell(root, "slc-worker-R1", Activity::Error);
    until(|| impatient(root, &["task", "inbox"]).contains("stalled  error"));
    assert_eq!(stalls(root).len(), 2);
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn an_end_without_a_report_reaches_the_inbox_with_the_last_lines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    // Nothing of the lead runs while the worker ends.
    start(root, "fails", "echo 'out of credit'; exit 3");
    until(|| ok(root, &["task", "show", "T1"]).contains("R1  stopped"));
    let inbox = ok(root, &["task", "inbox"]);
    assert!(inbox.contains("stalled  ended: Exited without a report (exit status: 3)"));
    assert!(inbox.contains("  | out of credit"), "{inbox}");
    assert!(ok(root, &["task", "show", "T1"]).contains("out of credit"));
    ok(root, &["task", "stop", "R1", "not worth a retry"]);
    assert!(ok(root, &["task", "inbox"]).is_empty());
    let card = ok(root, &["task", "show", "T1"]);
    assert!(
        card.contains("exit status: 3) · not worth a retry"),
        "{card}"
    );
    // A new attempt settles it as well.
    ok(root, &["task", "start", "T1", "--", "sh", "-c", "exit 4"]);
    until(|| ok(root, &["task", "inbox"]).contains("exit status: 4"));
    ok(root, &["task", "start", "T1", "--", "sh", "-c", WAIT]);
    assert!(ok(root, &["task", "inbox"]).is_empty());
    fs::write(root.join("done-3"), "").unwrap();
}

/// A worker that keeps its prompt. Its commands run beside it, through the
/// socket in its brief, like the shell tool of an agent.
fn start_agent(root: &Path, deaf: bool) {
    let script = format!(
        "printf '%s' \"$SUBLINE_CODE_TOKEN\" > token; {}",
        agent("1", deaf)
    );
    let task = ok(root, &["task", "new", "agent"]);
    ok(root, &["task", "start", &task, "--", "sh", "-c", &script]);
    until(|| root.join("up-1").exists());
}

fn as_worker(root: &Path, args: &[&str]) -> std::process::Output {
    let id = session(root, "slc-worker-R1").id.to_string();
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_RUN", "1")
        .env("SUBLINE_TERMINAL_ID", id)
        .env(
            "SUBLINE_CODE_TOKEN",
            fs::read_to_string(root.join("token")).unwrap(),
        )
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn an_instruction_is_pointed_to_once_read_by_command_and_seen_as_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_agent(root, false);
    tell(root, "slc-worker-R1", Activity::Busy);
    let slc = env!("CARGO_BIN_EXE_subline-code");
    let told = isolated(root, slc)
        .args([
            "task",
            "tell",
            "R1",
            "Leave the menu alone\x1b[2J",
            "--request",
            "one",
        ])
        .output()
        .unwrap();
    assert_eq!(text(&told.stdout), "M1\n");
    assert!(text(&told.stderr).contains("points R1 to it"), "{told:?}");
    until(|| typed(root, "1").len() == 1);
    assert!(typed(root, "1")[0].contains("Read it with the instructions command."));
    assert!(
        !typed(root, "1")[0].contains("menu"),
        "never the lead's words"
    );
    // Neither a retry nor another look types it again.
    assert_eq!(
        ok(
            root,
            &[
                "task",
                "tell",
                "R1",
                "Leave the menu alone\x1b[2J",
                "--request",
                "one"
            ]
        ),
        "M1"
    );
    assert_eq!(worker(root, 1)["unread"], 1);
    assert_eq!(typed(root, "1").len(), 1);

    let early = as_worker(root, &["finish", "done", "--evidence", "none"]);
    assert!(!early.status.success());
    assert!(text(&early.stderr).contains("instructions command before finish"));
    let read = as_worker(root, &["instructions"]);
    assert_eq!(
        text(&read.stdout),
        "Instruction M1 from the lead\n  Leave the menu alone[2J\n"
    );
    assert_eq!(
        text(&as_worker(root, &["instructions"]).stdout),
        "No unread instructions.\n"
    );
    assert_eq!(worker(root, 1)["unread"], 0);
    let shown = ok(root, &["task", "show", "T1"]);
    assert!(shown.contains("M1  instruction · read") && !shown.contains('\x1b'));

    // Waiting for an answer shows a new instruction beside the answer.
    assert!(as_worker(root, &["ask", "Which?"]).status.success());
    ok(root, &["task", "tell", "R1", "Second"]);
    ok(root, &["task", "reply", "Q1", "this one"]);
    let wait = as_worker(root, &["wait", "Q1", "--timeout", "5"]);
    assert_eq!(text(&wait.stdout), "this one\n");
    assert!(text(&wait.stderr).contains("M2 from the lead\n  Second"));
    assert!(as_worker(root, &["ack", "Q1"]).status.success());
    ok(root, &["task", "tell", "R1", "Third"]);
    assert!(text(&as_worker(root, &["children"]).stderr).contains("1 unread"));
    assert!(text(&as_worker(root, &["context"]).stdout).contains("Third"));
    assert!(
        as_worker(root, &["finish", "done", "--evidence", "none"])
            .status
            .success()
    );
    let late = cli(root, &["task", "tell", "R1", "Too late"]);
    assert!(!late.status.success() && text(&late.stderr).contains("not running"));
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn nothing_is_typed_into_a_draft_or_a_permission_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_agent(root, false);
    tell(root, "slc-worker-R1", Activity::Waiting);
    let send = |body: &str| -> String {
        let out = cli(root, &["task", "tell", "R1", body]);
        assert!(out.status.success());
        text(&out.stderr)
    };
    assert!(send("one").contains("waits for a permission"));
    tell(root, "slc-worker-R1", Activity::Busy);
    let mut person = person(root, "slc-worker-R1");
    let key = |bytes: &[u8]| subline_terminal_proto::Request::Input(bytes.to_vec());
    subline_terminal_proto::write(&mut person, &key(b"half a tho")).unwrap();
    until(|| send("two").contains("unsent text"));
    assert!(typed(root, "1").is_empty(), "the draft was not sent");
    // Once the person sent it, the next look delivers the line.
    subline_terminal_proto::write(&mut person, &key(b"\r")).unwrap();
    until(|| {
        workers(root);
        typed(root, "1").len() == 2
    });
    assert_eq!(typed(root, "1")[0], "half a tho");
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_line_the_session_does_not_show_is_never_sent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_agent(root, true);
    tell(root, "slc-worker-R1", Activity::Busy);
    let out = cli(root, &["task", "tell", "R1", "hidden"]);
    assert!(
        text(&out.stderr).contains("did not show the line"),
        "{out:?}"
    );
    workers(root);
    assert!(typed(root, "1").is_empty());
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn stopping_with_end_ends_the_tree_and_names_what_it_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let delegate = format!(
        "printf '%s' \"$SUBLINE_CODE_TOKEN\" > token
\"$SUBLINE_CODE_BIN\" delegate child -- sh -c '{WAIT}'
setsid sh -c 'echo $$ > stray; {}; sleep 60' & {WAIT}",
        "trap \"\" HUP TERM"
    );
    start(root, "parent", &delegate);
    start(root, "bystander", WAIT);
    until(|| root.join("stray").exists() && sessions(root).len() == 3);
    let names = |root: &Path| -> Vec<String> {
        let list = sessions(root).into_iter();
        list.filter(|s| s.ended.is_none()).map(|s| s.name).collect()
    };
    // A session the worker opened for itself is no run.
    shell(root, "notes", &["sh", "-c", "sleep 60"]);
    let (parent, notes) = (session(root, "slc-worker-R1").id, session(root, "notes").id);
    let mut socket = connect(root);
    let link = subline_terminal_proto::Act::SetParent(Some(parent));
    subline_terminal_proto::write(
        &mut socket,
        &subline_terminal_proto::Request::numbered(notes, link),
    )
    .unwrap();
    until(|| session(root, "notes").parent == Some(parent));

    // Without the flag everything goes on.
    ok(root, &["task", "stop", "R1", "wrong way"]);
    assert_eq!(names(root).len(), 4);
    let runs = ok(root, &["task", "list"]);
    let child = if runs.contains("T2  stopped  child") {
        2
    } else {
        3
    };
    let report = ok(root, &["task", "stop", "R1", "wrong way", "--end"]);
    let stray = fs::read_to_string(root.join("stray")).unwrap();
    for expected in [
        "R1  ended session #".to_owned(),
        format!("R{child}  ended session #"),
        "May still run and change files:".into(),
        format!("process {} ", stray.trim()),
        "notes  opened below R1".into(),
    ] {
        assert!(report.contains(&expected), "{expected} in {report}");
    }
    let left = names(root);
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.contains(&"notes".into()));
    assert!(worker(root, 5 - child)["process"] == "alive");
    let again = ok(root, &["task", "stop", "R1", "wrong way", "--end"]);
    assert!(again.contains("R1  had ended") && again.contains("Nothing else"));
    let kill = isolated(root, "kill")
        .args(["-KILL", stray.trim()])
        .status();
    assert!(kill.unwrap().success());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_session_with_a_reused_number_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    shell(root, "mine", &["sh", "-c", "sleep 60"]);
    let mine = session(root, "mine").id.0;
    ok(root, &["task", "new", "from an earlier daemon"]);
    let mut db = subline_core::Store::open(&root.join("state")).unwrap();
    let claim = db.claim(1, &["sh".into()], "launch").unwrap();
    db.register(1, &claim.ticket.unwrap(), &mine.to_string())
        .unwrap();
    // First no record at all, then the record of a process that is gone.
    let unknown = ok(root, &["task", "stop", "R1", "old", "--end"]);
    assert!(unknown.contains("not proven to be its own"), "{unknown}");
    let place = subline_core::Place {
        daemon: root
            .join("daemon.sock")
            .into_os_string()
            .into_encoded_bytes(),
        session: mine,
        process: "1:earlier-boot:1".into(),
    };
    db.runs_in(1, &place, "sh").unwrap();
    let gone = ok(root, &["task", "stop", "R1", "old", "--end"]);
    assert!(gone.contains("R1  had ended"), "{gone}");
    assert_eq!(session(root, "mine").id.0, mine);
    assert!(!cli(root, &["task", "stop", "R1", "old"]).status.success());
}

/// An agent that leads. Its commands run beside it, as its shell tool would.
fn lead(root: &Path, name: &str, args: &[&str]) -> std::process::Output {
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_TERMINAL_ID", session(root, name).id.to_string())
        .args(args)
        .output()
        .unwrap()
}

fn led(root: &Path, name: &str, args: &[&str]) -> String {
    let out = lead(root, name, args);
    assert!(out.status.success(), "{args:?} {out:?}");
    text(&out.stdout)
}

fn start_lead(root: &Path, name: &str) {
    shell(root, name, &["sh", "-c", &agent(name, false)]);
    until(|| root.join(format!("up-{name}")).exists());
    tell(root, name, Activity::Busy);
}

/// The helper has gone, so nothing runs on after a test or a team.
fn helper_ends(root: &Path) {
    until(|| {
        let list = isolated(root, "ps").args(["-eo", "args"]).output().unwrap();
        let state = root.join("state");
        let running = text(&list.stdout).contains("__wake");
        let file = fs::File::open(state.join("wake-1.lock"));
        !running || file.is_ok_and(|f| f.try_lock().is_ok())
    });
}

const ASKS: &str = "\"$SUBLINE_CODE_BIN\" ask 'secret words'";

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_resting_lead_is_woken_once_for_what_it_has_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_lead(root, "lead");
    let go = "until [ -e go-$SUBLINE_CODE_RUN ]; do sleep 0.05; done";
    for goal in ["one", "two", "three"] {
        let script = format!("{go}; {ASKS}; {WAIT}");
        led(root, "lead", &["task", "new", goal]);
        let task = format!(
            "T{}",
            ["one", "two", "three"]
                .iter()
                .position(|g| *g == goal)
                .unwrap()
                + 1
        );
        led(
            root,
            "lead",
            &["task", "start", &task, "--", "sh", "-c", &script],
        );
    }
    assert!(led(root, "lead", &["task", "wake", "status"]).starts_with("off"));
    let on = led(root, "lead", &["task", "wake", "on"]);
    assert!(
        on.starts_with("on  session #") && on.contains("3 running"),
        "{on}"
    );

    // Two questions while it works: nothing is typed until its turn ends.
    fs::write(root.join("go-1"), "").unwrap();
    fs::write(root.join("go-2"), "").unwrap();
    until(|| root.join("up-2").exists() && root.join("up-1").exists());
    until(|| led(root, "lead", &["task", "wake", "status"]).contains("the lead is working"));
    assert!(typed(root, "lead").is_empty());
    tell(root, "lead", Activity::Waiting);
    until(|| led(root, "lead", &["task", "wake", "status"]).contains("waits for a permission"));
    assert!(typed(root, "lead").is_empty());
    tell(root, "lead", Activity::Done);
    until(|| !typed(root, "lead").is_empty());
    let line = &typed(root, "lead")[0];
    assert!(line.contains("Run: slc task inbox") && !line.contains("secret"));
    let status = led(root, "lead", &["task", "wake", "status"]);
    assert!(
        status.contains("  0 unread events") && status.contains("last woken"),
        "{status}"
    );

    // The lead reads the third question by itself, so it needs no line for it.
    tell(root, "lead", Activity::Busy);
    fs::write(root.join("go-3"), "").unwrap();
    until(|| root.join("up-3").exists());
    assert!(led(root, "lead", &["task", "inbox"]).contains("Q3"));
    tell(root, "lead", Activity::Done);
    // A report afterwards does wake it, which shows that the third was skipped.
    until(|| led(root, "lead", &["task", "wake", "status"]).contains("0 unread events"));
    ok(root, &["task", "stop", "R3", "enough", "--end"]);
    let typed_lines = typed(root, "lead").len();
    fs::write(root.join("done-1"), "").unwrap();
    until(|| typed(root, "lead").len() > typed_lines);
    assert_eq!(typed(root, "lead").len(), 2);

    led(root, "lead", &["task", "wake", "off"]);
    fs::write(root.join("done-2"), "").unwrap();
    helper_ends(root);
    fs::write(root.join("done-lead"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn waking_never_sends_a_draft_and_ends_with_the_lead() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_lead(root, "lead");
    start(root, "from elsewhere", &format!("{ASKS}; {WAIT}"));
    let status = led(root, "lead", &["task", "wake", "on", "--take", "R1"]);
    assert!(status.contains("1 running"), "{status}");
    let mut person = person(root, "lead");
    let key = |bytes: &[u8]| subline_terminal_proto::Request::Input(bytes.to_vec());
    subline_terminal_proto::write(&mut person, &key(b"my thought")).unwrap();
    tell(root, "lead", Activity::Idle);
    until(|| led(root, "lead", &["task", "wake", "status"]).contains("unsent text"));
    assert!(typed(root, "lead").is_empty());
    subline_terminal_proto::write(&mut person, &key(b"\r")).unwrap();
    until(|| typed(root, "lead").len() == 2);
    assert_eq!(typed(root, "lead")[0], "my thought");

    // Its session ends while a worker still runs.
    let id = session(root, "lead").id;
    let mut socket = connect(root);
    let kill = subline_terminal_proto::Act::Kill;
    subline_terminal_proto::write(
        &mut socket,
        &subline_terminal_proto::Request::numbered(id, kill),
    )
    .unwrap();
    until(|| {
        let db = subline_core::Store::open(&root.join("state")).unwrap();
        db.waking(1).unwrap().program.is_none()
    });
    helper_ends(root);
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn waking_needs_an_agent_that_reports_what_it_does() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let outside = cli(root, &["task", "wake", "on"]);
    assert!(text(&outside.stderr).contains("own subline-terminal session"));
    let _daemon = daemon(root);
    shell(root, "silent", &["sh", "-c", &agent("silent", false)]);
    until(|| root.join("up-silent").exists());
    let refused = lead(root, "silent", &["task", "wake", "on"]);
    assert!(!refused.status.success());
    assert!(
        text(&refused.stderr).contains("does not report what it does"),
        "{refused:?}"
    );
    fs::write(root.join("done-silent"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_prompt_that_comes_up_while_the_line_is_typed_gets_no_enter() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    // It shows what it got only once the test says so.
    let slow = agent("1", false).replace(
        "*) text",
        "*) touch got; until [ -e show ]; do sleep 0.01; done; text",
    );
    ok(root, &["task", "new", "agent"]);
    ok(root, &["task", "start", "T1", "--", "sh", "-c", &slow]);
    until(|| root.join("up-1").exists());
    tell(root, "slc-worker-R1", Activity::Busy);
    let told = std::thread::scope(|s| {
        let told = s.spawn(|| cli(root, &["task", "tell", "R1", "one"]));
        until(|| root.join("got").exists());
        tell(root, "slc-worker-R1", Activity::Waiting);
        fs::write(root.join("show"), "").unwrap();
        told.join().unwrap()
    });
    assert!(
        text(&told.stderr).contains("waits for a permission"),
        "{told:?}"
    );
    until(|| root.join("cleared-1").exists());
    assert!(typed(root, "1").is_empty());
    // The prompt was answered, and the line goes in after all.
    tell(root, "slc-worker-R1", Activity::Busy);
    until(|| {
        workers(root);
        typed(root, "1").len() == 1
    });
    let line = &typed(root, "1")[0];
    assert_eq!(line.matches("The lead sent").count(), 1, "{line}");
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_draft_the_daemon_does_not_know_of_is_neither_sent_nor_lost() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    // As after a hot restart: the text is on the screen, and no key said so.
    let drafted = agent("1", false).replace("h> '; touch", "h> my draft '; touch");
    ok(root, &["task", "new", "agent"]);
    ok(root, &["task", "start", "T1", "--", "sh", "-c", &drafted]);
    until(|| root.join("up-1").exists());
    tell(root, "slc-worker-R1", Activity::Busy);
    let told = cli(root, &["task", "tell", "R1", "one"]);
    assert!(text(&told.stderr).contains("unsent text"), "{told:?}");
    until(|| fs::read_to_string(root.join("erased-1")).is_ok_and(|n| !n.trim().is_empty()));
    let erased = fs::read_to_string(root.join("erased-1")).unwrap();
    let line = "The lead sent an instruction. Read it with the instructions command.";
    assert_eq!(erased.trim(), line.len().to_string());
    assert!(typed(root, "1").is_empty());
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn the_helper_belongs_to_no_worker_and_outlives_the_one_that_started_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_lead(root, "lead");
    let go = "touch ready; until [ -e go ]; do sleep 0.05; done";
    let delegate = format!("{go}; \"$SUBLINE_CODE_BIN\" delegate child -- sh -c '{WAIT}'; {WAIT}");
    for (task, script) in [("T1", delegate.as_str()), ("T2", WAIT)] {
        led(root, "lead", &["task", "new", task]);
        led(
            root,
            "lead",
            &["task", "start", task, "--", "sh", "-c", script],
        );
    }
    until(|| root.join("ready").exists() && root.join("up-2").exists());
    // Waking is on and no helper runs, as after one was killed.
    let mut db = subline_core::Store::open(&root.join("state")).unwrap();
    db.set_waking(1, Some("sh"), None).unwrap();
    let watching = || led(root, "lead", &["task", "wake", "status"]).contains("helper  watching");
    assert!(!watching());
    // Only the supervisor of the delegated run is there to start one.
    fs::write(root.join("go"), "").unwrap();
    until(|| root.join("up-3").exists());
    until(watching);
    let report = led(root, "lead", &["task", "stop", "R1", "enough", "--end"]);
    assert!(report.contains("R3  ended session #"), "{report}");
    assert!(report.contains("Nothing else"), "{report}");
    assert!(watching(), "R2 still runs");
    led(root, "lead", &["task", "stop", "R2", "enough", "--end"]);
    helper_ends(root);
    fs::write(root.join("done-lead"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_status_somebody_set_by_command_does_not_stand_in_for_a_hook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    shell(root, "lead", &["sh", "-c", &agent("lead", false)]);
    until(|| root.join("up-lead").exists());
    let id = session(root, "lead").id;
    let mut socket = connect(root);
    let told = subline_terminal_proto::Told::status(Some((Activity::Idle, "plan".into())));
    let status = subline_terminal_proto::Act::SetStatus(told);
    subline_terminal_proto::write(
        &mut socket,
        &subline_terminal_proto::Request::numbered(id, status),
    )
    .unwrap();
    until(|| session(root, "lead").status.is_some());
    let refused = lead(root, "lead", &["task", "wake", "on"]);
    assert!(
        text(&refused.stderr).contains("does not report what it does"),
        "{refused:?}"
    );
    fs::write(root.join("done-lead"), "").unwrap();
}

/// Start a made-up agent under the name of a known one, whose key slc knows.
fn start_known(root: &Path, name: &str) {
    let program = root.join(name);
    let script = agent("1", false);
    let token = "printf '%s' \"$SUBLINE_CODE_TOKEN\" > token";
    fs::write(&program, format!("#!/bin/sh\n{token}\n{script}")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&program, mode).unwrap();
    ok(root, &["task", "new", "agent"]);
    let program = program.to_str().unwrap();
    ok(root, &["task", "start", "T1", "--", program]);
    until(|| root.join("up-1").exists());
}

fn interrupt(root: &Path, what: &str) -> std::process::Child {
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .args(["task", "tell", "R1", what, "--interrupt", "--request", what])
        .stderr(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

fn said(child: std::process::Child) -> String {
    text(&child.wait_with_output().unwrap().stderr)
}

fn stops(root: &Path) -> usize {
    let stops = fs::read_to_string(root.join("stopped-1")).unwrap_or_default();
    stops.lines().count()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_turn_is_stopped_once_with_the_agents_key_before_the_instruction() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    start_known(root, "codex");
    let name = "slc-worker-R1";

    // At rest, waiting for the user or without a report the key could do harm.
    assert!(said(interrupt(root, "one")).contains("does not report"));
    assert!(as_worker(root, &["instructions"]).status.success());
    tell(root, name, Activity::Waiting);
    assert!(said(interrupt(root, "two")).contains("waits for a permission"));
    assert!(as_worker(root, &["instructions"]).status.success());
    tell(root, name, Activity::Idle);
    assert!(said(interrupt(root, "three")).contains("was not in a turn"));
    assert_eq!(stops(root), 0);
    assert!(as_worker(root, &["instructions"]).status.success());

    tell(root, name, Activity::Busy);
    let told = interrupt(root, "four");
    until(|| stops(root) == 1);
    // Its report takes a moment, in which nobody may press the key again.
    let second = said(interrupt(root, "at the same time"));
    assert!(second.contains("another program types there"), "{second}");
    assert_eq!(stops(root), 1);
    let lines = typed(root, "1").len();
    tell(root, name, Activity::Idle);
    let said_four = said(told);
    assert!(
        said_four.contains("The turn of R1 was stopped."),
        "{said_four}"
    );
    // On a slow machine the line is typed at a later look.
    until(|| {
        ok(root, &["task", "workers"]);
        typed(root, "1").len() == lines + 1
    });

    // The same request again leaves the next turn alone.
    tell(root, name, Activity::Busy);
    assert!(!said(interrupt(root, "four")).contains("stopped"));
    assert_eq!(stops(root), 1);
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn work_left_running_is_named_until_the_agent_is_busy_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_agent(root, false);
    let name = "slc-worker-R1";
    tell_with(root, name, Activity::Idle, Some("cargo test"));
    assert_eq!(worker(root, 1)["background"], "cargo test");
    assert_eq!(worker(root, 1)["activity"], "idle");
    let list = ok(root, &["task", "workers"]);
    assert!(list.contains(" while this runs: cargo test"), "{list}");
    tell(root, name, Activity::Busy);
    assert!(worker(root, 1)["background"].is_null());
    fs::write(root.join("done-1"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_conversation_is_read_on_from_a_cursor_also_after_the_worker_ended() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    start_agent(root, false);
    let read = |args: &[&str]| -> serde_json::Value {
        let all = [&["task", "read", "R1", "--json"], args].concat();
        serde_json::from_str(&ok(root, &all)).unwrap()
    };
    let slc = |args: &[&str]| {
        let mut slc = isolated(root, env!("CARGO_BIN_EXE_subline-code"));
        slc.args(["task", "read", "R1"])
            .args(args)
            .output()
            .unwrap()
    };
    assert!(text(&slc(&[]).stderr).contains("No conversation of R1 is known"));

    let id = "0b1c2d3e-0000-4000-8000-000000000001";
    let path = root.join(format!("{id}.jsonl"));
    let say = |role: &str, text: &str| {
        let line = serde_json::json!({"type": role, "message": {"role": role,
            "content": [{"type": "text", "text": text}]}});
        let mut all = fs::read_to_string(&path).unwrap_or_default();
        all += &format!("{line}\n");
        fs::write(&path, all).unwrap();
    };
    say("user", "The assignment");
    say("assistant", "I look\u{1b}[2J first");
    tell_agent(
        root,
        "slc-worker-R1",
        Activity::Busy,
        &path,
        &format!("claude --resume {id}"),
    );

    let first = read(&[]);
    let names: Vec<_> = first.as_object().unwrap().keys().cloned().collect();
    let promised = "agent cursor earlier more record run untrusted_entries";
    assert_eq!(names.join(" "), promised);
    let document = include_str!("../docs/orchestration.md");
    let entry = first["untrusted_entries"][1].as_object().unwrap();
    for name in names.iter().chain(entry.keys()) {
        assert!(document.contains(&format!("`{name}`")), "{name}");
    }
    assert_eq!(entry["role"], "agent");
    assert!(text(&slc(&[]).stdout).contains("agent\n  | I look[2J first\n"));

    say("assistant", "Done");
    assert!(
        as_worker(root, &["finish", "ok", "--evidence", "none"])
            .status
            .success()
    );
    fs::write(root.join("done-1"), "").unwrap();
    // It looks at the file after a key.
    let key = subline_terminal_proto::Request::Input(b"x".to_vec());
    subline_terminal_proto::write(&mut person(root, "slc-worker-R1"), &key).unwrap();
    until(|| worker_ended(root));
    let next = read(&["--after", first["cursor"].as_str().unwrap()]);
    let entries = next["untrusted_entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["text"], "Done");
    assert!(text(&slc(&["--after", "9-zz"]).stderr).contains("takes a cursor"));
    assert!(text(&slc(&["--after", "9-0000"]).stderr).contains("another conversation"));

    // The next attempt does not hide what this one said.
    ok(root, &["task", "stop", "R1", "again"]);
    ok(root, &["task", "start", "T1", "--", "true"]);
    let earlier = read(&[]);
    let entries = earlier["untrusted_entries"].as_array().unwrap();
    assert_eq!(entries.last().unwrap()["text"], "Done");
}

fn worker_ended(root: &Path) -> bool {
    let all: serde_json::Value =
        serde_json::from_str(&ok(root, &["task", "workers", "--finished", "--json"])).unwrap();
    all["workers"][0]["process"] == "ended"
}

/// The end of a record of Claude Code at a usage limit.
fn limit(path: &Path, resets: u64) {
    let line = serde_json::json!({"type": "assistant", "isApiErrorMessage": true,
        "error": "rate_limit", "quotaLimits": {"status": "rejected", "resetsAt": resets},
        "message": {"model": "<synthetic>"}});
    fs::write(path, format!("{line}\n")).unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_worker_that_lost_its_task_does_not_go_on_after_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    start_known(root, "claude");
    let id = "0b1c2d3e-0000-4000-8000-000000000001";
    let folder = root.join("projects/-w");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{id}.jsonl"));
    let now = seconds();
    limit(&path, now + 3600);
    let resume = format!("claude --resume {id}");
    tell_agent(root, "slc-worker-R1", Activity::Error, &path, &resume);
    let number = format!("#{}", session(root, "slc-worker-R1").id);
    ok(root, &["continue", "on", &number]);
    let list = root.join("state/after-limit/sessions.json");
    let entries = || fs::read_to_string(&list).unwrap();
    assert!(entries().contains("claude"));
    // Its session goes on without the task.
    ok(root, &["task", "stop", "R1", "other work"]);
    limit(&path, now - 400);
    // A record of the same length counts as unchanged.
    let longer = fs::read_to_string(&path).unwrap() + "\n";
    fs::write(&path, longer).unwrap();
    until(|| entries() == "[]" || !typed(root, "1").is_empty());
    assert!(typed(root, "1").is_empty());
    fs::write(root.join("done-1"), "").unwrap();
}

fn seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_usage_limit_is_shown_with_its_reset_and_can_be_waited_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    start_known(root, "claude");
    let id = "0b1c2d3e-0000-4000-8000-000000000001";
    let folder = root.join("projects/-w");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{id}.jsonl"));
    let now = seconds();
    let limited = |resets| limit(&path, resets);
    limited(now + 3600);
    let resume = format!("claude --resume {id}");
    tell_agent(root, "slc-worker-R1", Activity::Error, &path, &resume);

    let shown = worker(root, 1);
    assert_eq!(shown["resets_ms"], (now + 3600) * 1000);
    assert_eq!(shown["needs"][0]["kind"], "limit");
    let advice = shown["needs"][0]["command"].as_str().unwrap();
    assert!(ok(root, &["task", "workers"]).contains("waits for a usage limit · resets "));
    let read =
        |args: &[&str]| -> serde_json::Value { serde_json::from_str(&ok(root, args)).unwrap() };
    let item = &read(&["task", "inbox", "--json"])["items"][0];
    members(
        item,
        "kind task run worktree owner goal resets_ms raised_ms",
    );
    assert_eq!(item["kind"], "limit");
    let text = ok(root, &["task", "inbox"]);
    assert!(
        text.contains("  limit  waits") && !text.contains("stalled"),
        "{text}"
    );
    // Told once, as an event of its own, and once more for another reset.
    let events = |kinds: &str| {
        let batch = read(&["task", "watch", "--kinds", kinds, "--json"]);
        batch["events"].as_array().unwrap().clone()
    };
    assert_eq!(events("limit").len(), 1);
    assert_eq!(events("limit")[0]["resets_ms"], (now + 3600) * 1000);
    limited(now + 7200);
    assert_eq!(worker(root, 1)["resets_ms"], (now + 7200) * 1000);
    assert_eq!(events("limit").len(), 2);
    assert!(events("stall").is_empty());

    // Long after the reset it is stuck like any other, and the lead can look.
    limited(now - 700);
    let need = &worker(root, 1)["needs"][0];
    assert_eq!(need["kind"], "error");
    let look = need["command"].as_str().unwrap();
    assert!(
        isolated(root, "sh")
            .args(["-c", look])
            .status()
            .unwrap()
            .success(),
        "{look}"
    );

    // The command it names works for a session that its supervisor started.
    let words: Vec<_> = advice.split(' ').skip(1).collect();
    let number = words[2].trim_matches('\'');
    assert_eq!(words[..2], ["continue", "on"]);
    limited(now - 400);
    ok(root, &["continue", "on", number]);
    until(|| {
        typed(root, "1")
            .iter()
            .any(|l| l.contains("usage limit has reset"))
    });
    fs::write(
        &path,
        "{\"type\":\"user\",\"message\":{\"content\":\"on\"}}\n",
    )
    .unwrap();
    tell(root, "slc-worker-R1", Activity::Busy);
    assert!(worker(root, 1)["resets_ms"].is_null());
    assert_eq!(ok(root, &["task", "inbox"]), "");
    assert_eq!(typed(root, "1").len(), 1);
    fs::write(root.join("done-1"), "").unwrap();
}

/// Agents under names whose options slc knows. Each writes its arguments.
fn known_agents(root: &Path) {
    let mut entries = vec![];
    for name in ["claude", "codex"] {
        let program = root.join(name);
        let script = "#!/bin/sh\nprintf '%s ' \"$@\" > \"$HOME/got\"\nsleep 60\n";
        fs::write(&program, script).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        fs::set_permissions(&program, mode).unwrap();
        entries.push(serde_json::json!({"id": name, "command": [program], "prompt": "argument"}));
    }
    fs::create_dir_all(root.join("config/slc")).unwrap();
    let agents = serde_json::json!({ "agents": entries });
    fs::write(root.join("config/slc/agents.json"), agents.to_string()).unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn only_the_user_chooses_that_a_worker_never_asks() {
    let dir = tempfile::tempdir().unwrap();
    let root = &dir.path().canonicalize().unwrap();
    let _daemon = daemon(root);
    known_agents(root);
    start_lead(root, "lead");
    shell(root, "mine", &["sh", "-c", "sleep 60"]);
    for goal in ["one", "two", "three", "four"] {
        ok(root, &["task", "new", goal]);
    }
    let skip = |task, agent| {
        let start = ["task", "start", task, "--agent", agent];
        [&start[..], &["--permissions", "skip"]].concat()
    };
    let no = |args: &[&str]| {
        let out = lead(root, "lead", args);
        assert!(!out.status.success(), "{args:?} {out:?}");
        text(&out.stderr)
    };

    let error = no(&skip("T1", "claude"));
    assert!(
        error.contains("slc agent set claude permissions skip")
            && error.contains("a shell of their own"),
        "{error}"
    );
    // No other way through slc leads around it, and nothing was started.
    no(&["agent", "set", "claude", "permissions", "skip"]);
    no(&["agent", "set", "codex", "args", "--", "-a", "never"]);
    no(&["agent", "start", "claude", "--permissions", "skip"]);
    no(&["agent", "start", "codex", "--arg", "--yolo"]);
    assert_eq!(sessions(root).len(), 2);
    assert!(ok(root, &["task", "list"]).contains("T1  pending"));
    // A value stays the value of its option.
    let plan = ["--permissions", "plan", "--model", "--yolo"];
    led(
        root,
        "lead",
        &[&["task", "start", "T1", "--agent", "codex"][..], &plan].concat(),
    );

    // The user in a shell, and outside any session.
    let out = lead(root, "mine", &skip("T2", "claude"));
    assert!(out.status.success(), "{out:?}");
    assert!(text(&out.stderr).contains("NEVER ASKS PERMISSION"));
    ok(root, &["agent", "set", "claude", "permissions", "skip"]);

    // Their default is their choice, with and without the option.
    fs::remove_file(root.join("got")).unwrap();
    for start in [&skip("T3", "claude")[..], &skip("T4", "claude")[..5]] {
        let out = lead(root, "lead", start);
        assert!(out.status.success(), "{out:?}");
        assert!(text(&out.stderr).contains("NEVER ASKS PERMISSION"));
    }
    until(|| {
        let got = fs::read_to_string(root.join("got")).unwrap_or_default();
        got.contains("--permission-mode=bypassPermissions")
    });
    // It counts for that agent alone.
    ok(root, &["task", "new", "five"]);
    no(&skip("T5", "codex"));
    for run in ["R1", "R2", "R3", "R4"] {
        ok(root, &["task", "stop", run, "enough", "--end"]);
    }
    fs::write(root.join("done-lead"), "").unwrap();
}
