use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_core::{Assignment, Member, Store};

fn watch(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_subline-code"));
    cmd.current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("SUBLINE_CODE_STATE_DIR", root.join("state"))
        .env("SUBLINE_TERMINAL_SOCKET", root.join("private.sock"))
        .args(["task", "watch"])
        .stdin(Stdio::null());
    cmd
}

fn read(root: &Path, args: &[&str]) -> String {
    let output = watch(root).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn batch(root: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&read(root, &[args, &["--json"]].concat())).unwrap()
}

fn create(db: &mut Store, root: &Path, key: &str) -> i64 {
    db.create(
        Assignment {
            root,
            goal: "private\x1b[2J",
            owner: "owner",
            files: "files",
            expected: "checks",
        },
        key,
    )
    .unwrap()
}

#[test]
fn checkpoint_and_replay_by_worktree_without_private_text() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let other = root.join("other dir");
    fs::create_dir(&other).unwrap();
    let mut db = Store::open(&root.join("state")).unwrap();
    let task = create(&mut db, root, "local");
    create(&mut db, &other, "other");
    assert_eq!(
        batch(root, &["--after", "now", "--repo", ".", "--timeout", "0"]),
        json!({"events": [], "cursor": 2, "timed_out": true})
    );
    let claim = db.claim(task, &["member".into()], "start").unwrap();
    let token = db
        .register(claim.id, &claim.ticket.unwrap(), "session")
        .unwrap();
    db.ask(
        &Member {
            run: claim.id,
            session: "session",
            token: &token,
        },
        "private\x1b[2J",
        "ask",
    )
    .unwrap();
    drop(db);
    assert_eq!(
        read(root, &["--repo", "."]),
        "1  create  T1\n3  start  T1  R1\n4  register  T1  R1\n5  ask  T1  R1  Q1\ncursor 5\n"
    );
    assert_eq!(
        batch(root, &["--repo", "other dir"]),
        json!({
            "cursor": 2, "timed_out": false,
            "events": [{"seq": 2, "kind": "create", "task": 2, "run": null, "question": null}]
        })
    );
    assert_eq!(
        read(root, &["--after", "2", "--repo", "other dir"]),
        "timeout\ncursor 2\n"
    );
    assert_eq!(
        batch(root, &["--after", "4"]),
        json!({
            "cursor": 5, "timed_out": false,
            "events": [{"seq": 5, "kind": "ask", "task": 1, "run": 1, "question": 1}]
        })
    );
}

#[test]
fn resumes_at_batch_boundary_without_skipping_events() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    for n in 1..=257 {
        create(&mut db, root, &n.to_string());
    }
    let first = batch(root, &[]);
    assert_eq!(first["events"].as_array().unwrap().len(), 256);
    assert_eq!(first["cursor"], 256);
    assert_eq!(
        read(root, &["--after", "256"]),
        "257  create  T257\ncursor 257\n"
    );
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    create(&mut db, &other, "remote");
    assert_eq!(
        read(root, &["--repo", "other"]),
        "258  create  T258\ncursor 258\n"
    );
}

#[test]
fn waits_for_matching_commit_and_distinguishes_timeout_from_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    create(&mut db, &other, "unrelated");
    let waiting = watch(root)
        .args(["--repo", ".", "--timeout", "3"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(200));
    create(&mut db, root, "local");
    let output = waiting.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"2  create  T2\ncursor 2\n");

    let start = Instant::now();
    assert_eq!(
        batch(root, &["--after", "2", "--timeout", "1"]),
        json!({"events": [], "cursor": 2, "timed_out": true})
    );
    assert!(start.elapsed() >= Duration::from_secs(1));
    for args in [
        ["--after", "-1"],
        ["--after", "9223372036854775808"],
        ["--timeout", "-1"],
        ["--json", "--json"],
    ] {
        let output = watch(root).args(args).output().unwrap();
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty());
    }
    let denied = watch(root).env("SUBLINE_CODE_RUN", "1").output().unwrap();
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
}
