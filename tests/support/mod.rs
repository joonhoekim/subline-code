//! Commands against a private daemon and store. Each test file uses a part.
#![allow(dead_code)]
use std::{
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{
    self as wire, Act, Activity, Decision, Notice, Permission, Request, SessionInfo, Teller, Told,
};

pub struct Daemon(pub Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn isolated(root: &Path, program: &str) -> Command {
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
pub fn cli(root: &Path, args: &[&str]) -> Output {
    isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .args(args)
        .output()
        .unwrap()
}
pub fn ok(root: &Path, args: &[&str]) -> String {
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
#[track_caller]
pub fn until(mut test: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !test() {
        assert!(Instant::now() < end, "timed out waiting for worker");
        thread::sleep(Duration::from_millis(80));
    }
}

/// A private daemon, ready to answer.
pub fn daemon(root: &Path) -> Daemon {
    let daemon = Daemon(isolated(root, "subline-terminald").spawn().unwrap());
    await_daemon(root);
    daemon
}

/// Until the daemon of `root` answers. Its socket is there before it listens,
/// and a client that connects then is refused.
pub fn await_daemon(root: &Path) {
    until(|| {
        wire::Stream::connect(root.join("daemon.sock")).is_ok_and(|mut s| {
            let version = wire::VERSION;
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let hello = wire::write(&mut s, &Request::Hello { version });
            hello.is_ok() && matches!(wire::read(&mut s), Ok(Some(Notice::Hello { .. })))
        })
    });
}

pub fn connect(root: &Path) -> wire::Stream {
    let mut socket = wire::Stream::connect(root.join("daemon.sock")).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let version = wire::VERSION;
    wire::write(&mut socket, &Request::Hello { version }).unwrap();
    assert!(matches!(
        wire::read(&mut socket).unwrap(),
        Some(Notice::Hello { .. })
    ));
    socket
}

pub fn sessions(root: &Path) -> Vec<SessionInfo> {
    let mut socket = connect(root);
    wire::write(&mut socket, &Request::List).unwrap();
    match wire::read(&mut socket).unwrap() {
        Some(Notice::Sessions(list)) => list,
        other => panic!("expected sessions, got {other:?}"),
    }
}

pub fn session(root: &Path, name: &str) -> SessionInfo {
    let mut found = None;
    until(|| {
        found = sessions(root)
            .into_iter()
            .find(|s| s.name == name && s.ended.is_none());
        found.is_some()
    });
    found.unwrap()
}

/// The members of an object are the promised ones, and the document has them.
#[track_caller]
pub fn members(value: &serde_json::Value, promised: &str) {
    let found: std::collections::BTreeSet<_> = value.as_object().unwrap().keys().cloned().collect();
    let promised: std::collections::BTreeSet<_> =
        promised.split_whitespace().map(str::to_owned).collect();
    assert_eq!(found, promised);
    let document = include_str!("../../docs/orchestration.md");
    for name in promised {
        assert!(document.contains(&format!("`{name}`")), "{name}");
    }
}

/// What an agent's hook tells about its session.
pub fn tell(root: &Path, name: &str, state: Activity) {
    told(root, name, state, Told::status(None));
}

/// The hook of an agent that took a prompt.
pub fn tell_taken(root: &Path, name: &str, state: Activity) {
    let taken = true;
    told(
        root,
        name,
        state,
        Told {
            taken,
            ..Told::status(None)
        },
    );
}

/// The same with the work that the agent left running.
pub fn tell_with(root: &Path, name: &str, state: Activity, background: Option<&str>) {
    let background = background.map(str::to_owned);
    told(
        root,
        name,
        state,
        Told {
            background,
            ..Told::status(None)
        },
    );
}

/// The conversation an agent's hook tells of.
pub fn tell_agent(root: &Path, name: &str, state: Activity, record: &Path, resume: &str) {
    let agent = Some((Some(record.to_str().unwrap().into()), Some(resume.into())));
    told(
        root,
        name,
        state,
        Told {
            agent,
            ..Told::status(None)
        },
    );
}

fn told(root: &Path, name: &str, state: Activity, more: Told) {
    let id = session(root, name).id;
    let mut socket = connect(root);
    let told = Told {
        by: Teller::Hook,
        status: Told::status(Some((state, String::new()))).status,
        ..more
    };
    wire::write(&mut socket, &Request::numbered(id, Act::SetStatus(told))).unwrap();
    wire::write(&mut socket, &Request::List).unwrap();
    assert!(matches!(
        wire::read(&mut socket).unwrap(),
        Some(Notice::Sessions(_))
    ));
}

/// A session running `command`, as a person or an agent would have opened it.
pub fn shell(root: &Path, name: &str, command: &[&str]) {
    let mut socket = connect(root);
    let mut vars: Vec<Vec<u8>> = isolated(root, "true")
        .get_envs()
        .filter_map(|(k, v)| {
            let v = v?;
            Some([k.as_encoded_bytes(), b"=", v.as_encoded_bytes()].concat())
        })
        .collect();
    vars.push(format!("PATH={}", std::env::var("PATH").unwrap()).into_bytes());
    wire::write(&mut socket, &Request::Environment(vars)).unwrap();
    wire::write(
        &mut socket,
        &Request::Make {
            name: Some(name.into()),
            size: wire::Size {
                cols: 80,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            },
            cwd: Some(root.to_owned()),
            command: command.iter().map(|s| s.to_string()).collect(),
        },
    )
    .unwrap();
    assert!(matches!(
        wire::read(&mut socket).unwrap(),
        Some(Notice::Made { .. })
    ));
}

/// Something like an agent at its prompt. It takes pasted text, shows it, and
/// writes what Enter sends to the file `typed-NAME`. It ends with the file
/// `done-NAME`. Escape alone adds a line to `stopped-NAME`. A `deaf` one shows
/// nothing of what it gets.
pub fn agent(name: &str, deaf: bool) -> String {
    let echo = if deaf { ":" } else { "printf '%s' \"$key\"" };
    format!(
        "stty raw -echo; printf '\\033[?2004h> '; touch up-{name}
cr=$(printf '\\r'); clear=$(printf '\\025'); del=$(printf '\\177'); esc=$(printf '\\033'); text=
while [ ! -e done-{name} ]; do
  key=$(dd bs=512 count=1 2>/dev/null)
  case $key in
    \"$cr\") printf '%s\\n' \"$text\" >> typed-{name}; text=; printf '\\r\\n> ' ;;
    \"$clear\") text=; printf '\\r\\033[K> '; touch cleared-{name} ;;
    \"$esc\") echo stopped >> stopped-{name} ;;
    \"$del\"*) printf '%s' \"$key\" | wc -c > erased-{name} ;;
    *) text=$text$key; {echo} ;;
  esac
done"
    )
}

pub fn typed(root: &Path, name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(root.join(format!("typed-{name}"))).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

/// Keys of a person at a window that shows the session.
pub fn person(root: &Path, name: &str) -> wire::Stream {
    let mut socket = connect(root);
    let size = wire::Size {
        cols: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    let name = name.to_owned();
    wire::write(&mut socket, &Request::Attach { name, size }).unwrap();
    socket
}

/// Replace the daemon's program while its sessions go on.
pub fn hot_restart(root: &Path) {
    let mut socket = connect(root);
    let path = std::env::var_os("PATH").unwrap();
    let mut dirs = std::env::split_paths(&path);
    let program = dirs.find_map(|dir| {
        let file = dir.join("subline-terminald");
        file.is_file().then_some(file)
    });
    // The daemon refuses to become the file it already runs.
    let newer = root.join("newer-terminald");
    // By another process. A program that a test starts meanwhile would inherit
    // the open file, and a file open for writing cannot run.
    let mut cp = Command::new("cp");
    assert!(
        cp.arg(program.unwrap())
            .arg(&newer)
            .status()
            .unwrap()
            .success()
    );
    let program = newer;
    wire::write(&mut socket, &Request::HotRestart { program }).unwrap();
    // The connection ends with the old program.
    while let Ok(Some(notice)) = wire::read::<Notice>(&mut socket) {
        assert!(!matches!(notice, Notice::Error(_)), "{notice:?}");
    }
    await_daemon(root);
}

/// What an agent's hook does: it holds a request until somebody answers.
pub fn hold(root: &Path, name: &str, change: impl FnOnce(&mut Permission)) -> wire::Stream {
    hold_again(root, name, None, change)
}

/// The same after a hot restart, with the number the request had.
pub fn hold_again(
    root: &Path,
    name: &str,
    again: Option<u64>,
    change: impl FnOnce(&mut Permission),
) -> wire::Stream {
    let mut asked = Permission {
        session: session(root, name).id,
        agent: "claude".into(),
        tool: "Bash".into(),
        input: r#"{"command":"make clean\nmake \u202ehsup"}"#.into(),
        always: vec!["Always allow make".into()],
        questions: vec![],
        cwd: Some("/work/one".into()),
    };
    change(&mut asked);
    let mut socket = connect(root);
    let request = Request::Permission {
        asked,
        // The daemon holds one for less than this. The time since is lost.
        for_ms: 570_000 - if again.is_some() { 40 } else { 0 },
        again,
    };
    wire::write(&mut socket, &request).unwrap();
    socket
}

#[track_caller]
pub fn decided(socket: &mut wire::Stream) -> Decision {
    loop {
        match wire::read(socket).unwrap().unwrap() {
            Notice::Decided(decision) => return decision.unwrap(),
            Notice::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
}
