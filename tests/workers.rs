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
