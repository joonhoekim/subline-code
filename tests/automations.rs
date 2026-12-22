//! Automations from the command line, with private folders and, where a run
//! starts, a private daemon.
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Desk {
    base: PathBuf,
    _temp: tempfile::TempDir,
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

impl Desk {
    /// A repository `repo` with one commit, and a folder `bin` of stand-ins
    /// that comes first on PATH.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let desk = Self {
            base: temp.path().canonicalize().unwrap(),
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
    ]);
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
