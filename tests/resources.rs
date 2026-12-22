//! `slc resources` against a daemon double that owns a real shell.
use serde_json::Value;
use std::{
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Notice, Request, SessionInfo};

fn slc(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_subline-code"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("SUBLINE_CODE_STATE_DIR", root.join("state"))
        .env("SUBLINE_TERMINAL_SOCKET", root.join("daemon.sock"))
        .current_dir(root)
        .stdin(Stdio::null())
        .arg("resources")
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Answers `clients` with a list of one session.
fn double(root: &Path, session: SessionInfo, clients: usize) -> thread::JoinHandle<()> {
    let listener = UnixListener::bind(root.join("daemon.sock")).unwrap();
    thread::spawn(move || {
        for _ in 0..clients {
            let (mut socket, _) = listener.accept().unwrap();
            let limit = Some(Duration::from_secs(10));
            socket.set_read_timeout(limit).unwrap();
            while let Ok(Some(request)) = wire::read(&mut socket) {
                let answer = match request {
                    Request::Hello { .. } => Notice::Hello {
                        version: wire::VERSION,
                        build: "test".into(),
                    },
                    Request::List => Notice::Sessions(vec![session.clone()]),
                    other => panic!("only reads, got {other:?}"),
                };
                wire::write(&mut socket, &answer).unwrap();
            }
        }
    })
}

#[test]
fn a_session_counts_with_all_programs_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let missing = slc(root, &[]);
    assert!(!missing.status.success(), "no session service");
    let mut shell = Command::new("sh")
        .args(["-c", "sleep 60 & echo $! > child; wait"])
        .current_dir(root)
        .spawn()
        .unwrap();
    let start = Instant::now();
    let child = loop {
        let file = std::fs::read_to_string(root.join("child")).unwrap_or_default();
        if let Ok(pid) = file.trim().parse::<u32>() {
            // Until it has replaced the shell that started it.
            let ps = Command::new("ps")
                .args(["-o", "comm=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            if text(&ps.stdout).trim().ends_with("sleep") {
                break pid;
            }
        }
        assert!(start.elapsed() < Duration::from_secs(60));
        thread::sleep(Duration::from_millis(10));
    };
    let session = SessionInfo {
        pid: Some(shell.id()),
        ..SessionInfo::named(wire::SessionId(7), "lead\x1b[2J")
    };
    let server = double(root, session, 2);
    let json = slc(root, &["--json"]);
    let plain = slc(root, &[]);
    server.join().unwrap();
    let _ = Command::new("kill").arg(child.to_string()).status();
    shell.wait().unwrap();
    let value: Value = serde_json::from_slice(&json.stdout).unwrap();
    let groups = value["groups"].as_array().unwrap();
    let kind = |k: &str| groups.iter().find(|g| g["kind"] == k).unwrap();
    let lead = kind("session");
    assert_eq!(lead["session"]["id"], 7);
    let pids: Vec<_> = lead["processes"].as_array().unwrap().iter().collect();
    assert_eq!(pids.len(), 2, "{lead}");
    assert!(
        pids.iter()
            .any(|p| p["pid"] == child && p["name"] == "sleep")
    );
    assert!(lead["memory"].as_u64().unwrap() > 0 && lead["cpu"].is_number());
    // The daemon is this test.
    assert_eq!(kind("daemon")["processes"][0]["pid"], std::process::id());
    let plain = text(&plain.stdout);
    assert!(plain.contains("#7  lead[2J  2 processes"), "{plain}");
}

#[test]
fn worktrees_are_measured_without_a_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let init = Command::new("git").args(["init", "-q"]).arg(&root).status();
    assert!(init.unwrap().success());
    std::fs::create_dir_all(root.join("web/node_modules")).unwrap();
    std::fs::write(root.join("web/node_modules/a"), vec![1; 200_000]).unwrap();
    let out = slc(&root, &["--disk", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    let tree = &value["worktrees"][0];
    assert_eq!(tree["built"][0]["path"], "web/node_modules");
    assert!(tree["bytes"].as_u64() > tree["built"][0]["bytes"].as_u64());
    let plain = text(&slc(&root, &["--disk"]).stdout);
    assert!(plain.contains("web/node_modules") && plain.contains("free on the disk"));
    for args in [&["--bad"][..], &["--json", "--json"], &["name"]] {
        let out = slc(&root, args);
        assert!(!out.status.success());
        assert!(text(&out.stderr).contains("Usage: slc resources"));
    }
    assert!(text(&slc(&root, &["resources", "--help"]).stdout).contains("--disk"));
}
