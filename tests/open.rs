//! `slc open` against a window that runs in a session of a private daemon.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Desk {
    base: PathBuf,
    daemon: Option<Child>,
    _temp: tempfile::TempDir,
}

impl Drop for Desk {
    fn drop(&mut self) {
        if let Some(daemon) = &mut self.daemon {
            let _ = daemon.kill();
            let _ = daemon.wait();
        }
    }
}

impl Desk {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let desk = Self {
            base: temp.path().canonicalize().unwrap(),
            daemon: None,
            _temp: temp,
        };
        let status = (desk.command("git"))
            .args(["init", "-q", "-b", "main", "repo"])
            .status();
        assert!(status.unwrap().success());
        fs::write(desk.base.join("repo/a b.txt"), "one\ntwo\nthree\n").unwrap();
        let commit = "git -C repo -c user.name=Test -c user.email=test@example.org commit -q --no-gpg-sign --allow-empty -m first";
        assert!(
            desk.command("sh")
                .args(["-c", commit])
                .status()
                .unwrap()
                .success()
        );
        desk
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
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
            .env("XDG_RUNTIME_DIR", self.base.join("runtime"))
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("XDG_STATE_HOME", self.base.join("xdg"))
            .env("HOME", &self.base)
            .env("SHELL", "/bin/sh")
            .env("TERM", "xterm-256color")
            .stdin(Stdio::null());
        cmd
    }

    fn slc(&self, args: &[&str]) -> Output {
        let slc = env!("CARGO_BIN_EXE_subline-code");
        self.command(slc).args(args).output().unwrap()
    }
}

fn until(mut test: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !test() {
        assert!(Instant::now() < end, "timed out");
        thread::sleep(Duration::from_millis(30));
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn without_a_window_the_command_says_so() {
    let desk = Desk::new();
    let output = desk.slc(&["open", "repo/a b.txt:2"]);
    assert!(!output.status.success());
    let error = text(&output.stderr);
    assert!(error.contains("No slc window is open"), "{error}");
    let missing = text(&desk.slc(&["open", "repo/none:3"]).stderr);
    assert!(missing.contains("Not found: repo/none"), "{missing}");
    assert!(text(&desk.slc(&["windows"]).stdout).contains("No slc window"));
    assert!(!Path::new(&desk.base.join("daemon.sock")).exists());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_command_opens_a_file_in_the_window_and_the_socket_goes_with_it() {
    let mut desk = Desk::new();
    let daemon = desk.command("subline-terminald").spawn().unwrap();
    desk.daemon = Some(daemon);
    until(|| desk.base.join("daemon.sock").exists());
    fs::create_dir(desk.base.join("runtime")).unwrap();
    let slc = env!("CARGO_BIN_EXE_subline-code");
    let repo = desk.base.join("repo");
    let started = desk.slc(&[
        "worktree",
        "add",
        "view",
        "--repo",
        "repo",
        "--",
        slc,
        "--layout",
        "desk",
        repo.to_str().unwrap(),
    ]);
    assert!(started.status.success(), "{}", text(&started.stderr));
    until(|| text(&desk.slc(&["windows"]).stdout).contains("layout desk"));
    let opened = desk.slc(&["open", "repo/a b.txt:2", "--window", "desk"]);
    assert!(opened.status.success(), "{}", text(&opened.stderr));
    assert_eq!(
        text(&opened.stdout),
        "Opened a b.txt:2. The user keeps the focus\n"
    );
    let diff = desk.slc(&["open", "repo/a b.txt", "--diff", "--focus"]);
    assert_eq!(text(&diff.stdout), "Showing ± a b.txt\n", "{diff:?}");
    let outside = desk.slc(&["open", "daemon.sock/../state/none"]);
    assert!(!outside.status.success());
    fs::write(desk.base.join("elsewhere"), "").unwrap();
    let outside = text(&desk.slc(&["open", "elsewhere"]).stderr);
    assert!(
        outside.contains("in no project of this window"),
        "{outside}"
    );
}
