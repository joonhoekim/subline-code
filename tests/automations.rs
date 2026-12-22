//! Automations from the command line, with private folders and, where a run
//! starts, a private daemon.
use serde_json::Value;
use std::{
    fs,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subline_terminal_proto::{
    self as wire, Act, Activity, Notice, Request, SessionId, SessionInfo, Size, Teller, Told,
};

struct Desk {
    base: PathBuf,
    daemon: Option<Child>,
    /// A daemon that a tick started.
    pid: Option<String>,
    _temp: tempfile::TempDir,
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

impl Drop for Desk {
    fn drop(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
        if let Some(pid) = &self.pid {
            let _ = Command::new("kill").arg(pid).status();
        }
    }
}

fn until(what: &str, mut test: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !test() {
        assert!(Instant::now() < end, "timed out: {what}");
        thread::sleep(Duration::from_millis(30));
    }
}

impl Desk {
    fn with_daemon() -> Self {
        let mut desk = Self::new();
        desk.daemon = Some(desk.command("subline-terminald").spawn().unwrap());
        until("daemon", || desk.base.join("daemon.sock").exists());
        desk
    }

    /// A daemon that only sends messages, and writes them to the file returned.
    fn takes_messages(&self) -> PathBuf {
        let listener = UnixListener::bind(self.base.join("daemon.sock")).unwrap();
        let path = self.base.join("pushed");
        let file = path.clone();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                while let Ok(Some(request)) = wire::read(&mut stream) {
                    let answer = match request {
                        Request::Hello { version } => Notice::Hello {
                            version,
                            build: String::new(),
                        },
                        Request::Push { title, text, .. } => {
                            let before = read(&file);
                            fs::write(&file, format!("{before}{title}|{text}|")).unwrap();
                            Notice::Pushed(wire::Pushed::Sent)
                        }
                        _ => Notice::Error("no sessions here".into()),
                    };
                    if wire::write(&mut stream, &answer).is_err() {
                        break;
                    }
                }
            }
        });
        path
    }

    fn socket(&self) -> wire::Stream {
        let mut socket = wire::Stream::connect(self.base.join("daemon.sock")).unwrap();
        let limit = Some(Duration::from_secs(5));
        socket.set_read_timeout(limit).unwrap();
        let version = wire::VERSION;
        wire::write(&mut socket, &Request::Hello { version }).unwrap();
        let hello = wire::read(&mut socket).unwrap();
        assert!(matches!(hello, Some(Notice::Hello { .. })));
        socket
    }

    fn sessions(&self) -> Vec<SessionInfo> {
        let mut socket = self.socket();
        wire::write(&mut socket, &Request::List).unwrap();
        let Some(Notice::Sessions(rows)) = wire::read(&mut socket).unwrap() else {
            panic!("expected sessions")
        };
        rows.into_iter().filter(|s| s.ended.is_none()).collect()
    }

    /// Make a run of `name` due since `minutes`.
    fn due(&self, name: &str, minutes: i64) {
        let path = self
            .base
            .join("state/automations")
            .join(name)
            .join("schedule.json");
        let mut marks: Value = serde_json::from_str(&read(&path)).unwrap();
        let every = self.json(&["show", name])["schedule"].clone();
        assert_eq!(every, "every 1h");
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        let set = now.as_secs() as i64 - (60 + minutes) * 60;
        marks["since"] = set.into();
        marks["done"] = set.into();
        fs::write(&path, marks.to_string()).unwrap();
    }

    /// What an agent's hook tells the terminal.
    fn tell(&self, session: u64, state: Activity) {
        let mut socket = self.socket();
        let told = Told {
            status: Some((state, String::new())),
            by: Teller::Hook,
            taken: false,
            dir: None,
            agent: Some((None, Some("claude --resume abc-123".into()))),
            background: None,
        };
        let request = Request::numbered(SessionId(session), Act::SetStatus(told));
        wire::write(&mut socket, &request).unwrap();
        wire::write(&mut socket, &Request::List).unwrap();
        let answer = wire::read(&mut socket).unwrap();
        assert!(matches!(answer, Some(Notice::Sessions(_))), "{answer:?}");
    }

    fn last(&self, name: &str) -> Value {
        self.json(&["runs", name])[0].clone()
    }

    fn ends(&self, name: &str, result: &str) -> Value {
        until(result, || self.last(name)["end"].is_string());
        let run = self.last(name);
        assert_eq!(run["result"], result, "{run}");
        run
    }
    /// A repository `repo` with one commit, and a folder `bin` of stand-ins
    /// that comes first on PATH.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let desk = Self {
            base: temp.path().canonicalize().unwrap(),
            daemon: None,
            pid: None,
            _temp: temp,
        };
        fs::create_dir(desk.base.join("bin")).unwrap();
        // Never the real one, which could send a message to the user.
        desk.program("subline-terminal", "exit 1");
        desk.program("claude", "exit 0");
        desk.git(&["init", "-q", "-b", "main", "repo"]);
        let commit = [
            "commit",
            "-q",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            "first",
        ];
        desk.git(&[&["-C", "repo"][..], &commit].concat());
        desk
    }

    fn program(&self, name: &str, script: &str) {
        let path = self.base.join("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(program);
        for (k, _) in std::env::vars_os() {
            let name = k.as_encoded_bytes();
            if name.starts_with(b"SUBLINE_") || name.starts_with(b"SLC_") {
                cmd.env_remove(k);
            }
        }
        let mut path = vec![self.base.join("bin")];
        path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        cmd.current_dir(&self.base)
            .env("PATH", std::env::join_paths(path).unwrap())
            .env("SUBLINE_CODE_STATE_DIR", self.base.join("state"))
            .env("SUBLINE_TERMINAL_SOCKET", self.base.join("daemon.sock"))
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("XDG_STATE_HOME", self.base.join("xdg"))
            .env("HOME", &self.base)
            .env("SHELL", "/bin/sh")
            .env("TZ", "Europe/Berlin")
            .stdin(Stdio::null());
        cmd
    }

    fn git(&self, args: &[&str]) {
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.org"];
        let status = self.command("git").args(identity).args(args).status();
        assert!(status.unwrap().success(), "{args:?}");
    }

    fn auto(&self, args: &[&str]) -> Output {
        let mut cmd = self.command(env!("CARGO_BIN_EXE_subline-code"));
        cmd.arg("auto").args(args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.auto(args);
        assert!(output.status.success(), "{args:?} {}", errors(&output));
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        // Before a program's own arguments.
        let (first, rest) = args.split_at(args.len().min(2));
        serde_json::from_str(&self.ok(&[first, &["--json"], rest].concat())).unwrap()
    }

    fn refused(&self, args: &[&str]) -> String {
        let output = self.auto(args);
        assert!(!output.status.success(), "{args:?}");
        errors(&output)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.base
            .join("config/slc/automations")
            .join(format!("{name}.toml"))
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn definitions_are_added_changed_and_removed_by_command() {
    let desk = Desk::new();
    assert_eq!(desk.json(&["list"]), serde_json::json!([]));
    fs::create_dir(desk.base.join("repo/src")).unwrap();
    fs::write(desk.base.join("prompt"), "Read the log.\nFix it.\n").unwrap();
    let added = desk.json(&[
        "add",
        "night",
        "--cron",
        "30 2 * * *",
        "--timezone",
        "Asia/Seoul",
        "--folder",
        "repo/src",
        "--agent",
        "claude",
        "--prompt-file",
        "prompt",
    ]);
    // Shown on the clock of the computer, here an hour or two from UTC.
    let next = added["next_run"].as_str().unwrap();
    assert!(
        next.ends_with("+01:00") || next.ends_with("+02:00"),
        "{next}"
    );
    assert!(next.contains("T18:30") || next.contains("T19:30"), "{next}");
    assert_eq!(added["folder"], desk.base.join("repo").to_str().unwrap());
    assert_eq!(added["prompt"], "Read the log.\nFix it.\n");
    let mode = desk.file("night").metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(read(&desk.file("night")).contains("\nFix it."));

    let again = [
        "add", "night", "--every", "1h", "--folder", "repo", "--", "make",
    ];
    assert!(desk.refused(&again).contains("exists"));
    desk.ok(&[
        "add",
        "build",
        "--every",
        "6h",
        "--folder",
        "repo",
        "--disabled",
        "--",
        "make",
        "-k",
    ]);
    let list = desk.json(&["list"]);
    assert_eq!(list[0]["command"], serde_json::json!(["make", "-k"]));
    assert_eq!(
        (&list[0]["enabled"], &list[0]["next_run"]),
        (&false.into(), &Value::Null)
    );
    desk.ok(&["enable", "build"]);
    assert!(desk.json(&["show", "build"])["next_run"].is_string());

    let edited = desk.json(&[
        "edit",
        "night",
        "--every",
        "30m",
        "--new-worktree",
        "--late",
        "3h",
        "--overlap",
        "parallel",
        "--max-parallel",
        "2",
    ]);
    assert_eq!(edited["max_parallel"], 2);
    assert_eq!(edited["schedule"], "every 30m");
    assert_eq!(
        (&edited["worktree"], &edited["late_minutes"]),
        (&"new".into(), &180.into())
    );
    let changed = desk.json(&["edit", "night", "--", "echo", "hi"]);
    assert_eq!(
        (&changed["agent"], &changed["prompt"]),
        (&Value::Null, &"".into())
    );
    assert!(desk.ok(&["show", "night"]).contains("echo hi"));

    fs::write(desk.file("night"), "folder = 3").unwrap();
    assert!(
        desk.json(&["list"])[1]["problem"]
            .as_str()
            .unwrap()
            .contains("folder")
    );
    assert!(desk.refused(&["show", "night"]).contains("folder"));
    desk.ok(&["remove", "night"]);
    desk.ok(&["remove", "build"]);
    assert!(!desk.file("night").exists());
    assert!(!desk.base.join("state/automations/build").exists());
}

#[test]
fn a_definition_that_could_never_work_is_refused() {
    let desk = Desk::new();
    fs::create_dir(desk.base.join("plain")).unwrap();
    let add = |args: &[&str]| desk.refused(&[&["add", "x", "--folder", "repo"], args].concat());
    assert!(add(&["--every", "1h"]).contains("agent or command"));
    assert!(add(&["--", "make"]).contains("schedule"));
    assert!(
        add(&["--every", "1h", "--at", "2030-01-01 09:00", "--", "make"]).contains("one schedule")
    );
    assert!(add(&["--at", "2020-01-01 09:00", "--", "make"]).contains("no time left"));
    assert!(add(&["--cron", "0 0 31 2 *", "--", "make"]).contains("no time left"));
    assert!(add(&["--cron", "0 25 * * *", "--", "make"]).contains("hour"));
    assert!(add(&["--every", "1h", "--agent", "nobody"]).contains("nobody"));
    assert!(add(&["--every", "1h", "--prompt", "x", "--", "make"]).contains("--agent"));
    assert!(
        add(&[
            "--every",
            "1h",
            "--new-worktree",
            "--folder",
            "plain",
            "--",
            "make"
        ])
        .contains("Git repository")
    );
    assert!(add(&["--every", "1h", "--folder", "missing", "--", "make"]).contains("missing"));
    assert!(
        desk.refused(&["add", "a/b", "--every", "1h", "--", "make"])
            .contains("name")
    );
    assert!(desk.refused(&["show", "x"]).contains("No automation"));
    assert_eq!(desk.json(&["list"]), serde_json::json!([]));
}

/// A run that was claimed, with its program and its limit in seconds.
fn claimed(desk: &Desk, command: &[&str], setup: Option<&str>, seconds: u64) -> PathBuf {
    let dir = desk.base.join("state/automations/x");
    if !dir.exists() {
        desk.ok(&[
            "add", "x", "--every", "9h", "--folder", "repo", "--", "true",
        ]);
    }
    let write = |file: &str, value: Value| {
        fs::write(dir.join(file), value.to_string()).unwrap();
        fs::set_permissions(dir.join(file), fs::Permissions::from_mode(0o600)).unwrap();
    };
    let run = serde_json::json!({"id": 1, "outcome": "starting", "start": 1, "launched": 1});
    write("runs.json", serde_json::json!({"last": 1, "runs": [run]}));
    let work = serde_json::json!({
        "command": command, "setup": setup, "seconds": seconds, "agent": false
    });
    write("run-1.json", work);
    dir
}

#[test]
fn a_run_is_ended_at_its_limit_and_a_failure_is_pushed_without_output() {
    let desk = Desk::new();
    let pushed = desk.takes_messages();
    let supervise = |command: &[&str], setup, seconds| {
        claimed(&desk, command, setup, seconds);
        let mut cmd = desk.command(env!("CARGO_BIN_EXE_subline-code"));
        let output = cmd.args(["__auto", "x", "1"]).output().unwrap();
        assert!(output.status.success(), "{}", errors(&output));
        desk.last("x")
    };
    let start = Instant::now();
    // The shell ignores the first request, and so does what it started.
    let run = supervise(&["sleep", "60"], None, 1);
    assert_eq!(run["result"], "timed-out");
    assert!(start.elapsed() < Duration::from_secs(20));
    assert_eq!(read(&pushed), "x|Run 1 timed out. See slc auto runs x|");
    let run = supervise(&["sh", "-c", "echo secret; exit 3"], None, 60);
    assert_eq!(
        (&run["result"], &run["exit_code"]),
        (&"failed".into(), &3.into())
    );
    assert!(read(&pushed).contains("Run 1 failed") && !read(&pushed).contains("secret"));
    let run = supervise(&["touch", "ran"], Some("exit 4"), 60);
    assert_eq!(run["note"], "Setup: Ended with exit code 4");
    assert!(!desk.base.join("ran").exists());
    let run = supervise(&["no-such-program"], None, 60);
    assert!(run["note"].as_str().unwrap().contains("no-such-program"));

    let before = read(&pushed);
    assert_eq!(
        supervise(&["true"], Some("true"), 60)["result"],
        "succeeded"
    );
    assert_eq!(read(&pushed), before);
    assert_eq!(desk.json(&["show", "x"])["last_run"]["result"], "succeeded");
}

#[test]
fn a_damaged_list_of_runs_is_reported_with_its_file() {
    let desk = Desk::new();
    for name in ["x", "y"] {
        desk.ok(&[
            "add", name, "--every", "9h", "--folder", "repo", "--", "true",
        ]);
    }
    let file = desk.base.join("state/automations/x/runs.json");
    fs::write(&file, "{").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let path = file.to_str().unwrap();
    assert!(desk.ok(&["list"]).contains(path));
    assert!(desk.ok(&["show", "x"]).contains(path));
    assert!(desk.refused(&["runs", "x"]).contains(path));
    for rows in [desk.json(&["list"]), desk.json(&["runs"])] {
        assert!(rows[0]["problem"].as_str().unwrap().contains(path));
    }
    assert!(errors(&desk.auto(&["runs"])).contains(path));
    assert!(desk.refused(&["run", "x"]).contains(path));
}

#[test]
fn a_run_that_cannot_start_says_why_and_records_need_a_decision_to_go() {
    let desk = Desk::new();
    desk.ok(&[
        "add", "x", "--every", "9h", "--folder", "repo", "--", "true",
    ]);
    let error = desk.refused(&["run", "x"]);
    assert!(
        error.contains("Run 1 failed. Could not start a session"),
        "{error}"
    );
    let run = desk.last("x");
    assert_eq!(
        (&run["result"], &run["session"]),
        (&"failed".into(), &Value::Null)
    );
    assert!(desk.refused(&["stop", "x"]).contains("No run"));
    assert!(desk.refused(&["logs", "x", "7"]).contains("No run 7"));
    assert!(desk.refused(&["remove", "x"]).contains("--delete-runs"));
    desk.ok(&["remove", "x", "--delete-runs"]);
    assert_eq!(desk.json(&["list"]), serde_json::json!([]));
}

#[test]
#[ignore = "needs a matching subline-terminald on PATH"]
fn a_program_runs_in_a_session_and_its_output_is_kept() {
    let desk = Desk::with_daemon();
    let script = "seq 300; test -t 1 && echo terminal; read line; echo \"got $line\"; exit 2";
    desk.ok(&[
        "add", "job", "--every", "9h", "--folder", "repo", "--", "sh", "-c", script,
    ]);
    let run = desk.json(&["run", "job"]);
    let id = run["session"].as_u64().unwrap();
    until("output", || desk.ok(&["logs", "job"]).contains("terminal"));
    let sessions = desk.sessions();
    assert_eq!((sessions[0].id.0, sessions[0].name.as_str()), (id, "job-1"));
    // Its own program is in front, so that lists show it.
    assert_eq!(desk.last("job")["result"], "running");
    assert_eq!(
        sessions[0].program.as_deref().map(|p| p.ends_with("slc")),
        Some(false)
    );
    assert!(desk.refused(&["run", "job"]).contains("still going"));
    assert!(
        desk.refused(&["remove", "job", "--delete-runs"])
            .contains("still has a session")
    );
    let send = Act::Send {
        bytes: b"word\r".to_vec(),
        from: None,
    };
    wire::write(&mut desk.socket(), &Request::numbered(SessionId(id), send)).unwrap();
    let run = desk.ends("job", "failed");
    assert_eq!(run["exit_code"], 2);
    let log = desk.ok(&["logs", "job"]);
    assert!(
        log.starts_with("1\n2\n") && log.trim_end().ends_with("got word"),
        "{log}"
    );
    until("session ends", || desk.sessions().is_empty());
    assert_eq!(desk.last("job")["session"], Value::Null);

    desk.ok(&["edit", "job", "--overlap", "replace", "--", "sleep", "600"]);
    desk.ok(&["run", "job"]);
    desk.ok(&["run", "job"]);
    let runs = desk.json(&["runs", "job"]);
    assert_eq!(
        (&runs[0]["run"], &runs[1]["result"]),
        (&3.into(), &"stopped".into())
    );
    desk.ok(&["stop", "job"]);
    assert_eq!(desk.last("job")["result"], "stopped");

    // The session closed by the user, and a computer that stops.
    desk.ok(&["run", "job"]);
    until("running", || desk.last("job")["result"] == "running");
    let id = desk.last("job")["session"].as_u64().unwrap();
    wire::write(
        &mut desk.socket(),
        &Request::numbered(SessionId(id), Act::Kill),
    )
    .unwrap();
    let run = desk.ends("job", "stopped");
    assert!(run["note"].as_str().unwrap().contains("closed"), "{run}");
    desk.ok(&["run", "job"]);
    until("running", || desk.last("job")["result"] == "running");
    let pid = desk.sessions()[0].pid.unwrap().to_string();
    assert!(
        Command::new("kill")
            .args(["-9", &pid])
            .status()
            .unwrap()
            .success()
    );
    until("interrupted", || {
        desk.last("job")["result"] == "interrupted"
    });
}

#[test]
#[ignore = "needs a matching subline-terminald on PATH"]
fn an_agents_turn_ends_the_run_and_its_unused_session_goes_with_the_next() {
    let desk = Desk::with_daemon();
    // The prompt is the last argument, after `--`.
    desk.program(
        "claude",
        "for last; do :; done; echo \"asked: $last\"; exec sleep 600",
    );
    desk.ok(&[
        "add",
        "night",
        "--every",
        "9h",
        "--folder",
        "repo",
        "--new-worktree",
        "--agent",
        "claude",
        "--prompt",
        "look around",
    ]);
    let start = |state| {
        let run = desk.json(&["run", "night"]);
        let id = run["session"].as_u64().unwrap();
        until("prompt", || {
            desk.ok(&["logs", "night"]).contains("asked: look around")
        });
        desk.tell(id, Activity::Busy);
        assert_eq!(desk.last("night")["result"], "running");
        desk.tell(id, state);
        id
    };
    let first = start(Activity::Done);
    let run = desk.ends("night", "succeeded");
    assert_eq!(run["conversation"], "abc-123");
    assert_eq!(run["resume"], "claude --resume abc-123");
    // The session is there to be read.
    assert_eq!(run["session"], first);
    let one = PathBuf::from(run["folder"].as_str().unwrap());
    assert!(one.join(".git").exists() && one != desk.base.join("repo"));
    let second = start(Activity::Error);
    let run = desk.ends("night", "failed");
    let two = PathBuf::from(run["folder"].as_str().unwrap());
    let ids = || -> Vec<_> { desk.sessions().iter().map(|s| s.id.0).collect() };
    assert_eq!(ids(), [second]);
    assert!(!one.exists(), "an empty worktree goes");
    fs::write(two.join("work"), "x").unwrap();
    // Someone looks at the second one, which then stays.
    let size = Size {
        cols: 80,
        rows: 24,
        cell_width: 8,
        cell_height: 16,
    };
    let name = "night-2".into();
    let mut window = desk.socket();
    wire::write(&mut window, &Request::Attach { name, size }).unwrap();
    until("attached", || desk.sessions()[0].attached == 1);
    drop(window);
    until("detached", || desk.sessions()[0].attached == 0);
    let third = start(Activity::Done);
    desk.ends("night", "succeeded");
    assert_eq!(ids(), [second, third]);
    desk.ok(&["stop", "night", "2"]);
    desk.ok(&["stop", "night"]);
    desk.ok(&["edit", "night", "--same-folder", "--", "true"]);
    desk.ok(&["run", "night"]);
    desk.ends("night", "succeeded");
    assert!(two.join("work").exists(), "a changed worktree stays");
}

#[test]
fn a_tick_starts_what_is_due_and_tells_of_a_failure() {
    let desk = Desk::new();
    let pushed = desk.takes_messages();
    desk.ok(&[
        "add",
        "x",
        "--every",
        "1h",
        "--folder",
        "repo",
        "--late",
        "10m",
        "--check",
        "test -e go",
        "--",
        "true",
    ]);
    desk.ok(&["tick"]);
    assert_eq!(desk.json(&["runs", "x"]), serde_json::json!([]));
    desk.due("x", 5);
    desk.ok(&["tick"]);
    assert_eq!(desk.last("x")["result"], "not-needed");
    fs::write(desk.base.join("repo/go"), "").unwrap();
    // Another time than before, because one time never starts two runs.
    desk.due("x", 3);
    // The daemon of this test starts no session.
    assert!(errors(&desk.auto(&["tick"])).contains("run 2 of x failed"));
    assert_eq!(desk.last("x")["result"], "failed");
    assert_eq!(read(&pushed), "x|Run 2 failed. See slc auto runs x|");
    desk.due("x", 20);
    desk.ok(&["tick"]);
    let run = desk.last("x");
    assert_eq!((&run["run"], &run["result"]), (&3.into(), &"missed".into()));
    // A run that was going when the computer stopped.
    let path = desk.base.join("state/automations/x/runs.json");
    let mut runs: Value = serde_json::from_str(&read(&path)).unwrap();
    runs["runs"][2]["outcome"] = "running".into();
    fs::write(&path, runs.to_string()).unwrap();
    desk.ok(&["tick"]);
    assert_eq!(desk.last("x")["result"], "interrupted");
    // The user knows since run 2 that it fails.
    assert_eq!(read(&pushed).matches("x|Run").count(), 1);
    // After a success that is news again, and told once.
    let mut runs: Value = serde_json::from_str(&read(&path)).unwrap();
    runs["runs"][1]["outcome"] = "succeeded".into();
    runs["runs"][2]["outcome"] = "running".into();
    runs["runs"][2]["told"] = false.into();
    fs::write(&path, runs.to_string()).unwrap();
    desk.ok(&["tick"]);
    desk.ok(&["tick"]);
    assert_eq!(read(&pushed).matches("Run 3 interrupted").count(), 1);
    desk.ok(&["disable", "x"]);
    desk.due("x", 5);
    desk.ok(&["tick"]);
    assert_eq!(desk.last("x")["run"], 3);
}

#[test]
fn a_run_that_is_over_does_not_start_again_in_its_session() {
    let desk = Desk::new();
    claimed(&desk, &["sh", "-c", "echo x >> ran"], None, 60);
    let again = || {
        let mut cmd = desk.command(env!("CARGO_BIN_EXE_subline-code"));
        cmd.args(["__auto", "x", "1"]).output().unwrap()
    };
    assert!(again().status.success());
    let run = desk.last("x");
    assert_eq!(run["result"], "succeeded");
    let output = again();
    assert!(errors(&output).contains("Run 1 of x is over"));
    assert!(!output.status.success());
    assert_eq!(desk.last("x"), run);
    assert_eq!(read(&desk.base.join("ran")), "x\n");
}

#[test]
fn a_run_can_be_stopped_while_it_is_prepared() {
    let desk = Desk::new();
    let check = "touch checking; while [ ! -e go ]; do sleep 0.05; done";
    desk.ok(&[
        "add", "x", "--every", "1h", "--folder", "repo", "--check", check, "--", "true",
    ]);
    desk.due("x", 5);
    let mut cmd = desk.command(env!("CARGO_BIN_EXE_subline-code"));
    let mut tick = cmd
        .args(["auto", "tick"])
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until("the check", || desk.base.join("repo/checking").exists());
    desk.ok(&["stop", "x"]);
    assert_eq!(desk.last("x")["result"], "stopped");
    fs::write(desk.base.join("repo/go"), "").unwrap();
    assert!(tick.wait().unwrap().success());
    assert_eq!(desk.last("x")["result"], "stopped");
}

#[test]
fn serve_runs_alone_and_ends_on_a_signal() {
    let desk = Desk::new();
    desk.ok(&[
        "add", "x", "--every", "1h", "--folder", "repo", "--", "true",
    ]);
    desk.due("x", 5);
    let on = |desk: &Desk| desk.json(&["service", "status"])["serve"].clone();
    assert_eq!(on(&desk), false);
    assert!(errors(&desk.auto(&["list"])).contains("slc auto service install"));
    let mut cmd = desk.command(env!("CARGO_BIN_EXE_subline-code"));
    let mut serve = cmd
        .args(["auto", "serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    until("a run", || {
        desk.json(&["runs", "x"])[0]["result"] == "failed"
    });
    assert_eq!(on(&desk), true);
    assert_eq!(errors(&desk.auto(&["list"])), "");
    assert!(desk.refused(&["serve"]).contains("already running"));
    let pid = serve.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    assert!(serve.wait().unwrap().success());
    assert_eq!(on(&desk), false);
}

/// The real check of the files, which loads no unit. It wants to know the
/// units that systemd itself has, which NixOS keeps elsewhere.
#[cfg(target_os = "linux")]
fn verify(desk: &Desk, units: &Path) {
    let path = std::env::var_os("PATH").unwrap();
    let tool = std::env::split_paths(&path).map(|dir| dir.join("systemd-analyze"));
    let Some(tool) = tool.filter_map(|t| t.canonicalize().ok()).next() else {
        eprintln!("systemd-analyze is not here");
        return;
    };
    let root = tool.ancestors().nth(2).unwrap();
    let own = ["lib/systemd/user", "example/systemd/user"].map(|dir| root.join(dir));
    let Some(own) = own.iter().find(|dir| dir.join("basic.target").exists()) else {
        eprintln!("the units of systemd are not beside {}", tool.display());
        return;
    };
    let output = desk
        .command(tool)
        .env(
            "SYSTEMD_UNIT_PATH",
            format!("{}:{}", units.display(), own.display()),
        )
        .args(["--user", "--man=no", "verify"])
        .args([units.join("slc-auto.service"), units.join("slc-auto.timer")])
        .output()
        .unwrap();
    // It reports an unknown key without failing.
    let text = errors(&output);
    assert!(
        output.status.success() && !text.contains("slc-auto"),
        "{text}"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn the_timer_is_shown_first_installed_on_request_and_removed_completely() {
    let desk = Desk::new();
    let units = desk.base.join("config/systemd/user");
    let wants = units.join("timers.target.wants");
    // Never the real one.
    desk.program(
        "systemctl",
        &format!(
            "echo \"$*\" >> '{base}/calls'\n\
             [ -e '{base}/broken' ] && echo no bus >&2 && exit 1\n\
             case \"$2\" in\n\
             enable) mkdir -p '{wants}'; ln -sf ../slc-auto.timer '{wants}/';;\n\
             disable) rm '{wants}/slc-auto.timer';;\n\
             esac",
            base = desk.base.display(),
            wants = wants.display()
        ),
    );
    desk.ok(&[
        "add", "x", "--every", "1h", "--folder", "repo", "--", "true",
    ]);
    desk.due("x", 5);
    let shown = desk.ok(&["service", "install", "--dry-run"]);
    assert!(shown.contains("slc-auto.timer") && shown.contains("auto tick"));
    assert!(desk.refused(&["service", "install"]).contains("--yes"));
    assert!(!units.exists() && !desk.base.join("calls").exists());

    fs::write(desk.base.join("broken"), "").unwrap();
    assert!(
        desk.refused(&["service", "install", "--yes"])
            .contains("no bus")
    );
    assert_eq!(fs::read_dir(&units).unwrap().count(), 0);
    fs::remove_file(desk.base.join("broken")).unwrap();

    desk.ok(&["service", "install", "--yes"]);
    let unit = read(&units.join("slc-auto.service"));
    assert!(unit.contains(&format!("XDG_CONFIG_HOME={}/config", desk.base.display())));
    let path = unit.lines().find(|l| l.contains("PATH=")).unwrap();
    assert!(path.contains(desk.base.join("bin").to_str().unwrap()));
    assert!(!path.contains("/nix/store"), "{path}");
    let status = desk.json(&["service", "status"]);
    assert_eq!(
        (&status["timer"], &status["installed"]),
        (&true.into(), &true.into())
    );
    // What was due before the timer was turned on stays undone.
    desk.ok(&["tick"]);
    assert_eq!(desk.json(&["runs", "x"]), serde_json::json!([]));

    verify(&desk, &units);
    desk.ok(&["service", "uninstall"]);
    let left: Vec<_> = fs::read_dir(&units)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left, ["timers.target.wants"]);
    assert_eq!(fs::read_dir(&wants).unwrap().count(), 0);
    assert!(desk.ok(&["service", "uninstall"]).contains("not installed"));
}

#[test]
#[ignore = "needs a matching subline-terminald on PATH"]
#[cfg(target_os = "linux")]
fn a_tick_of_the_service_starts_the_daemon_beside_it_and_two_ticks_start_one_run() {
    let mut desk = Desk::new();
    // In place of the real one: the same program, and its number.
    desk.program(
        "systemd-run",
        &format!(
            "echo $$ > '{base}/daemon-pid'\n\
             env > '{base}/daemon-env'\n\
             while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"",
            base = desk.base.display()
        ),
    );
    desk.ok(&[
        "add", "x", "--every", "1h", "--folder", "repo", "--", "sleep", "600",
    ]);
    desk.due("x", 5);
    fs::create_dir(desk.base.join("run")).unwrap();
    let socket = desk.base.join("xdg/subline-terminal");
    let ticks: Vec<_> = (0..3)
        .map(|_| {
            let mut cmd = desk.command(env!("CARGO_BIN_EXE_subline-code"));
            // Every folder that decides on the default socket is private.
            cmd.env_remove("SUBLINE_TERMINAL_SOCKET")
                .env("XDG_RUNTIME_DIR", desk.base.join("run"))
                .env("SLC_AUTO_SERVICE", "systemd")
                .env("INVOCATION_ID", "1")
                .args(["auto", "tick"]);
            cmd.stderr(Stdio::piped()).spawn().unwrap()
        })
        .collect();
    for tick in ticks {
        let output = tick.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(errors(&output), "");
    }
    let pid = read(&desk.base.join("daemon-pid"));
    desk.pid = Some(pid.trim().to_owned());
    let env = read(&desk.base.join("daemon-env"));
    assert!(!env.contains("SLC_AUTO_SERVICE") && !env.contains("INVOCATION_ID"));
    assert!(socket.exists());
    until("running", || desk.last("x")["result"] == "running");
    assert_eq!(desk.json(&["runs", "x"]).as_array().unwrap().len(), 1);
    desk.ok(&["stop", "x"]);
    assert_eq!(desk.last("x")["result"], "stopped");
}

#[test]
#[ignore = "needs a matching subline-terminald on PATH"]
fn the_agent_of_an_automation_does_not_choose_that_a_worker_never_asks() {
    let desk = Desk::with_daemon();
    let slc = env!("CARGO_BIN_EXE_subline-code");
    // Neither has a hook that would tell what runs there.
    for name in ["claude", "codex"] {
        let said = desk.base.join(format!("said-{name}"));
        let said = said.display();
        let start = "task start T1 --agent claude --permissions skip";
        desk.program(
            name,
            &format!("'{slc}' {start} > '{said}.part' 2>&1; mv '{said}.part' '{said}'"),
        );
    }
    let task = desk.command(slc).args(["task", "new", "one"]).output();
    assert!(task.unwrap().status.success());
    let add = |name, program: &[&str]| {
        let base = ["add", name, "--every", "9h", "--folder", "repo"];
        desk.ok(&[&base[..], program].concat());
        desk.ok(&["run", name]);
    };
    add("one", &["--agent", "claude", "--prompt", "x"]);
    add("two", &["--", "codex", "exec", "x"]);
    for name in ["claude", "codex"] {
        let said = desk.base.join(format!("said-{name}"));
        until("the answer", || said.exists());
        let said = fs::read_to_string(said).unwrap();
        assert!(said.contains("only the user chooses that"), "{said}");
    }
}
