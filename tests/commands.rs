use std::process::Command;

#[test]
fn create_and_discover_from_a_nested_folder_without_a_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let repo = base.join("demo");
    let mut init = Command::new("git");
    assert!(
        init.current_dir(&base)
            .args(["init", "-q", "-b", "main", "demo"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&repo)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "-q",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                "initial"
            ])
            .status()
            .unwrap()
            .success()
    );
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_subline-code"))
            .current_dir(&base)
            .args(args)
            .output()
            .unwrap()
    };
    let output = run(&[
        "worktree",
        "add",
        "test/topic",
        "--repo",
        "demo",
        "--path",
        "../work tree",
    ]);
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let target = base.join("work tree");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        target.to_str().unwrap()
    );
    std::fs::create_dir(target.join("src")).unwrap();
    let context = run(&["context", "work tree/src"]);
    assert!(context.status.success());
    assert!(
        String::from_utf8(context.stdout)
            .unwrap()
            .contains("* test/topic  ")
    );
    assert!(
        !run(&[
            "worktree",
            "add",
            "new",
            "--repo",
            "demo",
            "--base",
            "main",
            "--existing"
        ])
        .status
        .success()
    );
    assert!(!base.join("demo-new").exists());
}

#[test]
fn recursive_import_only_adds_verified_projects_and_scan_does_not_write() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let parent = base.join("projects");
    let state = base.join("state");
    let first = parent.join("alpha");
    let second = parent.join("group/beta");
    let empty = parent.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    for path in [&first, &second] {
        assert!(
            Command::new("git")
                .args(["init", "-q", "-b", "main"])
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_subline-code"))
            .current_dir(&base)
            .env("SUBLINE_CODE_STATE_DIR", &state)
            .args(args)
            .output()
            .unwrap()
    };
    let expected = format!("{}\n{}\n", first.display(), second.display());
    let preview = run(&["project", "scan", "projects"]);
    assert!(preview.status.success());
    assert_eq!(String::from_utf8(preview.stdout).unwrap(), expected);
    assert!(!state.exists());
    for _ in 0..2 {
        let add = run(&["project", "add", "--recursive", "projects"]);
        assert!(
            add.status.success(),
            "{:?}",
            String::from_utf8_lossy(&add.stderr)
        );
    }
    assert!(
        !run(&["project", "add", "--recursive", "projects/empty"])
            .status
            .success()
    );
    assert_eq!(
        String::from_utf8(run(&["project", "list"]).stdout).unwrap(),
        expected
    );
}
