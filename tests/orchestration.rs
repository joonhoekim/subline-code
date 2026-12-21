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

fn member_states(root: &Path) -> Vec<subline_terminal_proto::Activity> {
    use subline_terminal_proto::{self as wire, Notice, Request};
    let mut socket = wire::Stream::connect(root.join("daemon.sock")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    wire::write(
        &mut socket,
        &Request::Hello {
            version: wire::VERSION,
        },
    )
    .unwrap();
    assert!(matches!(
        wire::read(&mut socket).unwrap(),
        Some(Notice::Hello { .. })
    ));
    wire::write(&mut socket, &Request::List).unwrap();
    let Some(Notice::Sessions(rows)) = wire::read(&mut socket).unwrap() else {
        panic!("expected sessions")
    };
    rows.into_iter()
        .filter(|s| s.ended.is_none() && s.name.starts_with("slc-member-"))
        .filter_map(|s| s.status.map(|report| report.state))
        .collect()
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
q=$(env -i "$SUBLINE_CODE_BIN" --via "$socket" ask 'Which panel?' --request ask1)
if "$SUBLINE_CODE_BIN" wait "$q" --timeout 0; then exit 5; fi
echo "$q" > "question-$SUBLINE_CODE_RUN"
a=$("$SUBLINE_CODE_BIN" wait "$q" --timeout 15)
"$SUBLINE_CODE_BIN" ack "$q"
while [ ! -e allow-finish ]; do sleep 0.05; done
"$SUBLINE_CODE_BIN" finish "Panel $a" --evidence "verified $a" --request report
while [ ! -e allow-exit ]; do sleep 0.05; done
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
    use subline_terminal_proto::Activity;
    assert_eq!(member_states(root), [Activity::Waiting; 2]);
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
    until(|| member_states(root) == [Activity::Busy; 2]);
    fs::write(root.join("allow-finish"), "").unwrap();
    until(|| member_states(root) == [Activity::Done; 2]);
    fs::write(root.join("allow-exit"), "").unwrap();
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
