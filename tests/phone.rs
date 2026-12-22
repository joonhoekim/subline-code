//! What a phone may start, as `subline-terminal serve` asks for it.
mod support;
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use support::*;

/// `slc phone start` with this instruction, where only the agents of the test
/// are installed.
fn start(root: &Path, args: &[&str], text: &str) -> Output {
    let path = std::env::var("PATH").unwrap();
    let mut child = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("PATH", format!("{}:{path}", root.join("bin").display()))
        .args(["phone", "start"])
        .args(args)
        .arg("--json")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(text.as_bytes());
    drop(stdin);
    child.wait_with_output().unwrap()
}

#[track_caller]
fn refused(output: Output, why: &str) {
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success() && text.contains(why), "{text}");
}

fn listed(root: &Path) -> Vec<Value> {
    serde_json::from_str(&ok(root, &["phone", "projects", "--json"])).unwrap()
}

#[test]
fn only_what_the_user_allowed_is_listed_and_an_old_word_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let shop = root.join("shop");
    fs::create_dir(&shop).unwrap();
    let shop = shop.to_str().unwrap();
    assert!(listed(root).is_empty());
    for agent in ["claude", "codex", "claude"] {
        ok(root, &["phone", "projects", "add", shop, "--agent", agent]);
    }
    let all = listed(root);
    assert_eq!(all.len(), 2, "{all:?}");
    let id = all[0]["id"].as_str().unwrap();
    refused(
        cli(root, &["phone", "projects", "add", shop, "--agent", "sh"]),
        "",
    );
    refused(start(root, &["1"], "x"), "no longer allowed");
    refused(start(root, &[id], "!touch owned"), "would run as a command");
    refused(
        start(root, &[id], "\u{200b}\n"),
        "write what the agent should do",
    );
    refused(start(root, &[id], "x"), "no session service");
    // A worker, and an agent of a test, cannot widen the list.
    let worker = isolated(root, env!("CARGO_BIN_EXE_subline-code"))
        .env("SUBLINE_CODE_TOKEN", "x")
        .args(["phone", "projects", "add", "/"])
        .output();
    refused(worker.unwrap(), "only the user does this");
    ok(
        root,
        &["phone", "projects", "remove", shop, "--agent", "claude"],
    );
    refused(start(root, &[id], "x"), "no longer allowed");
    assert_eq!(listed(root).len(), 1);
}

#[test]
fn a_folder_that_became_a_link_starts_nothing_and_can_be_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (shop, other) = (root.join("shop"), root.join("other"));
    fs::create_dir(&shop).unwrap();
    fs::create_dir(&other).unwrap();
    let folder = shop.to_str().unwrap();
    ok(
        root,
        &["phone", "projects", "add", folder, "--agent", "claude"],
    );
    let id = listed(root)[0]["id"].as_str().unwrap().to_owned();
    fs::remove_dir(&shop).unwrap();
    std::os::unix::fs::symlink(&other, &shop).unwrap();
    refused(start(root, &[&id], "x"), "leads elsewhere now");
    ok(root, &["phone", "projects", "remove", folder]);
    assert!(listed(root).is_empty());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn work_starts_in_the_folder_or_on_a_branch_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let fake = bin.join("claude");
    let script = format!(
        "#!/bin/sh\npwd > '{0}/at'\nprintf '%s|' \"$@\" > '{0}/started'\nuntil [ -e '{0}/end' ]; do sleep 0.05; done\n",
        root.display()
    );
    fs::write(&fake, script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&fake, mode).unwrap();
    let shop = root.join("shop");
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(["-c", "user.name=t", "-c", "user.email=t@example.com"]);
        assert!(
            git.arg("-C")
                .arg(&shop)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    fs::create_dir(&shop).unwrap();
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "first"]);
    let folder = shop.to_str().unwrap();
    ok(
        root,
        &["phone", "projects", "add", folder, "--agent", "claude"],
    );
    let id = listed(root)[0]["id"].as_str().unwrap().to_owned();
    let done = |output: Output| -> Value {
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let read = |name: &str| fs::read_to_string(root.join(name)).unwrap_or_default();

    let begun = done(start(root, &[&id], "fix it\n--now $(id)"));
    assert!(begun["session"].as_u64().is_some(), "{begun}");
    until(|| read("started") == "--|fix it\n--now $(id)|");
    assert_eq!(
        read("at").trim(),
        shop.canonicalize().unwrap().to_str().unwrap()
    );
    fs::remove_file(root.join("started")).unwrap();

    let begun = done(start(root, &[&id, "--branch", "fix/cart"], "on a branch"));
    until(|| read("started") == "--|on a branch|");
    let at = read("at");
    assert_ne!(at.trim(), folder);
    let branch = Command::new("git")
        .args(["-C", at.trim(), "branch", "--show-current"])
        .output();
    assert_eq!(branch.unwrap().stdout, b"fix/cart\n");
    assert!(begun["session"].as_u64().is_some(), "{begun}");
    // The same again is an error and no second agent.
    let again = start(root, &[&id, "--branch", "fix/cart"], "again");
    refused(again, "already exists");
    for wrong in ["--force", "a b", "../x", "@{-1}"] {
        refused(start(root, &[&id, "--branch", wrong], "x"), "");
    }
    fs::write(root.join("end"), "").unwrap();
}
