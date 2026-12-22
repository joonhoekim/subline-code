//! `slc conversations` over made-up records in a home of its own.
mod support;
use serde_json::{Value, json};
use std::{fs, path::Path};
use support::*;

fn command(home: &Path) -> std::process::Command {
    let mut all = isolated(home, env!("CARGO_BIN_EXE_subline-code"));
    for name in [
        "CLAUDE_CONFIG_DIR",
        "CODEX_HOME",
        "GEMINI_CLI_HOME",
        "OPENCODE_DB",
        "XDG_DATA_HOME",
    ] {
        all.env_remove(name);
    }
    all.arg("conversations");
    all
}

fn slc(home: &Path, args: &[&str]) -> std::process::Output {
    command(home).args(args).output().unwrap()
}

fn text(home: &Path, args: &[&str]) -> String {
    let out = slc(home, args);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?} {error}");
    String::from_utf8(out.stdout).unwrap()
}

fn records(home: &Path) -> String {
    let dir = home.join(".claude/projects/-made-up");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("0b1c2d3e-0000-4000-8000-000000000001.jsonl");
    let line = |mut record: Value| {
        record["cwd"] = "/made/up".into();
        record["timestamp"] = "2026-12-01T10:00:00.000Z".into();
        format!("{record}\n")
    };
    let all = [
        json!({"type": "user", "uuid": "1", "message": {"role": "user", "content": "Something else"}}),
        json!({"type": "user", "uuid": "2", "message": {"role": "user", "content": "Where is the zebra crossing?"}}),
        json!({"type": "assistant", "uuid": "3", "requestId": "r", "message": {"id": "m",
            "model": "made-up-model", "content": [{"type": "text", "text": "On\u{1b}[31m the left"}],
            "usage": {"input_tokens": 1000, "output_tokens": 50}}}),
    ];
    fs::write(&path, all.map(line).concat()).unwrap();
    path.to_str().unwrap().into()
}

#[test]
fn a_match_can_be_read_from_its_place_and_the_index_deleted() {
    let home = tempfile::tempdir().unwrap();
    let path = records(home.path());
    let found = text(
        home.path(),
        &["search", "--all-projects", "--json", "zebra", "cross"],
    );
    let found: Value = serde_json::from_str(&found).unwrap();
    let hit = &found["matches"][0];
    let at = hit["at"].as_u64().unwrap();
    assert!(at > 0, "{found}");
    let read = text(home.path(), &["read", &path, "--at", &at.to_string()]);
    assert!(
        read.starts_with(&format!("user @{at}\nWhere is the zebra")),
        "{read}"
    );
    assert!(read.contains("On[31m the left") && !read.contains('\u{1b}'));
    assert!(!read.contains("Something else"));
    let last = text(home.path(), &["read", &path, "--turns", "2"]);
    assert!(last.contains("Something else") && last.contains("the left"));
    assert!(!text(home.path(), &["search", "giraffe"]).contains("giraffe?"));
    let index = home.path().join("state/conversations/index.db");
    assert!(index.exists());
    text(home.path(), &["clear"]);
    assert!(!index.exists());
}

#[test]
fn tokens_need_a_price_of_the_user_for_an_unknown_model() {
    let home = tempfile::tempdir().unwrap();
    records(home.path());
    let before = text(home.path(), &["tokens", "--all-projects", "--by", "model"]);
    assert!(before.contains("No price for made-up-model"), "{before}");
    let folder = home.path().join("config/slc");
    fs::create_dir_all(&folder).unwrap();
    let table = r#"{"dated": "2027-01-15", "models": {"made-up-model": [{"rate":
        {"input": 1000, "cached": 0, "write": 0, "write_long": 0, "output": 2000}}]}}"#;
    fs::write(folder.join("prices.json"), table).unwrap();
    let after = text(home.path(), &["tokens", "--all-projects", "--by", "model"]);
    assert!(
        after.contains("$1.10") && !after.contains("No price"),
        "{after}"
    );
    // The date of the user's prices is not the date of the others.
    assert!(after.contains("List prices of 2026-") && after.contains("your own of 2027-01-15"));
}

#[test]
fn a_search_stays_in_the_project_unless_told_otherwise() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(".claude/projects/-both");
    fs::create_dir_all(&dir).unwrap();
    for (i, name) in ["here", "there"].iter().enumerate() {
        let folder = home.path().join(name);
        fs::create_dir_all(folder.join(".git")).unwrap();
        fs::create_dir_all(folder.join("below")).unwrap();
        let line = json!({"type": "user", "cwd": folder, "timestamp": "2026-12-01T10:00:00Z",
            "message": {"role": "user", "content": format!("zebra {name}")}});
        let answer = json!({"type": "assistant", "cwd": folder, "requestId": name,
            "timestamp": "2026-12-01T10:00:01Z", "message": {"id": name, "model": "m",
            "content": [], "usage": {"input_tokens": 1000 * (i + 1), "output_tokens": 0}}});
        let file = format!("0b1c2d3e-0000-4000-8000-00000000000{i}.jsonl");
        fs::write(dir.join(file), format!("{line}\n{answer}\n")).unwrap();
    }
    let below = home.path().join("here/below");
    let run = |args: &[&str]| {
        let mut all = command(home.path());
        let out = all.current_dir(&below).args(args).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let own = run(&["search", "zebra"]);
    assert!(
        own.contains("zebra here") && !own.contains("zebra there"),
        "{own}"
    );
    assert!(own.contains("--all-projects"));
    let all = run(&["search", "--all-projects", "zebra"]);
    assert!(
        all.contains("zebra here") && all.contains("zebra there"),
        "{all}"
    );
    let input = |args: &[&str]| {
        let all = run(&[&["tokens", "--json"], args].concat());
        let all: serde_json::Value = serde_json::from_str(&all).unwrap();
        all["total"]["input"].as_u64().unwrap()
    };
    assert_eq!(input(&[]), 1000);
    assert_eq!(input(&["--project", "../../there"]), 2000);
    assert_eq!(input(&["--all-projects"]), 3000);
    assert!(run(&["tokens"]).contains("--all-projects"));
    let other = run(&["search", "--project", "../../there", "zebra"]);
    assert!(!other.contains("zebra here") && other.contains("zebra there"));
}

#[test]
fn wrong_requests_are_refused_and_searching_can_be_off() {
    let home = tempfile::tempdir().unwrap();
    let path = records(home.path());
    for args in [
        &["read"][..],
        &["read", "/etc/hostname"],
        &["read", &path, "--at", "x"],
        &["tokens", "--by", "mood"],
        &["forget"],
    ] {
        let out = slc(home.path(), args);
        assert!(!out.status.success() && !out.stderr.is_empty(), "{args:?}");
    }
    let folder = home.path().join("config/slc");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("settings.json"),
        r#"{"search_conversations": false}"#,
    )
    .unwrap();
    let out = slc(home.path(), &["search", "zebra"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("off"));
    // Tokens need no words.
    assert!(text(home.path(), &["tokens", "--all-projects"]).contains("1.0k"));
}
