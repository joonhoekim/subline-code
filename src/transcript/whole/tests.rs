//! Made-up records in the forms the sources of the agents describe.
use super::*;
use crate::{
    changes::patch::Patch,
    transcript::{
        Event,
        edits::{self, What},
        entries::{Body, build},
        view::View,
    },
};
use rusqlite::Connection;
use serde_json::json;
use std::path::PathBuf;

fn gemini(dir: &Path, name: &str, lines: &[Value]) -> PathBuf {
    let chats = dir.join("tmp/made-up/chats");
    std::fs::create_dir_all(&chats).unwrap();
    let path = chats.join(name);
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(&path, text).unwrap();
    path
}

fn said(id: &str, kind: &str, text: &str) -> Value {
    json!({"id": id, "timestamp": "2026-12-01T10:00:00.000Z", "type": kind, "content": text})
}

fn bodies(path: &Path, kind: Kind) -> Vec<Body> {
    let (_, lines) = lines(path, kind).unwrap();
    build(&lines).into_iter().map(|e| e.body).collect()
}

fn words(all: &[Body]) -> Vec<&str> {
    let text = |b| match b {
        &Body::User(ref t) | &Body::Answer(ref t) => Some(&**t),
        _ => None,
    };
    all.iter().filter_map(text).collect()
}

fn files(patch: &str) -> Vec<(PathBuf, usize)> {
    let patch = Patch::parse(patch.as_bytes(), usize::MAX);
    let files = patch.files.iter();
    files.map(|f| (f.path.clone(), f.lines.len())).collect()
}

#[test]
fn later_lines_of_a_gemini_record_change_earlier_messages() {
    let dir = tempfile::tempdir().unwrap();
    let mut answer = json!({"id": "a", "type": "gemini", "content": "Reading",
        "model": "model-g", "tokens": {"input": 100, "output": 5, "thoughts": 3, "tool": 2},
        "thoughts": [{"subject": "Plan", "description": "look"}],
        "toolCalls": [{"id": "t", "name": "replace", "args": {"file_path": "/x/a.rs"},
            "status": "executing"}]});
    let first = answer.clone();
    answer["toolCalls"][0]["status"] = "success".into();
    answer["toolCalls"][0]["resultDisplay"] = json!({"fileName": "a.rs",
        "filePath": "/x/a.rs", "fileDiff":
        "Index: a.rs\n===\n--- a.rs\tCurrent\n+++ a.rs\tProposed\n@@ -1,1 +1,1 @@\n-old\n+new\n"});
    let path = gemini(
        dir.path(),
        "session-2026-12-01T10-00-0b1c2d3e.jsonl",
        &[
            json!({"sessionId": "s1", "projectHash": "h", "kind": "main"}),
            said(
                "c",
                "user",
                "<session_context>\n- **Workspace Directories:**\n  - /x\n",
            ),
            said("u", "user", "Change it"),
            first,
            answer,
            said("gone", "user", "Take this back"),
            json!({"$rewindTo": "gone"}),
            json!({"$set": {"lastUpdated": "later"}}),
            said("u2", "user", "Thanks"),
            json!({"$patch": {"updates": [{"id": "u2", "content": "Thank you"}]}}),
        ],
    );
    let named = Kind::of(None, path.to_str());
    assert_eq!(named, Some((path.clone(), Kind::Gemini)));
    let all = bodies(&path, Kind::Gemini);
    assert_eq!(words(&all), ["Change it", "Reading", "Thank you"]);
    let Some(Body::Tool { diff, result, .. }) = all.iter().find(|b| matches!(b, Body::Tool { .. }))
    else {
        panic!("{all:?}");
    };
    assert!(result.is_some());
    assert_eq!(files(diff), [("/x/a.rs".into(), 2)]);
    assert!(all.contains(&Body::Total {
        model: Some("model-g".into()),
        read: 102,
        wrote: 8
    }));
}

#[test]
fn an_older_gemini_record_is_one_object() {
    let dir = tempfile::tempdir().unwrap();
    let path = gemini(dir.path(), "session-old.json", &[]);
    let whole = json!({"sessionId": "s", "messages": [
        said("1", "user", "Hello"), {"id": "2", "type": "gemini", "content": [{"text": "Hi"}]}]});
    std::fs::write(&path, serde_json::to_string_pretty(&whole).unwrap()).unwrap();
    assert_eq!(words(&bodies(&path, Kind::Gemini)), ["Hello", "Hi"]);
    std::fs::write(&path, "{ not finished").unwrap();
    assert!(messages(&path, Kind::Gemini).is_err());
}

fn second(dir: &Path) -> PathBuf {
    let path = dir.join("opencode.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE session_v2(id TEXT, parent_id TEXT, fork_session_id TEXT, directory TEXT,
            time_created INT, time_updated INT);
        CREATE TABLE session_message(id TEXT, session_id TEXT, type TEXT, seq INT,
            time_created INT, time_updated INT, data TEXT);
        CREATE TABLE session_part(message_id TEXT, session_id TEXT, ordinal INT, type TEXT,
            time_created INT, time_updated INT, data TEXT);
        INSERT INTO session_v2 VALUES('ses_1', NULL, NULL, '/x', 1000, 2000);",
    )
    .unwrap();
    path
}

fn message(db: &Connection, seq: i64, kind: &str, data: Value) {
    let id = format!("msg_{seq}");
    let sql = "INSERT INTO session_message VALUES(?, 'ses_1', ?, ?, ?, ?, ?)";
    let time = 1000 + seq;
    db.execute(sql, (id, kind, seq, time, time, data.to_string()))
        .unwrap();
}

#[test]
fn a_conversation_of_opencode_is_read_from_its_database() {
    let dir = tempfile::tempdir().unwrap();
    let file = second(dir.path());
    let db = Connection::open(&file).unwrap();
    message(&db, 1, "user", json!({"text": "Change it"}));
    message(
        &db,
        2,
        "assistant",
        json!({"model": {"id": "model-o", "providerID": "p"},
            "tokens": {"input": 10, "output": 4, "reasoning": 1, "cache": {"read": 80, "write": 9}}}),
    );
    let tool = json!({"type": "tool", "id": "c", "name": "edit", "state": {"status": "completed",
        "input": {"filePath": "a.rs"}, "content": [{"type": "text", "text": "done"}],
        "metadata": {"files": [{"file": "a.rs", "status": "modified",
            "patch": "--- a.rs\n+++ a.rs\n@@ -1 +1 @@\n-old\n+new\n"}]}}});
    for (n, part) in [json!({"type": "text", "text": "Done"}), tool]
        .iter()
        .enumerate()
    {
        let sql = "INSERT INTO session_part VALUES('msg_2', 'ses_1', ?, '', 1, 1, ?)";
        db.execute(sql, (n as i64, part.to_string())).unwrap();
    }
    let path = file.join("ses_1");
    let named = Kind::of(Some("opencode --session ses_1"), path.to_str());
    assert_eq!(named, Some((path.clone(), Kind::OpenCode)));
    let all = bodies(&path, Kind::OpenCode);
    assert_eq!(words(&all), ["Change it", "Done"]);
    assert!(
        matches!(&all[2], Body::Tool { name, diff, result: Some(text), .. }
        if name == "edit" && &**text == "done" && files(diff) == [("a.rs".into(), 2)])
    );
    assert!(matches!(&all[3], Body::Changed(files) if files[0].path == "a.rs"));
    assert_eq!(
        all[4],
        Body::Total {
            model: Some("model-o".into()),
            read: 99,
            wrote: 5
        }
    );
}

#[test]
fn a_view_stays_where_it_is_while_a_whole_record_grows() {
    let dir = tempfile::tempdir().unwrap();
    let file = second(dir.path());
    let db = Connection::open(&file).unwrap();
    for i in 0..30 {
        message(&db, i, "user", json!({"text": format!("Question {i}")}));
    }
    let path = file.join("ses_1");
    let mut view = View::default();
    let step = |view: &mut View| {
        let reply = view.request(path.clone(), Kind::OpenCode).read();
        view.apply(reply)
    };
    assert!(step(&mut view));
    assert!(!step(&mut view), "nothing changed");
    message(&db, 30, "user", json!({"text": "And this"}));
    let request = view.request(path.clone(), Kind::OpenCode);
    let loaded = load(&request).unwrap();
    assert_eq!(
        (loaded.change, loaded.lines.len(), loaded.range.end),
        (Change::Refresh, 31, 31)
    );
    let mut request = view.request(path, Kind::OpenCode);
    request.want = Want::Find {
        query: "question 7".into(),
        from: 30,
        back: true,
    };
    assert_eq!(load(&request).unwrap().target, Some(7));
}

#[test]
fn the_first_version_of_opencode_reads_the_same_way() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("opencode.db");
    let db = Connection::open(&file).unwrap();
    db.execute_batch(
        "CREATE TABLE session(id TEXT, parent_id TEXT, directory TEXT,
            time_created INT, time_updated INT);
        CREATE TABLE message(id TEXT, session_id TEXT, time_created INT, time_updated INT, data TEXT);
        CREATE TABLE part(id TEXT, message_id TEXT, session_id TEXT, time_created INT,
            time_updated INT, data TEXT);
        INSERT INTO session VALUES('ses_1', 'ses_0', '/x', 1000, 2000);
        INSERT INTO message VALUES('m1', 'ses_1', 1001, 1001, '{\"role\": \"user\"}');
        INSERT INTO message VALUES('m2', 'ses_1', 1002, 1002, '{\"role\": \"assistant\",
            \"modelID\": \"model-o\", \"providerID\": \"p\", \"cost\": 0,
            \"tokens\": {\"input\": 10, \"output\": 4, \"reasoning\": 0,
                \"cache\": {\"read\": 0, \"write\": 0}}}');
        INSERT INTO part VALUES('p1', 'm1', 'ses_1', 1, 1, '{\"type\": \"text\", \"text\": \"Go\"}');
        INSERT INTO part VALUES('p2', 'm1', 'ses_1', 1, 1,
            '{\"type\": \"text\", \"text\": \"a file\", \"synthetic\": true}');
        INSERT INTO part VALUES('p3', 'm2', 'ses_1', 1, 1, '{\"type\": \"tool\", \"tool\": \"bash\",
            \"callID\": \"c\", \"state\": {\"status\": \"error\", \"input\": {\"command\": \"ls\"},
                \"error\": \"no such command\"}}');",
    )
    .unwrap();
    let all = bodies(&file.join("ses_1"), Kind::OpenCode);
    assert_eq!(words(&all), ["Go"]);
    assert!(
        matches!(&all[1], Body::Tool { name, summary, result: Some(text), failed: true, .. }
        if name == "bash" && summary == "ls" && &**text == "no such command")
    );
}

#[test]
fn edits_of_every_agent_are_patches_that_can_be_read() {
    let claude = json!({"filePath": "/x/a b.rs", "structuredPatch": [{"oldStart": 3,
        "oldLines": 1, "newStart": 3, "newLines": 2, "lines": ["-old", "+new", "+more"]}]});
    assert_eq!(files(&edits::claude(&claude)), [("/x/a b.rs".into(), 3)]);
    let created = json!({"type": "create", "filePath": "/x/n.rs", "content": "a\nb\n",
        "structuredPatch": []});
    assert_eq!(files(&edits::claude(&created)), [("/x/n.rs".into(), 2)]);
    let applied = json!({"/x/a.rs": {"type": "update", "unified_diff": "@@ -1 +1 @@\n-a\n+b\n"},
        "/x/b.rs": {"type": "delete", "content": "gone\n"},
        "/x/c.rs": {"add": {"content": "one"}}});
    let expected = [("/x/a.rs", 2), ("/x/b.rs", 1), ("/x/c.rs", 1)];
    let expected = expected.map(|(p, n)| (PathBuf::from(p), n));
    let patch = edits::applied(&applied);
    assert_eq!(files(&patch), expected);
    assert_eq!(edits::names(&patch), "/x/a.rs, /x/b.rs, /x/c.rs");
    let proposed = "*** Begin Patch\n*** Update File: a.rs\n@@ fn x\n keep\n-old\n+new\n@@\n+end\n\
        *** Add File: n.rs\n+one\n+two\n*** Delete File: d.rs\n*** End Patch";
    let expected = [("a.rs", 4), ("n.rs", 2), ("d.rs", 0)];
    let expected = expected.map(|(p, n)| (PathBuf::from(p), n));
    assert_eq!(files(&edits::proposed(proposed)), expected);
    // A name cannot add lines of its own.
    let odd = edits::file("a\nb", What::Added, "x");
    assert_eq!(files(&odd), [("a?b".into(), 1)]);
    let long = edits::file("a", What::Added, &"line\n".repeat(20_000));
    let cut = edits::cut(long);
    assert!(cut.ends_with("+line\n") && cut.len() <= 64 * 1024);
}

#[test]
fn an_applied_patch_of_codex_replaces_the_proposed_one() {
    let format = Kind::Codex.format();
    let read = |record: Value| match format.decode(&record) {
        Decoded::Events(events) => events,
        _ => vec![],
    };
    let call = read(
        json!({"type": "response_item", "payload": {"type": "custom_tool_call",
        "call_id": "c", "name": "apply_patch",
        "input": "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** End Patch"}}),
    );
    let done = read(
        json!({"type": "event_msg", "payload": {"type": "patch_apply_end",
        "call_id": "c", "success": true,
        "changes": {"/x/a.rs": {"type": "update", "unified_diff": "@@ -7 +7 @@\n-x\n+y\n"}}}}),
    );
    assert!(matches!(&done[..], [Event::Edit { id, .. }] if id == "c"));
    let line = |at, events| Line {
        at,
        events: Some(events),
    };
    let all = build(&[line(0, call), line(1, done)]);
    assert_eq!(all.len(), 1);
    assert!(matches!(&all[0].body, Body::Tool { diff, .. } if diff.contains("@@ -7 +7 @@")));
}

#[test]
fn a_patch_of_codex_that_did_not_land_changed_nothing() {
    let format = Kind::Codex.format();
    let line = |at, record: Value| Line {
        at,
        events: match format.decode(&record) {
            Decoded::Events(events) => Some(events),
            _ => None,
        },
    };
    let call = || {
        line(
            0,
            json!({"type": "response_item", "payload": {"type": "custom_tool_call",
            "call_id": "c", "name": "apply_patch",
            "input": "*** Begin Patch\n*** Update File: a.rs\n@@\n-x\n+y\n*** End Patch"}}),
        )
    };
    let output = |text: &str| {
        line(
            2,
            json!({"type": "response_item", "payload":
            {"type": "custom_tool_call_output", "call_id": "c", "output": text}}),
        )
    };
    let files = |lines: &[Line]| crate::transcript::turns::files(&build(lines)).len();
    for good in [
        "Success. Updated the following files:\nM a.rs\n",
        "Exit code: 0\nWall time: 0 seconds\nOutput:\nSuccess. Updated\n",
        r#"{"output": "Success", "metadata": {"exit_code": 0}}"#,
    ] {
        assert_eq!(files(&[call(), output(good)]), 1, "{good}");
    }
    for bad in [
        "patch rejected by user",
        "Wall time: 0.1 seconds\naborted by user",
        "apply_patch verification failed: Failed to find expected lines",
        "Exit code: 1\nWall time: 0 seconds\nOutput:\nFailed to find expected lines\n",
        r#"{"output": "Failed", "metadata": {"exit_code": 1}}"#,
    ] {
        assert_eq!(files(&[call(), output(bad)]), 0, "{bad}");
    }
    let ends = [
        json!({"type": "event_msg", "payload": {"type": "patch_apply_end", "call_id": "c",
            "success": false, "changes": {"/x/a.rs": {"type": "update",
            "unified_diff": "@@ -7 +7 @@\n-x\n+y\n"}}}}),
        json!({"type": "event_msg", "payload": {"type": "item_completed", "item":
            {"type": "FileChange", "id": "c", "status": "declined", "changes": {}}}}),
    ];
    for end in ends {
        let all = [call(), line(1, end), output("It did not work")];
        assert_eq!(files(&all), 0);
        assert_eq!(build(&all).len(), 1);
    }
}
