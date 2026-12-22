//! Edits of a turn, and copying parts of it.
use super::*;
use crate::{
    app::{Part, ReviewAction},
    changes::{Report, load::Target, patch::Status},
    pages::Page,
    sync::Updates,
    transcript::turns::{Touched, Turn},
};

fn edit(id: &str, path: &str, new: bool, line: &str) -> [Value; 2] {
    let call = json!({"type": "assistant", "message": {"id": id, "content": [
        {"type": "tool_use", "id": id, "name": "Edit", "input": {"file_path": path}}]}});
    let done = if new {
        json!({"type": "create", "filePath": path, "content": format!("{line}\n")})
    } else {
        json!({"filePath": path, "structuredPatch": [{"oldStart": 7, "oldLines": 2,
            "newStart": 7, "newLines": 2, "lines": [" same", "-before", format!("+{line}")]}]})
    };
    let result = json!({"type": "user", "toolUseResult": done, "message": {"content": [
        {"type": "tool_result", "tool_use_id": id, "content": "done"}]}});
    [call, result]
}

fn failed(id: &str, path: &str) -> [Value; 2] {
    let [call, mut result] = edit(id, path, false, "never");
    result["message"]["content"][0]["is_error"] = true.into();
    [call, result]
}

fn work(root: &str) -> Vec<Value> {
    let mut all = vec![asks("first")];
    all.extend(edit("a", &format!("{root}/src/new.rs"), true, "made"));
    all.extend(edit("b", &format!("{root}/old.rs"), false, "once"));
    all.extend(failed("c", &format!("{root}/refused.rs")));
    all.extend(edit("d", &format!("{root}/src/new.rs"), false, "again"));
    all.push(says("e", "Done:\n\n```sh\n\tmake\n```"));
    all.push(asks("second"));
    all.extend(edit("f", "/elsewhere/x.rs", false, "outside"));
    all
}

#[test]
fn a_turn_ends_with_the_files_it_changed() {
    let all = bodies(Kind::Claude, &work("/r"));
    let changed: Vec<_> = all
        .iter()
        .filter_map(|b| match b {
            Body::Changed(files) => Some(files.clone()),
            _ => None,
        })
        .collect();
    let file = |path: &str, added, removed| Touched {
        path: path.into(),
        added,
        removed,
    };
    assert_eq!(
        changed[0],
        [file("/r/src/new.rs", 2, 1), file("/r/old.rs", 1, 1)]
    );
    assert_eq!(changed[1], [file("/elsewhere/x.rs", 1, 1)]);
    // The summary stands before the tokens and the next question.
    let at = |found: fn(&Body) -> bool| all.iter().position(found).unwrap();
    let first = at(|b| matches!(b, Body::Changed(_)));
    assert!(first < at(|b| matches!(b, Body::Total { .. })));
    // Keys keep the order, which the view searches.
    let entries = build(&lines(Kind::Claude, &work("/r")));
    assert!(entries.is_sorted_by(|a, b| a.key < b.key));
}

#[test]
fn the_edits_of_a_turn_are_one_patch_with_each_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let path = record_file(dir.path(), &work(root));
    let turn = Turn {
        path: path.clone(),
        kind: Kind::Claude,
        at: 0,
    };
    let patch = turn.patch(dir.path(), 1000, false).unwrap();
    let files: Vec<_> = patch
        .files
        .iter()
        .map(|f| f.path.to_str().unwrap())
        .collect();
    assert_eq!(files, ["src/new.rs", "old.rs"]);
    let new = &patch.files[0];
    assert_eq!((new.status, new.added, new.removed), (Status::Added, 2, 1));
    assert_eq!(new.hunks.len(), 2);
    assert_eq!(new.hunks[1].lines, 1..4);
    // The pairs of a later hunk point into the joined lines.
    assert_eq!(new.lines[2].pair, Some(3));
    assert!(!patch.truncated);
    // No file stands behind the edits, so there is nothing to unfold.
    assert!(patch.files.iter().all(|f| !f.unfolds()));
    assert!(turn.patch(dir.path(), 2, false).unwrap().truncated);
    // The same record is not read twice, and a changed one is.
    let shape = crate::changes::patch::shape::Shape::default();
    let target = Target::Turn(turn.clone());
    let report = Report::default();
    let first = report
        .load(dir.path(), &target, &shape, None)
        .unwrap()
        .unwrap();
    assert!(
        report
            .load(dir.path(), &target, &shape, Some(first.raw))
            .unwrap()
            .is_none()
    );
    append(&path, &asks("third"));
    assert!(
        report
            .load(dir.path(), &target, &shape, Some(first.raw))
            .unwrap()
            .is_some()
    );
    // A turn that is gone says so.
    fs::write(&path, "").unwrap();
    assert!(report.load(dir.path(), &target, &shape, None).is_err());
}

#[test]
fn a_click_on_a_file_opens_the_diff_of_the_turn_there() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = record_file(&root, &work(root.to_str().unwrap()));
    let mut app = opened(&path);
    let tree = app.current().tree.root.clone();
    let (x, y) = rendered_point(&mut app, "2 files changed", 100, 40);
    pointer_event(&mut app, (x, y), MouseEventKind::Down(MouseButton::Left));
    let all = screen(&mut app, 100, 40);
    assert!(all.contains("src/new.rs  +2 −1"), "{all}");
    let place = rendered_point(&mut app, "old.rs  +1 −1", 100, 40);
    pointer_event(&mut app, place, MouseEventKind::Down(MouseButton::Left));
    assert!(matches!(app.current().page(), Some(Page::Turn(turn)) if turn.at == 0));
    assert!(app.current().page().unwrap().save(app.current()).is_none());
    // The reader brings what is on screen.
    draw(&mut app, 100, 40);
    let mut updates = Updates::start();
    let target = app.current().page().unwrap().target().unwrap();
    wait_until(&mut app, &mut updates, |app| {
        app.diffs.get(&tree, &target).is_some()
    });
    let all = screen(&mut app, 100, 40);
    assert!(
        all.contains("once") && all.contains("Edits of one turn"),
        "{all}"
    );
    assert!(!all.contains("never") && !all.contains("Viewed"), "{all}");
    let tab = app.current().active.unwrap();
    let menu = app.diff_menu(tab, None);
    assert!(
        !menu
            .iter()
            .any(|(_, a)| matches!(a, Action::Review(ReviewAction::Viewed(..))))
    );
}

#[test]
fn messages_code_and_output_can_be_taken_one_by_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = record_file(dir.path(), &work("/r"));
    let mut app = opened(&path);
    screen(&mut app, 100, 60);
    let copies: Vec<_> = app
        .layout
        .targets
        .iter()
        .filter_map(|(_, a)| match a {
            Action::Read(ReadAction::Copy(Some((_, key, part)))) => Some((*key, *part)),
            _ => None,
        })
        .collect();
    let view = app.transcripts.get(&path).unwrap();
    let texts: Vec<_> = copies
        .iter()
        .map(|&(key, part)| view.part(key, part).unwrap())
        .collect();
    let texts: Vec<_> = texts.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(
        texts,
        ["first", "Done:\n\n```sh\n\tmake\n```", "\tmake\n", "second"]
    );
    // The menu of the call has its output and its patch.
    let (x, y) = rendered_point(&mut app, "/r/old.rs", 100, 60);
    let Some(Action::Read(ReadAction::Fold(tab, key))) = app.layout.hit((x, y).into()) else {
        panic!("Not a tool call");
    };
    let view = app.transcripts.get(&path).unwrap();
    let names: Vec<_> = view
        .menu(tab, key)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        names,
        [
            "Unfold",
            "Copy output",
            "Copy as patch",
            "Copy turn",
            "Changes of this turn"
        ]
    );
    assert_eq!(view.part(key, Part::Output).unwrap().0, "done");
    assert!(
        view.part(key, Part::Edit)
            .unwrap()
            .0
            .starts_with("diff --git a//r/old.rs")
    );
    assert!(view.part(key, Part::Message).is_err());
}

#[test]
fn edits_of_white_space_only_can_be_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let mut all = vec![asks("first")];
    all.extend(edit("a", "/r/a.rs", false, "  before"));
    // A later edit further up in the same file.
    let mut second = edit("b", "/r/a.rs", false, "after");
    second[1]["toolUseResult"]["structuredPatch"][0]["oldStart"] = 2.into();
    second[1]["toolUseResult"]["structuredPatch"][0]["newStart"] = 2.into();
    all.extend(second);
    let turn = Turn {
        path: record_file(dir.path(), &all),
        kind: Kind::Claude,
        at: 0,
    };
    let changed = |space| {
        let patch = turn.patch(dir.path(), 1000, space).unwrap();
        (patch.files.len(), patch.files[0].hunks.len())
    };
    assert_eq!(changed(false), (1, 2));
    assert_eq!(changed(true), (1, 1));
}
