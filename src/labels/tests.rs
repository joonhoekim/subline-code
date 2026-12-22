use super::*;
use crate::testing::*;
use std::ffi::OsStr;

fn text(name: &str, note: &str) -> Edit {
    Edit::Text {
        name: name.into(),
        note: note.into(),
    }
}

/// What the background reader does, once.
fn sync(app: &mut App) -> bool {
    let job = LabelsJob::visible(app).unwrap();
    LabelsJob::apply(job.read(), app)
}

fn window(root: &Path, state: &Path) -> App {
    let mut app = App::new(vec![root.into()]).unwrap();
    app.labels.dir = Some(state.into());
    app
}

#[test]
fn a_name_and_a_note_reach_every_window_and_stay_after_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (root, state) = (base.join("repo"), base.join("state"));
    fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let mut one = window(&root, &state);
    let mut two = window(&root, &state);
    draw(&mut one, 120, 24);
    one.act(Action::Worktrees(crate::app::WorktreeAction::Name(0)))
        .unwrap();
    draw(&mut one, 120, 24);
    for c in "Billing".chars() {
        key(&mut one, Key::Char(c));
    }
    key(&mut one, Key::Tab);
    for c in "ask Kim".chars() {
        key(&mut one, Key::Char(c));
    }
    key(&mut one, Key::Enter);
    let shown = screen(&mut one, 120, 24).join("\n");
    assert!(
        shown.contains("─ Billing") || shown.contains("› Billing"),
        "{shown}"
    );
    assert!(shown.contains("Billing · ask Kim"), "{shown}");
    sync(&mut one);
    assert!(sync(&mut two));
    assert_eq!(two.worktree_name(0), "Billing");
    assert!(!sync(&mut two), "the same file is not read again");

    // Each window changes another part, and neither loses the other's.
    let other = base.join("other");
    one.labels.edit(&other, text("Other", ""));
    two.labels.edit(&root, Edit::Used(7));
    sync(&mut one);
    sync(&mut two);
    sync(&mut one);
    assert_eq!(one.labels.name(&other), Some("Other"));
    assert_eq!(one.labels.used(&root), 7);
    assert_eq!(one.labels.note(&root), Some("ask Kim"));
    let mut later = window(&root, &state);
    sync(&mut later);
    assert_eq!(later.worktree_name(0), "Billing");
}

#[test]
fn the_name_of_the_branch_is_no_name_of_its_own() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 60, 12);
    app.act(Action::Worktrees(WorktreeAction::Name(0))).unwrap();
    app.handle(Event::Paste("main\n".into())).unwrap();
    draw(&mut app, 60, 12);
    click_at(&mut app, Action::Submit, 60, 12);
    assert_eq!(app.labels.name(&root), None);
    app.trees[0].tree.branch = "next".into();
    assert_eq!(app.worktree_name(0), "next");
}

fn click_at(app: &mut App, target: Action, width: u16, height: u16) {
    let mut points = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let point = points
        .find(|p| app.layout.hit((*p).into()) == Some(target))
        .expect("visible action");
    pointer_event(app, point, MouseEventKind::Down(MouseButton::Left));
}

#[test]
fn a_file_that_cannot_be_read_stays_and_is_reported() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    save(&state, &vec![(base.clone(), text("Kept", ""))], 0).unwrap();
    fs::write(state.join(FILE.name), "not a list").unwrap();
    let mut app = window(&base, &state);
    app.labels.edit(&base, text("Mine", ""));
    assert!(sync(&mut app));
    assert!(app.error.as_ref().unwrap().contains("names and notes"));
    assert_eq!(app.labels.name(&base), Some("Mine"));
    assert_eq!(fs::read(state.join(FILE.name)).unwrap(), b"not a list");
}

#[test]
fn entries_of_folders_that_are_gone_leave_in_time_but_never_a_note() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let gone = |name: &str| temp.path().join(name);
    let odd = temp.path().join(OsStr::from_bytes(b"\xff"));
    let start = vec![
        (gone("used"), Edit::Used(1)),
        (gone("noted"), text("", "why")),
        (odd.clone(), text("Odd", "")),
    ];
    assert_eq!(save(&state, &start, KEPT).unwrap().len(), 3);
    let later = save(&state, &vec![], KEPT + 1).unwrap();
    assert_eq!(later.len(), 2);
    assert_eq!(load(&state).unwrap(), later);
    assert_eq!(later[&odd].name, "Odd");
}

#[test]
fn passing_a_worktree_is_no_use_of_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.note_visit();
    app.note_visit();
    assert_eq!(app.labels.used(&root), 0);
    app.labels.visit.as_mut().unwrap().1 = Instant::now().checked_sub(VISIT).unwrap();
    app.note_visit();
    assert!(app.labels.used(&root) > 0);
}

#[test]
fn a_name_waits_for_a_file_that_cannot_be_written_and_is_kept_then() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    save(&state, &vec![], 0).unwrap();
    fs::write(state.join(FILE.name), "not a list").unwrap();
    let mut app = window(&base, &state);
    app.labels.edit(&base, text("Mine", ""));
    sync(&mut app);
    assert!(app.error.take().is_some());
    app.labels.edit(&base, Edit::Used(3));
    sync(&mut app);
    assert_eq!(app.error, None, "it is said once");
    app.labels.edit(&base, text("Newer", ""));
    sync(&mut app);
    assert!(app.error.take().is_some(), "but again for new text");
    assert_eq!(app.labels.edits.len(), 2);
    fs::remove_file(state.join(FILE.name)).unwrap();
    app.labels.failed = None;
    sync(&mut app);
    let kept = load(&state).unwrap();
    assert_eq!((&*kept[&base].name, kept[&base].used), ("Newer", 3));
}

#[test]
fn what_a_newer_version_wrote_stays_in_the_file() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    save(&state, &vec![], 0).unwrap();
    let path = temp.path().join("tree");
    let list = serde_json::json!([{"path": path, "used": 1, "colour": "red"}]);
    fs::write(state.join(FILE.name), list.to_string()).unwrap();
    save(&state, &vec![(path, text("Mine", ""))], 0).unwrap();
    let bytes = fs::read(state.join(FILE.name)).unwrap();
    let list: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(list[0]["colour"], "red");
    assert_eq!(list[0]["name"], "Mine");
}
