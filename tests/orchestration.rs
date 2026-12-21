//! Interactive launch coverage uses only a private socket and disposable sessions.
use std::{
    fs,
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn isolated(root: &Path, program: &str) -> Command {
    let mut cmd = Command::new(program);
    for (k, _) in std::env::vars_os() {
        if k.as_encoded_bytes().starts_with(b"SUBLINE_") {
            cmd.env_remove(k);
        }
    }
    cmd.current_dir(root)
        .env("SUBLINE_CODE_STATE_DIR", root.join("state"))
        .env("SUBLINE_TERMINAL_SOCKET", root.join("daemon.sock"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("xdg"))
        .env("HOME", root)
        .stdin(Stdio::null());
    cmd
}
fn cli(root: &Path, args: &[&str]) -> Output {
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .args(args)
        .output()
        .unwrap()
}
fn ok(root: &Path, args: &[&str]) -> String {
    let output = cli(root, args);
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}
fn until(mut test: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(12);
    while !test() {
        assert!(Instant::now() < end, "timed out waiting for member");
        thread::sleep(Duration::from_millis(80));
    }
}

#[test]
fn failed_launch_and_retry_do_not_claim_success() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(ok(root, &["task", "new", "missing daemon"]), "T1");
    for _ in 0..2 {
        assert!(
            !cli(
                root,
                &["task", "start", "T1", "--request", "key", "--", "sh"]
            )
            .status
            .success()
        );
    }
    let text = ok(root, &["task", "show", "T1"]);
    assert!(text.starts_with("T1  stopped"));
    assert!(!text.contains("R2"));
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn two_disposable_sessions_share_a_worktree_and_receive_different_answers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    until(|| root.join("daemon.sock").exists());
    fs::write(
        root.join("member.sh"),
        r#"set -eu
test -z "${SUBLINE_CODE_TICKET-}"
case "$1" in *"run R$SUBLINE_CODE_RUN"*) ;; *) exit 3 ;; esac
socket=$(printf '%s\n' "$1" | awk -F"'" '/ --via / {print $4;exit}')
test -n "$socket"
printf '%s' "$socket" > "socket-$SUBLINE_CODE_RUN"
env -i "$SUBLINE_CODE_BIN" --via "$socket" context --run "$SUBLINE_CODE_RUN" > "brief-$SUBLINE_CODE_RUN"
if env -i "$SUBLINE_CODE_BIN" --via "$socket" task list; then exit 8; fi
if "$SUBLINE_CODE_BIN" task list; then exit 4; fi
q=$("$SUBLINE_CODE_BIN" ask 'Which panel?' --request ask1)
if "$SUBLINE_CODE_BIN" wait "$q" --timeout 0; then exit 5; fi
echo "$q" > "question-$SUBLINE_CODE_RUN"
a=$("$SUBLINE_CODE_BIN" wait "$q" --timeout 15)
"$SUBLINE_CODE_BIN" ack "$q"
"$SUBLINE_CODE_BIN" finish "Panel $a" --evidence "verified $a" --request report
"#,
    )
    .unwrap();
    for (task, run, goal) in [("T1", "R1", "layout"), ("T2", "R2", "files")] {
        assert_eq!(ok(root, &["task", "new", goal]), task);
        assert_eq!(
            ok(
                root,
                &[
                    "task",
                    "start",
                    task,
                    "--request",
                    goal,
                    "--",
                    "sh",
                    "member.sh"
                ]
            ),
            run
        );
    }
    until(|| {
        [1, 2]
            .into_iter()
            .all(|i| root.join(format!("question-{i}")).exists())
    });
    let socket = fs::read_to_string(root.join("socket-1")).unwrap();
    let outside = cli(root, &["--via", &socket, "context"]);
    assert!(!outside.status.success());
    assert!(String::from_utf8_lossy(&outside.stderr).contains("outside the assigned member"));
    assert_eq!(
        ok(
            root,
            &[
                "task",
                "start",
                "T1",
                "--request",
                "layout",
                "--",
                "sh",
                "member.sh"
            ]
        ),
        "R1"
    );
    for (i, answer) in [(1, "left"), (2, "right")] {
        let q = fs::read_to_string(root.join(format!("question-{i}"))).unwrap();
        for _ in 0..2 {
            assert_eq!(
                ok(
                    root,
                    &["task", "reply", q.trim(), answer, "--request", answer]
                ),
                q.trim()
            );
        }
    }
    until(|| ok(root, &["task", "list"]).matches("  review  ").count() == 2);
    for (task, run, answer) in [("T1", "R1", "left"), ("T2", "R2", "right")] {
        let report = ok(root, &["task", "show", task]);
        assert!(report.contains(&format!("Result  Panel {answer}")));
        assert!(report.contains("acknowledged"));
        ok(root, &["task", "accept", run, "verified"]);
    }
    for (id, program) in [(3, "./nonexistent-program"), (4, "true")] {
        let task = ok(root, &["task", "new", program]);
        assert_eq!(task, format!("T{id}"));
        ok(root, &["task", "start", &task, "--", program]);
        until(|| ok(root, &["task", "show", &task]).contains("  stopped  "));
    }
}
