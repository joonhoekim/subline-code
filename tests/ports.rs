//! The daemon double owns a real shell child with a listening grandchild.
use std::{
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    os::unix::net::UnixListener,
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Notice, Request, SessionInfo};

fn isolated(root: &Path, program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", root)
        .env("SUBLINE_CODE_STATE_DIR", root.join("state"))
        .env("SUBLINE_TERMINAL_SOCKET", root.join("daemon.sock"))
        .current_dir(root)
        .stdin(Stdio::null());
    cmd
}

fn cli(root: &Path) -> Command {
    let mut cmd = isolated(root, env!("CARGO_BIN_EXE_subline-code"));
    cmd.arg("ports");
    cmd
}

#[test]
fn help_usage_and_remote_do_not_need_a_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let help = cli(root).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("[SESSION]"));
    for args in [&["a", "b"][..], &["--bad"], &["--json", "--json"]] {
        let out = cli(root).args(args).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Usage: slc ports"));
    }
    let out = cli(root).env(wire::remote::VAR, "remote").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unavailable"));
    assert!(!root.join("daemon.sock").exists());
}

#[test]
fn listener_child() {
    if std::env::var_os("SLC_PORTS_FIXTURE").is_none() {
        return;
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let _udp = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
    std::fs::write("port", listener.local_addr().unwrap().port().to_string()).unwrap();
    let _ = std::io::stdin().read(&mut [0]);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn entry(id: u64, name: &str, pid: Option<u32>) -> SessionInfo {
    SessionInfo {
        id: wire::SessionId(id),
        name: name.into(),
        pid,
        parent: None,
        title: String::new(),
        program: None,
        status: None,
        active_ms: 0,
        used_ms: 0,
        notified_ms: 0,
        attached: 0,
        ended: None,
        unseen: false,
        bell: false,
        cwd: None,
        progress: None,
        tail: vec![],
        folded: false,
        dir: None,
        said_ms: None,
        told: None,
        hook_ms: None,
        agents: vec![],
        locks: vec![],
        permissions: vec![],
        taken_ms: None,
    }
}

fn query(root: &Path, args: &[&str], first: Vec<SessionInfo>, second: Vec<SessionInfo>) -> Output {
    let listener = UnixListener::bind(root.join("daemon.sock")).unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert!(matches!(
            wire::read(&mut socket),
            Ok(Some(Request::Hello { .. }))
        ));
        wire::write(
            &mut socket,
            &Notice::Hello {
                version: wire::VERSION,
                build: "test".into(),
            },
        )
        .unwrap();
        for list in [first, second] {
            match wire::read(&mut socket).unwrap() {
                Some(Request::List) => wire::write(&mut socket, &Notice::Sessions(list)).unwrap(),
                None => break,
                other => panic!("unexpected request {other:?}"),
            }
        }
    });
    let out = cli(root).args(args).output().unwrap();
    server.join().unwrap();
    std::fs::remove_file(root.join("daemon.sock")).unwrap();
    out
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn lists_only_the_sessions_tcp_listeners_and_rechecks_ownership() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let _unrelated = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut shell = isolated(root, "sh")
        .args(["-c", r#""$0" --exact listener_child --nocapture || exit 1; : > stopped; read -r line; exit 0"#])
        .arg(std::env::current_exe().unwrap())
        .env("SLC_PORTS_FIXTURE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let port = loop {
        if let Some(port) = std::fs::read_to_string(root.join("port"))
            .ok()
            .and_then(|p| p.parse::<u16>().ok())
        {
            break port;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    };
    let session = entry(42, "dev", Some(shell.id()));
    let mut ended = entry(45, "ended", Some(shell.id()));
    ended.ended = Some(wire::Exit { code: Some(0) });
    let rows = vec![
        session,
        entry(43, "other", Some(std::process::id())),
        entry(44, "missing", None),
        ended,
    ];
    let out = query(root, &["--json"], rows.clone(), rows.clone());
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        serde_json::json!([
            {"id":42,"name":"dev","ports":[port]},
            {"id":43,"name":"other","ports":null},
            {"id":44,"name":"missing","ports":null}
        ])
    );
    let out = query(root, &["dev"], rows.clone(), rows.clone());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("42  dev  TCP {port}\n")
    );
    let out = query(root, &["42"], rows.clone(), vec![entry(42, "dev", None)]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(
        !query(root, &["ended"], rows.clone(), vec![])
            .status
            .success()
    );
    shell.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !root.join("stopped").is_file() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(10));
    }
    let out = query(root, &["--json", "#42"], rows.clone(), rows.clone());
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap(),
        serde_json::json!([{"id":42, "name":"dev", "ports":[]}])
    );
    assert!(shell.wait().unwrap().success());
    let out = query(root, &["42"], rows, vec![]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "42  dev  TCP unavailable\n"
    );
}
