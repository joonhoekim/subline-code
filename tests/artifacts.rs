//! Data and provenance survive the process which created the snapshot.
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn explicit_project_history_preserves_the_original_after_its_source_changes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let project = root.join("one");
    let other = root.join("two");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&other).unwrap();
    let slc = |dir: &std::path::Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_subline-code"))
            .current_dir(dir)
            .env("SUBLINE_CODE_STATE_DIR", root.join("state"))
            .env("SUBLINE_TERMINAL_ID", "77")
            .arg("artifact")
            .args(args)
            .output()
            .unwrap()
    };
    let run = |args: &[&str]| {
        let out = slc(&project, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    fs::write(project.join("original.html"), "<p>v1").unwrap();
    let saved: Value = serde_json::from_slice(&run(&[
        "save",
        "original.html",
        "--title",
        "Design",
        "--note",
        "first draft",
    ]))
    .unwrap();
    assert_eq!(saved["id"], 1);
    assert_eq!(saved["session"], "77");
    fs::write(project.join("original.html"), "<p>v2").unwrap();
    assert_eq!(run(&["read", "1"]), b"<p>v1");
    assert!(!slc(&other, &["read", "1"]).status.success());
    let found: Value = serde_json::from_slice(&run(&["list", "draft"])).unwrap();
    assert_eq!(found[0]["sha256"], saved["sha256"]);
    run(&["save", "original.html", "--parent", "1"]);
    let second: Value = serde_json::from_slice(&run(&["show", "2"])).unwrap();
    assert_eq!(second["parent"], 1);
    assert_ne!(second["sha256"], saved["sha256"]);
    assert!(!slc(&project, &["remove", "1"]).status.success());
    run(&["remove", "1", "--yes"]);
    let gone = slc(&project, &["show", "1"]);
    assert!(!gone.status.success());
    let said = String::from_utf8_lossy(&gone.stderr);
    assert_eq!(
        said,
        "slc: no artifact 1 in this project, see slc artifact list\n"
    );
    assert_eq!(run(&["read", "2"]), b"<p>v2");
}
