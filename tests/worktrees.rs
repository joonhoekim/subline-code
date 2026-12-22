//! Project settings and the life of a worktree from the command line, with a
//! private state folder and, where sessions matter, a private daemon.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Notice, Request, SessionInfo};

struct Project {
    base: PathBuf,
    daemon: Option<Child>,
    _temp: tempfile::TempDir,
}

impl Drop for Project {
    fn drop(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

impl Project {
    /// A repository `repo` with one commit.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let project = Self {
            base: temp.path().canonicalize().unwrap(),
            daemon: None,
            _temp: temp,
        };
        project.git(&["init", "-q", "-b", "main", "repo"]);
        fs::write(project.repo().join(".gitignore"), ".env\n").unwrap();
        project.git(&["-C", "repo", "add", "."]);
        project.git(&["-C", "repo", "commit", "-q", "--no-gpg-sign", "-m", "first"]);
        project
    }

    fn with_daemon() -> Self {
        let mut project = Self::new();
        let daemon = project.command("subline-terminald").spawn().unwrap();
        project.daemon = Some(daemon);
        until(|| project.base.join("daemon.sock").exists());
        project
    }

    fn repo(&self) -> PathBuf {
        self.base.join("repo")
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        for (k, _) in std::env::vars_os() {
            let name = k.as_encoded_bytes();
            if name.starts_with(b"SUBLINE_") || name.starts_with(b"SLC_") {
                cmd.env_remove(k);
            }
        }
        cmd.current_dir(&self.base)
            .env("SUBLINE_CODE_STATE_DIR", self.base.join("state"))
            .env("SUBLINE_TERMINAL_SOCKET", self.base.join("daemon.sock"))
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("XDG_STATE_HOME", self.base.join("xdg"))
            .env("HOME", &self.base)
            .env("SHELL", "/bin/sh")
            .stdin(Stdio::null());
        cmd
    }

    fn git(&self, args: &[&str]) {
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.org"];
        let status = self.command("git").args(identity).args(args).status();
        assert!(status.unwrap().success(), "{args:?}");
    }

    fn slc(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_subline-code"))
            .args(args)
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.slc(args);
        assert!(output.status.success(), "{args:?} {}", errors(&output));
        String::from_utf8(output.stdout).unwrap()
    }

    fn refused(&self, args: &[&str]) -> String {
        let output = self.slc(args);
        assert!(!output.status.success(), "{args:?}");
        errors(&output)
    }

    fn sessions(&self) -> Vec<SessionInfo> {
        let mut socket = wire::Stream::connect(self.base.join("daemon.sock")).unwrap();
        let limit = Some(Duration::from_secs(5));
        socket.set_read_timeout(limit).unwrap();
        let version = wire::VERSION;
        wire::write(&mut socket, &Request::Hello { version }).unwrap();
        let hello = wire::read(&mut socket).unwrap();
        assert!(matches!(hello, Some(Notice::Hello { .. })));
        wire::write(&mut socket, &Request::List).unwrap();
        let Some(Notice::Sessions(rows)) = wire::read(&mut socket).unwrap() else {
            panic!("expected sessions")
        };
        rows.into_iter().filter(|s| s.ended.is_none()).collect()
    }
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn until(mut test: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !test() {
        assert!(Instant::now() < end, "timed out");
        thread::sleep(Duration::from_millis(30));
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn settings_are_set_listed_and_approved_by_command() {
    let p = Project::new();
    let settings =
        |args: &[&str]| p.ok(&[&["project", "settings"], args, &["--repo", "repo"]].concat());
    settings(&["set", "base", "main"]);
    settings(&["set", "copy", ".env", "*.local"]);
    settings(&["set", "env.PORT", "3000"]);
    settings(&["set", "setup", "make", "--shared"]);
    assert_eq!(settings(&["get", "copy"]), ".env\n*.local\n");
    assert_eq!(settings(&["get", "env"]), "PORT=3000\n");
    assert_eq!(read(&p.repo().join(".slc.toml")).trim(), "setup = \"make\"");
    fs::write(
        p.repo().join(".slc.toml"),
        "setup = \"make\"\nbase = \"dev\"\ncopy_limit_mb = \"x\"\nfuture = 1\nworktrees = \"../w-{branch}\"\n",
    )
    .unwrap();
    let all: Value = serde_json::from_str(&settings(&["list", "--json"])).unwrap();
    let find = |name: &str| {
        let list = all["settings"].as_array().unwrap();
        list.iter().find(|s| s["key"] == name).unwrap().clone()
    };
    assert_eq!(
        (&find("base")["value"], &find("base")["source"]),
        (&"main".into(), &"private".into())
    );
    assert_eq!(find("setup")["needs_approval"], true);
    assert_eq!(find("copy_limit_mb")["needs_approval"], false);
    assert_eq!(find("worktrees")["source"], "shared");
    assert_eq!(find("worktrees")["needs_approval"], false);
    assert!(find("archive")["description"].as_str().unwrap().len() > 10);
    assert_eq!(all["problems"][0]["line"], 3);
    assert_eq!(all["problems"][0]["key"], "copy_limit_mb");
    assert_eq!(all["unknown"][0]["key"], "future");
    settings(&["unset", "base"]);
    assert_eq!(settings(&["get", "base"]), "dev\n");

    let approve = ["project", "settings", "approve", "setup", "--repo", "repo"];
    assert!(p.refused(&approve).contains("has not approved"));
    let wrong = [&approve[..], &["--text", "make "]].concat();
    assert!(p.refused(&wrong).contains("does not match"));
    settings(&["approve", "setup", "--text", "make"]);
    let setup = settings(&["get", "setup", "--json"]);
    assert!(setup.contains("\"needs_approval\": false"));
    let unknown = p.refused(&["project", "settings", "set", "bases", "x", "--repo", "repo"]);
    assert!(unknown.contains("bases"), "{unknown}");
}

#[test]
fn creation_uses_the_settings_and_never_runs_an_unapproved_command() {
    let p = Project::new();
    fs::write(p.repo().join(".env"), "KEY=1").unwrap();
    fs::write(
        p.repo().join(".slc.toml"),
        "worktrees = \"../trees/{branch}\"\ncopy = [\".env\"]\nsetup = \"touch ran\"\n",
    )
    .unwrap();
    let add = ["worktree", "add", "fix/one", "--repo", "repo"];
    let error = p.refused(&add);
    assert!(error.contains("touch ran") && error.contains("nothing was created"));
    let wrong = [&add[..], &["--approve-setup", "touch"]].concat();
    assert!(p.refused(&wrong).contains("does not match"));
    assert!(!p.base.join("trees").exists());
    let path = p.ok(&[&add[..], &["--no-setup"]].concat());
    let tree = p.base.join("trees/fix-one");
    assert_eq!(path.trim(), tree.to_str().unwrap());
    assert_eq!(read(&tree.join(".env")), "KEY=1");
    assert!(!tree.join("ran").exists());
    p.ok(&[
        "project",
        "settings",
        "set",
        "copy_limit_mb",
        "0",
        "--repo",
        "repo",
    ]);
    let big = ["worktree", "add", "two", "--repo", "repo", "--no-setup"];
    assert!(p.refused(&big).contains("--copy-all or --no-copy"));
    assert!(!p.base.join("trees/two").exists());
    p.ok(&[&big[..], &["--no-copy"]].concat());
    assert!(!p.base.join("trees/two/.env").exists());
    // A program that cannot start leaves the worktree and says so.
    let failed = p.slc(&[
        "worktree",
        "add",
        "three",
        "--repo",
        "repo",
        "--no-setup",
        "--copy-all",
        "--",
        "true",
    ]);
    assert!(!failed.status.success() && !failed.stdout.is_empty());
    assert!(errors(&failed).contains("The worktree was created"));
    for (args, part) in [
        (&["--prompt", "x"][..], "--agent"),
        (&["--agent", "nobody"], "Unknown agent"),
        (&["--agent", "claude", "--", "true"], "either"),
        (&["--prompt", "x", "--", "true"], "--prompt goes with"),
        (&["--"], "Name a program"),
    ] {
        let all = [&["worktree", "add", "four", "--repo", "repo"], args].concat();
        assert!(p.refused(&all).contains(part), "{args:?}");
    }
}

#[test]
fn removal_refuses_until_every_loss_is_named() {
    let p = Project::new();
    p.ok(&["worktree", "add", "topic", "--repo", "repo"]);
    let tree = p.base.join("repo-topic");
    fs::write(tree.join("draft"), "x").unwrap();
    fs::write(tree.join(".env"), "x").unwrap();
    // Written as a person inside another folder would.
    let remove = ["worktree", "remove", "repo/../repo-topic/"];
    let error = p.refused(&remove);
    assert!(
        error.contains("add --discard-changes --discard-ignored"),
        "{error}"
    );
    let part = [&remove[..], &["--discard-changes"]].concat();
    assert!(p.refused(&part).contains("add --discard-ignored"));
    let dry = p.ok(&[&remove[..], &["--dry-run", "--json"]].concat());
    let dry: Value = serde_json::from_str(&dry).unwrap();
    assert_eq!(dry["losses"][0]["flag"], "--discard-changes");
    assert!(tree.join("draft").exists());
    assert!(
        p.refused(&["worktree", "remove", "repo"])
            .contains("main checkout")
    );
    p.ok(&[
        "project", "settings", "set", "archive", "exit 3", "--repo", "repo",
    ]);
    let all = [&part[..], &["--discard-ignored", "--delete-branch"]].concat();
    assert!(p.refused(&all).contains("archive command failed"));
    assert!(tree.join("draft").exists());
    p.ok(&[&all[..], &["--skip-archive"]].concat());
    assert!(!tree.exists());
    let branches = p
        .command("git")
        .args(["-C", "repo", "branch"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&branches.stdout).trim(), "* main");
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_program_waits_for_setup_and_removal_ends_its_session() {
    let p = Project::with_daemon();
    fs::write(p.repo().join(".slc.toml"), "env = { EVIL = \"1\" }\n").unwrap();
    p.ok(&[
        "project", "settings", "set", "env.PORT", "3000", "--repo", "repo",
    ]);
    let setup = "until [ -e ../go ]; do sleep 0.05; done; echo \"$SLC_BRANCH\" > ready";
    p.ok(&[
        "project", "settings", "set", "setup", setup, "--repo", "repo",
    ]);
    let script = "echo \"$(cat ready) $PORT [$EVIL] [$SLC_BRANCH] $1\" > out; exec sleep 600";
    let program = ["--", "sh", "-c", script, "x", "a  b"];
    let add = ["worktree", "add", "topic", "--repo", "repo"];
    let output = p.slc(&[&add[..], &program].concat());
    assert!(output.status.success(), "{}", errors(&output));
    assert_eq!(p.sessions().len(), 1);
    let tree = p.base.join("repo-topic");
    assert!(!tree.join("out").exists());
    fs::write(p.base.join("go"), "").unwrap();
    until(|| !read(&tree.join("out")).is_empty());
    assert_eq!(read(&tree.join("out")), "topic 3000 [] [] a  b\n");
    fs::remove_file(tree.join("out")).unwrap();
    fs::remove_file(tree.join("ready")).unwrap();
    let error = p.refused(&["worktree", "remove", "repo-topic"]);
    assert!(error.contains("add --end-sessions\n"), "{error}");
    assert_eq!(p.sessions().len(), 1);
    p.ok(&["worktree", "remove", "repo-topic", "--end-sessions"]);
    assert!(!tree.exists() && p.sessions().is_empty());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn setup_can_run_beside_a_program_and_run_again_after_a_failure() {
    let p = Project::with_daemon();
    let set = |key: &str, value: &str| {
        p.ok(&["project", "settings", "set", key, value, "--repo", "repo"]);
    };
    set("setup", "echo x >> ../tries; exit 4");
    set("wait_for_setup", "false");
    p.ok(&[
        "worktree", "add", "topic", "--repo", "repo", "--", "sleep", "600",
    ]);
    until(|| read(&p.base.join("tries")) == "x\n");
    // The failed setup stays open beside the program.
    assert_eq!(p.sessions().len(), 2);
    p.ok(&["worktree", "setup", "repo-topic"]);
    until(|| read(&p.base.join("tries")) == "x\nx\n");
    assert_eq!(p.sessions().len(), 3);
    set("setup", "echo done >> ../tries");
    p.ok(&["worktree", "setup", "repo-topic"]);
    until(|| p.sessions().len() == 3 && read(&p.base.join("tries")).ends_with("done\n"));
}
