//! Project settings and the life of a worktree from the command line, with a
//! private state folder.
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Project {
    base: PathBuf,
    _temp: tempfile::TempDir,
}

impl Project {
    /// A repository `repo` with one commit.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let project = Self {
            base: temp.path().canonicalize().unwrap(),
            _temp: temp,
        };
        project.git(&["init", "-q", "-b", "main", "repo"]);
        fs::write(project.repo().join(".gitignore"), ".env\n").unwrap();
        project.git(&["-C", "repo", "add", "."]);
        project.git(&["-C", "repo", "commit", "-q", "--no-gpg-sign", "-m", "first"]);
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
}

fn errors(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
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
fn creation_uses_the_settings_and_copies_files() {
    let p = Project::new();
    fs::write(p.repo().join(".env"), "KEY=1").unwrap();
    fs::write(
        p.repo().join(".slc.toml"),
        "worktrees = \"../trees/{branch}\"\ncopy = [\".env\"]\n",
    )
    .unwrap();
    let add = ["worktree", "add", "fix/one", "--repo", "repo"];
    let path = p.ok(&add);
    let tree = p.base.join("trees/fix-one");
    assert_eq!(path.trim(), tree.to_str().unwrap());
    assert_eq!(read(&tree.join(".env")), "KEY=1");
    p.ok(&[
        "project",
        "settings",
        "set",
        "copy_limit_mb",
        "0",
        "--repo",
        "repo",
    ]);
    let big = ["worktree", "add", "two", "--repo", "repo"];
    assert!(p.refused(&big).contains("--copy-all or --no-copy"));
    assert!(!p.base.join("trees/two").exists());
    p.ok(&[&big[..], &["--no-copy"]].concat());
    assert!(!p.base.join("trees/two/.env").exists());
}
