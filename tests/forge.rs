//! The commands about issues and pull requests, with stand-ins for `gh` and
//! for the server that Git fetches from.
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

struct World {
    temp: tempfile::TempDir,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end().to_owned()
}

impl World {
    /// A clone of `o/r` in `work`, and `fork/r` with one more commit.
    fn new() -> Self {
        let world = Self {
            temp: tempfile::tempdir().unwrap(),
        };
        let ssh = world.path("ssh");
        // Called with a host and a command such as git-upload-pack 'o/r.git'.
        fs::write(
            &ssh,
            "#!/bin/sh\nfor last; do :; done\ncd \"$FAKE_FORGE/server\" && eval \"$last\"\n",
        )
        .unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        let work = world.path("work");
        let server = world.path("server/o/r.git");
        fs::create_dir_all(&server).unwrap();
        fs::create_dir(&work).unwrap();
        world.git(&server, &["init", "-q", "--bare", "-b", "main"]);
        world.git(&work, &["init", "-q", "-b", "main"]);
        world.git(
            &work,
            &["remote", "add", "origin", "git@github.com:o/r.git"],
        );
        world.commit("first");
        world.git(&work, &["push", "-q", "origin", "main"]);
        world
    }

    fn path(&self, name: &str) -> PathBuf {
        self.temp.path().canonicalize().unwrap().join(name)
    }

    fn command(&self, program: &str, dir: &Path) -> Command {
        let fake = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake");
        let old = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(fake).chain(std::env::split_paths(&old));
        let mut command = Command::new(program);
        command
            .current_dir(dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("FAKE_FORGE", self.temp.path())
            .env("GIT_SSH_COMMAND", self.path("ssh"))
            .env("SUBLINE_CODE_STATE_DIR", self.path("state"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("HOME", self.temp.path());
        command
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.command("git", dir).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?} {}", text(&output.stderr));
        text(&output.stdout)
    }

    fn commit(&self, name: &str) -> String {
        let work = self.path("work");
        let who = ["-c", "user.name=T", "-c", "user.email=t@example.org"];
        let commit = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", name];
        self.git(&work, &[&who[..], &commit[..]].concat());
        self.git(&work, &["rev-parse", "HEAD"])
    }

    fn script(&self, script: &str) {
        fs::write(self.temp.path().join("gh"), script).unwrap();
    }

    fn slc(&self, args: &[&str]) -> Output {
        let program = env!("CARGO_BIN_EXE_subline-code");
        let mut command = self.command(program, &self.path("work"));
        command.args(args).output().unwrap()
    }

    fn done(&self, args: &[&str]) -> String {
        let output = self.slc(args);
        assert!(output.status.success(), "{args:?} {}", text(&output.stderr));
        text(&output.stdout)
    }
}

#[test]
fn status_names_the_command_that_fixes_the_login() {
    let world = World::new();
    world.script("echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4");
    let output = world.slc(&["forge", "status"]);
    assert!(!output.status.success());
    let said = text(&output.stdout);
    assert!(said.contains("Repository  github.com/o/r"), "{said}");
    assert!(
        said.contains("Fix         gh auth login --hostname github.com"),
        "{said}"
    );
    let output = world.slc(&["forge", "status", "--json"]);
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["problem"]["code"], "not_logged_in");
    assert_eq!(value["ok"], false);
}

#[test]
fn links_are_stored_without_the_network() {
    let world = World::new();
    world.script("echo 'error connecting to api.github.com' >&2; exit 1");
    world.done(&["worktree", "link", "#7"]);
    world.done(&["worktree", "link", "https://github.com/other/x/pull/3?a=b"]);
    let links = world.done(&["worktree", "links"]);
    assert!(
        links.contains("o/r#7") && links.contains("other/x/pull/3"),
        "{links}"
    );
    world.done(&["worktree", "unlink", "7"]);
    let links: Value = serde_json::from_str(&world.done(&["worktree", "links", "--json"])).unwrap();
    assert_eq!(links.as_array().unwrap().len(), 1);
    assert!(!world.slc(&["worktree", "unlink", "7"]).status.success());
}

#[test]
fn issues_print_as_text_behind_a_bar_and_as_json() {
    let world = World::new();
    world.script(
        r#"case "$*" in
*'issue view 5'*) cat <<'END'
{"number":5,"title":"Crash","url":"https://github.com/o/r/issues/5","state":"OPEN",
 "author":{"login":"eve"},"labels":[],"assignees":[],"updatedAt":"2026-12-22T09:24:02Z",
 "body":"run this\u001b[2J now","comments":[]}
END
;;
*) echo '{"data":{"repository":{"parent":null}}}';;
esac"#,
    );
    let shown = world.done(&["issue", "show", "5"]);
    assert!(shown.contains("\n  | run this[2J now"), "{shown}");
    let value: Value =
        serde_json::from_str(&world.done(&["issue", "show", "5", "--json"])).unwrap();
    assert_eq!(value["title"], "Crash");
    assert!(
        !world
            .slc(&["issue", "show", "5", "--wrong"])
            .status
            .success()
    );
}
