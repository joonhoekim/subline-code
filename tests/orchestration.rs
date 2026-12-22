//! Interactive launch coverage uses only a private socket and disposable sessions.
mod support;
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use support::*;

fn worker_states(root: &Path) -> Vec<subline_terminal_proto::Activity> {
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
        .filter(|s| s.ended.is_none() && s.name.starts_with("slc-worker-"))
        .filter_map(|s| s.status.map(|report| report.state))
        .collect()
}

/// Gives the browser started from the home `root` the list of the machine's fonts.
/// In an empty home it reads every font first, which can take longer than the
/// workbench waits for a browser. A browser of the test's own makes the list, and
/// is quick when an earlier run has.
fn browser_fonts(root: &Path) {
    let cache = Path::new(env!("CARGO_TARGET_TMPDIR")).join("browser-fonts");
    fs::create_dir_all(cache.join(".cache/fontconfig")).unwrap();
    let lock = fs::File::create(cache.join("lock")).unwrap();
    lock.lock().unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let browser = std::env::var_os("SUBLINE_CODE_BROWSER").map_or_else(
        || {
            let names = [
                "google-chrome",
                "chromium",
                "google-chrome-stable",
                "chromium-browser",
            ];
            let find = |name| {
                std::env::split_paths(&path)
                    .map(|dir| dir.join(name))
                    .find(|p| p.is_file())
            };
            names.iter().find_map(find).expect("Chrome or Chromium")
        },
        Into::into,
    );
    let profile = tempfile::tempdir().unwrap();
    let mut child = isolated(&cache, browser.to_str().unwrap())
        .env_remove("XDG_CACHE_HOME")
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .args(["--headless", "--no-first-run", "--dump-dom"])
        .arg("data:text/html,a")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(90);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the browser did not list the fonts");
        }
        thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
    fs::create_dir_all(root.join(".cache")).unwrap();
    std::os::unix::fs::symlink(
        cache.join(".cache/fontconfig"),
        root.join(".cache/fontconfig"),
    )
    .unwrap();
}

#[test]
#[ignore = "requires subline-terminald and Chrome or Chromium with sandbox support"]
fn a_report_hands_the_same_live_tab_to_the_lead_after_worker_exit() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    browser_fonts(root);
    let _daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    until(|| root.join("daemon.sock").exists());
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let start_url = format!("http://{}/start", server.local_addr().unwrap());
    // Chromium resolves *.localhost to loopback, outside the local-only host list.
    let url = format!(
        "http://preview.localhost:{}/",
        server.local_addr().unwrap().port()
    );
    server.set_nonblocking(true).unwrap();
    let destination = url.clone();
    let fixture = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok((mut client, _)) = server.accept() {
                client
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut request = [0; 4096];
                let Ok(n @ 1..) = client.read(&mut request) else {
                    continue;
                };
                if request[..n].starts_with(b"GET /start ") {
                    write!(
                        client,
                        "HTTP/1.1 302 Found\r\nLocation: {destination}\r\nConnection: close\r\n\r\n"
                    )
                    .unwrap();
                    continue;
                }
                client.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<link rel=icon href='data:,'><input id=name><button onclick=\"if(document.querySelector('input').value==='kept') location.hash='filled'\">Submit</button>").unwrap();
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("no browser request");
    });
    ok(root, &["task", "new", "Handoff"]);
    let start = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_BROWSER_HEADLESS", "1")
        // Chrome finds its index of fonts there. Making one takes seconds.
        .env("HOME", std::env::var_os("HOME").unwrap())
        .args([
            "task",
            "start",
            "T1",
            "--",
            "sh",
            "-c",
            r##"set -eu
exec 2>errors
s=$SUBLINE_CODE_BIN
"$s" browser open "$0" > origin
"$s" browser fill '#name' kept
"$s" browser click button
"$s" browser url > page
"$s" browser screenshot worker.png
"$s" finish done --evidence checked --tab --request final
"$s" finish done --evidence checked --tab --request final
if "$s" browser fill '#name' changed; then exit 7; fi
if "$s" browser close; then exit 8; fi
touch transferred"##,
            &start_url,
        ])
        .output()
        .unwrap();
    assert!(start.status.success(), "{:?}", start.stderr);
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let card = ok(root, &["task", "show", "T1"]);
        if card.contains("direct command ended") || Instant::now() >= end {
            assert!(
                card.contains("R1  review") && root.join("transferred").exists(),
                "{card}\n{}",
                fs::read_to_string(root.join("errors")).unwrap_or_default()
            );
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    fixture.join().unwrap();
    assert_eq!(
        fs::read_to_string(root.join("origin")).unwrap().trim(),
        url.trim_end_matches('/')
    );
    assert_eq!(
        fs::read_to_string(root.join("page")).unwrap().trim(),
        format!("{url}#filled")
    );
    assert_eq!(
        ok(root, &["task", "preview", "R1"]),
        url.trim_end_matches('/')
    );
    assert!(ok(root, &["task", "inbox"]).contains("Live tab"));
    ok(root, &["task", "preview", "R1", "--open"]);
    ok(root, &["task", "preview", "R1", "--screenshot", "lead.png"]);
    let original = fs::read(root.join("worker.png")).unwrap();
    assert!(original.starts_with(b"\x89PNG"));
    assert_eq!(original, fs::read(root.join("lead.png")).unwrap());
    assert!(
        !cli(root, &["task", "preview", "R1", "--screenshot", "lead.png"])
            .status
            .success()
    );
    let db = subline_core::Store::reader(&root.join("state"))
        .unwrap()
        .unwrap();
    let key = db.task(1).unwrap().runs.remove(0).observation_key.unwrap();
    let endpoint = Path::new("/tmp").join(format!("slc-tab-{key}"));
    assert!(endpoint.exists());
    ok(root, &["task", "accept", "R1", "verified"]);
    until(|| !endpoint.exists());
    assert!(
        !cli(root, &["task", "preview", "R1", "--open"])
            .status
            .success()
    );
}

#[test]
fn lead_inbox_shows_worktrees_and_respects_repo_and_worker_boundaries() {
    use subline_core::{Store, Worker};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let other = root.join("other project");
    fs::create_dir(&other).unwrap();
    assert!(ok(root, &["task", "inbox"]).is_empty());
    ok(root, &["task", "new", "layout", "--owner", "tabs"]);
    ok(root, &["task", "new", "theme", "--repo", "other project"]);
    let mut db = Store::open(&root.join("state")).unwrap();
    for task in [1, 2] {
        let session = task.to_string();
        let claim = db.claim(task, &["program".into()], &session).unwrap();
        let token = db
            .register(claim.id, &claim.ticket.unwrap(), &session)
            .unwrap();
        let worker = Worker {
            run: claim.id,
            session: &session,
            token: &token,
        };
        if task == 1 {
            db.finish(&worker, "done", "checked focus", "finish")
                .unwrap();
        } else {
            db.ask(&worker, "Colour?\x1b[2J", "ask").unwrap();
            let q = db.ask(&worker, "Font?", "font").unwrap();
            db.reply(q, "mono", "answer").unwrap();
            db.delivered(&worker, q).unwrap();
        }
    }
    let all = ok(root, &["task", "inbox"]);
    let local = ok(root, &["task", "inbox", "--repo", "."]);
    let second = ok(root, &["task", "inbox", "--repo", "other project"]);
    assert_eq!(all, format!("{second}\n{local}"));
    assert!(local.contains(&format!(
        "T1  R1  {}  tabs  layout",
        root.canonicalize().unwrap().display()
    )));
    assert!(local.contains("review  done"));
    assert!(local.contains("Evidence  checked focus"));
    assert!(second.contains(&format!(
        "T2  R2  {}",
        other.canonicalize().unwrap().display()
    )));
    assert!(second.contains("Q1  question  Colour?"));
    assert!(!second.contains('\x1b'));
    assert!(
        !second
            .lines()
            .any(|line| line.trim_start().starts_with("Q2  "))
    );
    ok(root, &["task", "reply", "Q1", "blue"]);
    ok(root, &["task", "stop", "R2", "interrupted"]);
    let stopped = ok(root, &["task", "inbox", "--repo", "other project"]);
    assert!(stopped.contains("Q1  stopped"));
    assert!(stopped.contains("undelivered  blue"));
    assert!(stopped.contains("Q2  stopped"));
    assert!(stopped.contains("delivered, unacknowledged  mono"));
    assert_eq!(ok(root, &["task", "inbox"]), format!("{local}\n{stopped}"));
    let denied = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_RUN", "1")
        .args(["task", "inbox"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("use worker commands"));
    assert!(
        !cli(root, &["--via", "unused", "task", "inbox"])
            .status
            .success()
    );
}

#[test]
fn observation_is_bound_to_registration_even_if_run_and_session_numbers_repeat() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let register = || {
        ok(root, &["task", "new", "repeated"]);
        let mut db = subline_core::Store::open(&root.join("state")).unwrap();
        let claim = db.claim(1, &["sh".into()], "launch").unwrap();
        assert_eq!(claim.id, 1);
        db.register(1, &claim.ticket.unwrap(), "12").unwrap();
        let before = db.task(1).unwrap().runs.remove(0).observation_key.unwrap();
        db.decide(1, false, "stop", "stop").unwrap();
        let after = db.task(1).unwrap().runs.remove(0).observation_key.unwrap();
        assert_eq!(before, after);
        after
    };
    let key = register();
    let state = root.join("state");
    fs::rename(state.join("tasks.sqlite3"), root.join("previous.sqlite3")).unwrap();
    assert_ne!(key, register());
    assert!(ok(root, &["task", "show", "T1"]).contains("unknown, check the session"));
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

fn launch_reply(root: &Path, reject: bool) -> thread::JoinHandle<()> {
    use std::os::unix::net::UnixListener;
    use subline_terminal_proto::{self as wire, Notice, Request};
    ok(root, &["task", "new", "Recover registration"]);
    let listener = UnixListener::bind(root.join("daemon.sock")).unwrap();
    let state = root.join("state");
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        assert!(matches!(
            wire::read(&mut socket).unwrap(),
            Some(Request::Hello { .. })
        ));
        wire::write(
            &mut socket,
            &Notice::Hello {
                version: wire::VERSION,
                build: "test".into(),
            },
        )
        .unwrap();
        let Some(Request::Environment(vars)) = wire::read(&mut socket).unwrap() else {
            panic!("expected launch environment")
        };
        let ticket = vars
            .iter()
            .find_map(|v| v.strip_prefix(b"SUBLINE_CODE_TICKET="))
            .unwrap();
        assert!(matches!(
            wire::read(&mut socket).unwrap(),
            Some(Request::New { .. })
        ));
        if reject {
            wire::write(&mut socket, &Notice::Error("spawn denied".into())).unwrap();
            return;
        }
        drop(socket);
        drop(listener);
        thread::sleep(Duration::from_millis(650));
        let mut db = subline_core::Store::open(&state).unwrap();
        db.register(1, std::str::from_utf8(ticket).unwrap(), "12")
            .unwrap();
        assert!(!db.reject_launch(1, "late error").unwrap());
    })
}

#[test]
fn daemon_rejection_retires_the_unused_ticket() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let daemon = launch_reply(root, true);
    let out = cli(root, &["task", "start", "T1", "--", "sh"]);
    daemon.join().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("spawn denied"));
    assert!(ok(root, &["task", "show", "T1"]).contains("R1  stopped"));
}

#[test]
fn lost_attachment_reply_reconciles_the_same_run_without_a_second_launch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let daemon = launch_reply(root, false);
    let start = ["task", "start", "T1", "--request", "launch", "--", "sh"];
    assert_eq!(ok(root, &start), "R1");
    daemon.join().unwrap();
    assert_eq!(ok(root, &start), "R1");
    assert!(ok(root, &["task", "show", "T1"]).contains("R1  running  ·  session #12"));
}

#[test]
fn readiness_and_follow_up_require_acceptance() {
    use subline_core::{Store, Worker};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    ok(
        root,
        &[
            "task", "new", "Original", "--owner", "layout", "--files", "tabs.rs", "--expect",
            "test", "--repo", "other",
        ],
    );
    ok(root, &["task", "new", "Integration", "--after", "T1"]);
    let mut db = Store::open(&root.join("state")).unwrap();
    let claim = db.claim(1, &["program".into()], "run").unwrap();
    let token = db.register(claim.id, &claim.ticket.unwrap(), "7").unwrap();
    let m = Worker {
        run: claim.id,
        session: "7",
        token: &token,
    };
    db.finish(&m, "Done", "Worked", "result").unwrap();
    let next = [
        "task",
        "follow-up",
        "R1",
        "Additional test",
        "--expect",
        "more",
        "--request",
        "next",
    ];
    assert!(!cli(root, &next).status.success());
    assert!(ok(root, &["task", "list", "--ready"]).is_empty());
    assert!(ok(root, &["task", "list"]).contains("T1 review"));
    assert!(
        !cli(root, &["task", "start", "T2", "--", "true"])
            .status
            .success()
    );
    assert!(db.task(2).unwrap().runs.is_empty());
    ok(root, &["task", "accept", "R1", "checked"]);
    assert!(ok(root, &["task", "list", "--ready"]).contains("T2  pending"));
    for _ in 0..2 {
        assert_eq!(ok(root, &next), "T3");
    }
    let task = db.task(3).unwrap();
    assert_eq!(task.root, other.canonicalize().unwrap());
    assert_eq!(task.owner, "layout");
    assert_eq!(task.files, "tabs.rs");
    assert_eq!(task.expected, "more");
    assert_eq!(task.follow_up, Some(1));
    assert!(ok(root, &["task", "show", "T3"]).contains("Follow-up to R1"));
    assert!(ok(root, &["task", "list", "--ready", "--repo", "other"]).contains("T3  pending"));
    for invalid in ["T2,", "R1", "T0", "unknown"] {
        assert!(
            !cli(root, &["task", "new", "invalid", "--after", invalid])
                .status
                .success()
        );
    }
    assert!(
        !cli(root, &["task", "start", "T3", "--", "true"])
            .status
            .success()
    );
    assert!(ok(root, &["task", "list", "--ready", "--repo", "other"]).is_empty());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn follow_up_context_shares_the_accepted_report_without_the_old_mail() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    until(|| root.join("daemon.sock").exists());
    ok(root, &["task", "new", "First change"]);
    ok(
        root,
        &[
            "task",
            "start",
            "T1",
            "--",
            "sh",
            "-c",
            r#"set -eu
bin=$SUBLINE_CODE_BIN
q=$("$bin" ask "private question")
"$bin" wait "$q" --timeout 10
"$bin" ack "$q"
"$bin" finish "first result" --evidence "original evidence""#,
        ],
    );
    until(|| ok(root, &["task", "inbox"]).contains("private question"));
    ok(root, &["task", "reply", "Q1", "private answer"]);
    until(|| ok(root, &["task", "show", "T1"]).contains("R1  review"));
    ok(root, &["task", "accept", "R1", "validated"]);
    ok(root, &["task", "follow-up", "R1", "Next change"]);
    ok(
        root,
        &[
            "task",
            "start",
            "T2",
            "--",
            "sh",
            "-c",
            r#"set -eu
printf '%s' "$0" > brief
"$SUBLINE_CODE_BIN" context --run R2 > context
"$SUBLINE_CODE_BIN" finish "next result" --evidence "next check""#,
        ],
    );
    until(|| ok(root, &["task", "show", "T2"]).contains("R2  review"));
    let brief = fs::read_to_string(root.join("brief")).unwrap();
    let context = fs::read_to_string(root.join("context")).unwrap();
    assert!(brief.contains("Follow-up to R1"));
    assert!(brief.contains("Only the lead asks the user"));
    assert!(context.contains("Only the lead asks the user"));
    assert!(!brief.contains("original evidence"));
    for expected in [
        "Next change",
        "first result",
        "original evidence",
        "validated",
    ] {
        assert!(context.contains(expected));
    }
    assert!(!context.contains("private question") && !context.contains("private answer"));
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn review_preview_is_explicit_and_retirement_does_not_imply_exit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    until(|| root.join("daemon.sock").exists());
    let url = "https://staging.example.test:4321/review?a=1&b=two#item";
    let opener = root.join(if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    });
    fs::write(
        &opener,
        "#!/bin/sh\n[ ! -e fail ] || exit 17\nprintf '%s %s\\n' \"$#\" \"$1\" >> opened\n",
    )
    .unwrap();
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o700)).unwrap();
    let preview = |open: bool| {
        let mut cmd = isolated(root, env!("CARGO_BIN_EXE_subline-code"));
        cmd.env("PATH", root).args(["task", "preview", "R1"]);
        if open {
            cmd.arg("--open");
        }
        cmd.output().unwrap()
    };
    ok(root, &["task", "new", "Check staging page"]);
    ok(
        root,
        &[
            "task",
            "start",
            "T1",
            "--",
            "sh",
            "-c",
            r#"set -eu
if "$SUBLINE_CODE_BIN" finish unsafe --evidence skip --preview file:///tmp/index; then exit 2; fi
"$SUBLINE_CODE_BIN" finish layout --evidence checked --preview "$0"
while [ ! -e allow-exit ]; do sleep 0.05; done
echo done > after-stop"#,
            url,
        ],
    );
    until(|| ok(root, &["task", "inbox"]).contains(url));
    let text = preview(false);
    assert!(text.status.success());
    assert_eq!(String::from_utf8(text.stdout).unwrap().trim(), url);
    assert!(!root.join("opened").exists());
    let blocked = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_BROWSER_LOCAL_ONLY", "1")
        .env("PATH", root)
        .args(["task", "preview", "R1", "--open"])
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("local-only"));
    assert!(!root.join("opened").exists());
    assert!(preview(true).status.success());
    fs::write(root.join("fail"), "").unwrap();
    let failure = preview(true);
    assert!(!failure.status.success());
    assert!(String::from_utf8_lossy(&failure.stderr).contains("17"));
    fs::rename(root.join("fail"), root.join("failed")).unwrap();
    assert!(ok(root, &["task", "show", "T1"]).contains("R1  review"));
    ok(root, &["task", "stop", "R1", "revise"]);
    let stopped = ok(root, &["task", "show", "T1"]);
    assert!(stopped.contains("R1  stopped") && stopped.contains("supervisor active"));
    assert!(!preview(true).status.success());
    assert_eq!(
        fs::read_to_string(root.join("opened")).unwrap(),
        format!("1 {url}\n")
    );
    fs::write(root.join("allow-exit"), "").unwrap();
    until(|| ok(root, &["task", "show", "T1"]).contains("direct command ended"));
    assert!(root.join("after-stop").exists());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn two_disposable_sessions_share_a_worktree_and_receive_different_answers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    until(|| root.join("daemon.sock").exists());
    fs::write(
        root.join("worker.sh"),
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
                    "worker.sh"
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
    assert_eq!(worker_states(root), [Activity::Waiting; 2]);
    let socket = fs::read_to_string(root.join("socket-1")).unwrap();
    let outside = cli(root, &["--via", &socket, "context"]);
    assert!(!outside.status.success());
    assert!(String::from_utf8_lossy(&outside.stderr).contains("outside the assigned worker"));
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
                "worker.sh"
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
    until(|| worker_states(root) == [Activity::Busy; 2]);
    fs::write(root.join("allow-finish"), "").unwrap();
    until(|| worker_states(root) == [Activity::Done; 2]);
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

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn workers_delegate_recursively_while_the_lead_answers_and_reviews() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    until(|| root.join("daemon.sock").exists());
    fs::write(root.join("delegate.sh"), r#"set -eu
s=$SUBLINE_CODE_BIN
level=$1
brief=$2
socket=$(printf '%s\n' "$brief" | awk -F"'" '/ --via / {print $4;exit}')
test -n "$socket"
test "$SUBLINE_CODE_BROWSER_LOCAL_ONLY" = 1
printf '%s' "$brief" | grep -q 'Local-only mode'
if env -i "$s" --via "$socket" finish unsafe --evidence skip --preview https://preview.example 2> "blocked-$level"; then exit 2; fi
grep -q local-only "blocked-$level"
if "$s" task inbox; then exit 4; fi
if [ "$level" = 3 ]; then
    if "$s" delegate extra -- /bin/false; then exit 5; fi
    q=$("$s" ask 'leaf question')
    answer=$("$s" wait "$q" --timeout 15)
    test "$answer" = 'leaf answer'
    "$s" ack "$q"
else
    next=$((level+1))
    if [ "$level" = 1 ]; then
        # Keep the bridge client environment empty. The child fixture needs
        # awk and grep even on systems where /bin/sh has no default PATH.
        env -i "$s" --via "$socket" delegate "part $next" --request sub -- "$(command -v env)" PATH="$PATH" /bin/sh delegate.sh "$next"
    else
        "$s" delegate "part $next" --request sub -- /bin/sh delegate.sh "$next"
    fi
    if "$s" finish early --evidence none; then exit 6; fi
    "$s" children --timeout 15 > "children-$level"
    grep -q "Result  verified $next" "children-$level"
    if grep -q 'leaf question\|leaf answer' "children-$level"; then exit 7; fi
fi
"$s" finish "verified $level" --evidence "checked $level"
"#).unwrap();
    ok(root, &["task", "new", "root"]);
    let start = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_BROWSER_LOCAL_ONLY", "1")
        .args([
            "task",
            "start",
            "T1",
            "--max-workers",
            "3",
            "--",
            "/bin/sh",
            "delegate.sh",
            "1",
        ])
        .output()
        .unwrap();
    assert!(start.status.success(), "{start:?}");
    until(|| ok(root, &["task", "inbox"]).contains("leaf question"));
    assert_eq!(worker_states(root).len(), 3);
    assert!(ok(root, &["task", "show", "T2"]).contains("Delegated by R1"));
    assert!(ok(root, &["task", "show", "T2"]).contains("Delegated tasks  T3"));
    ok(root, &["task", "reply", "Q1", "leaf answer"]);
    for level in [3, 2, 1] {
        until(|| ok(root, &["task", "inbox"]).contains(&format!("review  verified {level}")));
        ok(root, &["task", "accept", &format!("R{level}"), "verified"]);
    }
    assert!(ok(root, &["task", "inbox"]).is_empty());
    assert_eq!(ok(root, &["task", "list"]).matches("closed").count(), 3);
}

#[test]
fn an_empty_list_says_so_where_a_script_does_not_count_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (args, says) in [
        (&["task", "list"][..], "No tasks in this worktree"),
        (&["task", "list", "--ready"], "No task is ready"),
        (&["task", "inbox"], "Nothing needs attention"),
    ] {
        let out = cli(root, args);
        assert!(out.status.success() && out.stdout.is_empty(), "{out:?}");
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.contains(says), "{said}");
    }
}
