use super::*;
use crate::{
    Action, Page, Panel,
    app::WorktreeAction,
    dock::{Dock, Edge},
    sessions::Session,
    ui, workspace,
};
use ratatui::{Terminal, backend::TestBackend};
use std::{
    fs,
    os::unix::{fs::symlink, net::UnixListener},
};

fn diff_page(id: i64) -> Page {
    Page::Diff(format!("example-{id}.txt").as_str().into())
}

fn named(name: &str) -> Key {
    Key::resolve(Some(name.as_ref()), Some("ignored".as_ref()))
        .unwrap()
        .unwrap()
}

fn open(dir: &Path, name: &str, app: &mut App) -> Store {
    Store::open_in(dir, named(name), app, None).unwrap()
}

fn contents(store: &Store) -> String {
    fs::read_to_string(store.dir.path().join("layout.json")).unwrap()
}

fn draw(app: &mut App) {
    Terminal::new(TestBackend::new(140, 32))
        .unwrap()
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
}

fn row(root: &Path, id: u64, identity: Option<&str>) -> Session {
    Session {
        id,
        parent: None,
        identity: identity.map(str::to_owned),
        ports: vec![],
        name: "example".into(),
        title: "private session title".into(),
        note: "private note".into(),
        dir: Some(root.into()),
        depth: 0,
        agent_program: None,
        away: false,
        agents: vec![],
        windows: 0,
        activity: wire::activity::Display::direct(wire::SessionId(id), None),
    }
}

#[test]
fn keys_reject_paths_and_separate_local_hosts() {
    for name in [
        "",
        "..",
        "../test",
        "/tmp/file",
        "a/b",
        "a\\b",
        "--window",
        "a\n",
        &"x".repeat(65),
    ] {
        assert!(Key::resolve(Some(name.as_ref()), None).is_err());
    }
    assert_eq!(
        Key::resolve(None, Some("desk".as_ref())).unwrap(),
        Some(named("desk"))
    );
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("sock");
    assert!(Key::local(&socket, 1).is_none());
    let _server = UnixListener::bind(&socket).unwrap();
    let _other = UnixListener::bind(dir.path().join("other")).unwrap();
    let first = Key::local(&socket, 1).unwrap();
    assert_eq!(Key::local(&socket, 1), Some(first));
    assert_ne!(Key::local(&socket, 1), Key::local(&socket, 2));
    assert_ne!(
        Key::local(&socket, 1),
        Key::local(&dir.path().join("other"), 1)
    );
}

#[test]
fn independent_windows_lock_their_own_private_files() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let new = || App::new(vec![dir.path().to_owned()]).unwrap();
    let mut a = new();
    let mut b = new();
    let mut left = open(&state, "left", &mut a);
    let mut right = open(&state, "right", &mut b);
    assert!(Store::open_in(&state, named("left"), &mut b, None).is_err());
    a.widths = [Some(18), None];
    b.widths = [None, Some(35)];
    left.save(&mut a).unwrap();
    right.save(&mut b).unwrap();
    let path = left.dir.path().join("layout.json");
    assert_eq!(left.dir.path().metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
    let inode = path.metadata().unwrap().ino();
    left.save(&mut a).unwrap();
    assert_eq!(path.metadata().unwrap().ino(), inode);
    a.wide = true;
    left.save(&mut a).unwrap();
    assert_ne!(path.metadata().unwrap().ino(), inode);
    drop((left, right));
    let mut first = new();
    let mut second = new();
    open(&state, "left", &mut first);
    open(&state, "right", &mut second);
    assert_eq!(first.widths, a.widths);
    assert_eq!(second.widths, b.widths);
    assert!(first.wide && !second.wide);
}

#[test]
fn round_trip_restores_tabs_selection_scroll_and_nested_split_after_root_reordering() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let a = dir.join("a");
    let b = dir.join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let state = dir.join("state");
    let path = b.join("file");
    fs::write(&path, "private text\n".repeat(100)).unwrap();
    let mut app = App::new(vec![a.clone(), b.clone()]).unwrap();
    let mut store = open(&state, "desk", &mut app);
    app.current_mut().open(diff_page(7));
    app.switch(1).unwrap();
    app.focus_right = true;
    app.widths = [Some(22), Some(32)];
    app.collapsed.insert(a.clone());
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.folded_changes.insert("child".into());
    w.set_change_tree(true);
    let fold =
        crate::changes::view::Fold::Directory(crate::changes::Kind::Committed, "child/src".into());
    w.change_folds.insert(fold.clone());
    w.open(diff_page(5));
    w.open(Page::Diff("change".into()));
    w.open(Page::File(path.clone()));
    w.place(1, 2, Some(Edge::Right)).unwrap();
    w.place(0, 1, Some(Edge::Top)).unwrap();
    w.dock.as_mut().unwrap().resize(&[1], 375);
    w.select(2);
    let dock = w.dock.clone();
    app.load().unwrap();
    app.scroll(25);
    app.current().files.preview().unwrap().toggle_wrap();
    store.save(&mut app).unwrap();
    assert!(!contents(&store).contains("private text"));
    drop(store);

    let mut next = App::new(vec![b, a.clone()]).unwrap();
    open(&state, "desk", &mut next);
    assert_eq!(next.selected, 0);
    assert_eq!(next.widths, app.widths);
    assert!(next.focus_right && next.collapsed.contains(&a));
    let w = next.current();
    assert!(w.folded_changes.contains(Path::new("child")));
    assert!(w.change_tree && w.change_folds.contains(&fold));
    assert_eq!(w.panel, Panel::Changes);
    assert_eq!(w.dock, dock);
    assert_eq!(w.page(), Some(&Page::File(path)));
    assert_eq!(w.files.top(), 25);
    assert!(w.files.preview().unwrap().view().wrap);
    assert_eq!(w.tabs[1].page, Page::Diff("change".into()));
    assert_eq!(next.trees[1].page(), Some(&diff_page(7)));
    draw(&mut next);
    assert_eq!(next.layout.geometry.panes.len(), 3);
}

#[test]
fn split_groups_restore_their_own_tabs_and_replace_a_missing_visible_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let file = root.join("temporary");
    fs::write(&file, "temporary").unwrap();
    let mut first = App::new(vec![root.clone()]).unwrap();
    let mut store = open(&state, "groups", &mut first);
    let w = first.current_mut();
    for i in 0..3 {
        w.open(diff_page(i));
    }
    w.place(0, 2, Some(Edge::Right)).unwrap();
    w.open(Page::File(file.clone()));
    store.save(&mut first).unwrap();
    drop(store);

    let groups = |app: &App| {
        app.current()
            .tabs
            .iter()
            .map(|t| t.group)
            .collect::<Vec<_>>()
    };
    let mut next = App::new(vec![root.clone()]).unwrap();
    open(&state, "groups", &mut next);
    assert_eq!(groups(&next), [3, 2, 2, 3]);
    assert_eq!(next.current().active, Some(3));
    assert_eq!(next.current().dock, first.current().dock);

    fs::remove_file(file).unwrap();
    let mut last = App::new(vec![root]).unwrap();
    open(&state, "groups", &mut last);
    assert_eq!(groups(&last), [0, 2, 2]);
    assert_eq!(last.current().page(), Some(&diff_page(0)));
    draw(&mut last);
    let panes = &last.layout.geometry.panes;
    assert_eq!(panes.len(), 2);
    assert_eq!((panes[0].tab, panes[1].tab), (2, 0));
}

#[test]
fn legacy_hidden_tabs_follow_focus_or_the_first_pane_in_overview() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let mut app = App::new(vec![root.clone()]).unwrap();
    let mut store = open(&state, "legacy", &mut app);
    let w = app.current_mut();
    for i in 0..3 {
        w.open(diff_page(i));
    }
    w.place(0, 2, Some(Edge::Right)).unwrap();
    store.save(&mut app).unwrap();
    let path = store.dir.path().join("layout.json");
    let mut data: serde_json::Value = serde_json::from_str(&contents(&store)).unwrap();
    drop(store);
    data["trees"][0]["view"]
        .as_object_mut()
        .unwrap()
        .remove("groups");
    for (active, group) in [(Some(0), 0), (None, 2)] {
        data["trees"][0]["view"]["active"] = serde_json::json!(active);
        fs::write(&path, data.to_string()).unwrap();
        let mut next = App::new(vec![root.clone()]).unwrap();
        open(&state, "legacy", &mut next);
        assert_eq!(next.current().active, active);
        assert_eq!(next.current().tabs[1].group, group);
        assert_eq!(next.current().dock, app.current().dock);
    }
    for bad in [vec![0], vec![0, 3, 2], vec![0, 1, 2], vec![2, 2, 2]] {
        data["trees"][0]["view"]["groups"] = serde_json::json!(bad);
        fs::write(&path, data.to_string()).unwrap();
        assert!(Store::open_in(&state, named("legacy"), &mut app, None).is_err());
    }
}

#[test]
fn missing_or_escaped_files_are_pruned_without_losing_other_panes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let root = dir.join("root");
    fs::create_dir(&root).unwrap();
    let state = dir.join("state");
    let mut app = App::new(vec![root.clone()]).unwrap();
    let mut store = open(&state, "desk", &mut app);
    for name in ["missing", "link", "escape", "ok"] {
        fs::write(root.join(name), name).unwrap();
        app.current_mut().open(Page::File(root.join(name)));
    }
    for i in (0..3).rev() {
        app.current_mut()
            .place(i, i + 1, Some(Edge::Right))
            .unwrap();
    }
    store.save(&mut app).unwrap();
    fs::remove_file(root.join("missing")).unwrap();
    fs::remove_file(root.join("link")).unwrap();
    fs::write(dir.join("secret"), "outside").unwrap();
    symlink(dir.join("secret"), root.join("link")).unwrap();
    let json = contents(&store).replace("escape", "../secret");
    fs::write(store.dir.path().join("layout.json"), json).unwrap();
    drop(store);
    let mut next = App::new(vec![root.clone()]).unwrap();
    open(&state, "desk", &mut next);
    assert_eq!(next.current().tabs.len(), 1);
    assert_eq!(next.current().dock, Some(Dock::Tab(0)));
    assert_eq!(next.current().page(), Some(&Page::File(root.join("ok"))));
}

#[test]
fn only_a_matching_daemon_row_restores_a_preview_and_never_input() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let new = || App::new(vec![root.clone()]).unwrap();
    let mut app = new();
    let mut store = open(&state, "desk", &mut app);
    let live = row(&root, 42, Some("birth"));
    app.update(Ok(vec![live.clone(), row(&root, 99, None)]));
    let w = app.current_mut();
    w.open(Page::Conversation(workspace::Record {
        session: "private name".into(),
        transcript: Some("private transcript".into()),
        resume: None,
        cwd: None,
        at: 123,
    }));
    w.open(Page::Terminal(99));
    w.open(diff_page(1));
    w.open(Page::Terminal(42));
    w.place(2, 3, Some(Edge::Left)).unwrap();
    w.select(3);
    app.attached = true;
    app.focus_session = Some(42);
    store.save(&mut app).unwrap();
    assert!(!contents(&store).contains("private"));
    drop(store);

    let mut edited = new();
    open(&state, "desk", &mut edited);
    edited.current_mut().open(diff_page(2));
    edited.update(Ok(vec![live.clone()]));
    assert_eq!(edited.current().page(), Some(&diff_page(2)));
    assert_eq!(edited.current().tabs.len(), 2);

    for rows in [
        vec![],
        vec![row(&root, 42, None)],
        vec![row(&root, 42, Some("reused"))],
        vec![row(&root, 55, Some("birth"))],
    ] {
        let mut next = new();
        open(&state, "desk", &mut next);
        assert_eq!(next.terminal(), None);
        next.update(Ok(rows));
        next.update(Ok(vec![live.clone()]));
        assert_eq!(next.current().tabs.len(), 1);
        assert_eq!(next.current().page(), Some(&diff_page(1)));
    }
    let mut next = new();
    let mut reopened = open(&state, "desk", &mut next);
    next.update(Err("offline".into()));
    reopened.save(&mut next).unwrap();
    next.update(Ok(vec![live]));
    draw(&mut next);
    assert_eq!(next.terminal(), Some(42));
    assert_eq!(next.layout.geometry.panes.len(), 2);
    assert!(!next.attached && !next.focus_after_layout());
    next.act(Action::Worktrees(WorktreeAction::Switch(0)))
        .unwrap();
    assert!(!next.focus_after_layout());
    next.handle(crossterm::event::Event::Paste("do not send".into()))
        .unwrap();
    assert!(!next.attached && next.focus_session.is_none());
    next.update(Ok(vec![row(&root, 42, Some("recycled"))]));
    assert_eq!(next.current().page(), Some(&diff_page(1)));
    assert!(!next.attached && next.focus_session.is_none());
}

#[test]
fn legacy_task_tabs_are_pruned_without_losing_the_other_pane() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let mut app = App::new(vec![tmp.path().into()]).unwrap();
    let mut store = open(&state, "test", &mut app);
    app.current_mut().open(diff_page(1));
    app.current_mut().open(diff_page(2));
    app.current_mut().place(0, 1, Some(Edge::Left)).unwrap();
    store.save(&mut app).unwrap();
    let path = store.dir.path().join("layout.json");
    let mut data: serde_json::Value = serde_json::from_str(&contents(&store)).unwrap();
    drop(store);
    let tree = &mut data["trees"][0];
    tree["show_activity"] = true.into();
    tree["view"]["tabs"][1]["page"] = serde_json::json!({"Task": 42});
    fs::write(path, data.to_string()).unwrap();
    let mut next = App::new(vec![tmp.path().into()]).unwrap();
    let _store = open(&state, "test", &mut next);
    assert_eq!(next.current().tabs.len(), 1);
    assert_eq!(next.current().page(), Some(&diff_page(1)));
    assert_eq!(next.current().dock, Some(Dock::Tab(0)));
}

#[test]
fn malformed_layouts_cannot_partially_restore_or_replace_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let state = tmp.path().join("state");
    let mut app = App::new(vec![tmp.path().into()]).unwrap();
    let mut store = open(&state, "test", &mut app);
    app.widths = [Some(21), None];
    app.current_mut().open(diff_page(1));
    store.save(&mut app).unwrap();
    let path = store.dir.path().join("layout.json");
    let json = contents(&store);
    drop(store);
    app.widths = [None, None];
    for invalid in [
        "{".to_owned(),
        json.replace("\"version\":1", "\"version\":2"),
        json.replace("\"Tab\":0", "\"Tab\":999"),
        "x".repeat(FILE.limit as usize + 1),
    ] {
        fs::write(&path, &invalid).unwrap();
        assert!(Store::open_in(&state, named("test"), &mut app, None).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        assert_eq!(app.widths, [None, None]);
    }
    fs::remove_file(&path).unwrap();
    symlink(tmp.path().join("no-file"), &path).unwrap();
    assert!(Store::open_in(&state, named("test"), &mut app, None).is_err());
}

#[test]
fn offline_saves_preserve_verified_sessions_without_reconnecting_or_adopting_new_ids() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let new = || App::new(vec![root.clone()]).unwrap();
    let live = row(&root, 7, Some("birth"));
    let mut first = new();
    let mut store = open(&state, "desk", &mut first);
    first.update(Ok(vec![live.clone()]));
    first.current_mut().open(Page::Terminal(7));
    first.update(Err("offline".into()));
    first.update(Err("still offline".into()));
    store.save(&mut first).unwrap();
    assert!(contents(&store).contains("birth"));
    first.update(Ok(vec![live.clone()]));
    assert!(first.current().session(7).is_none());
    assert!(!first.attached && first.focus_session.is_none());
    store.save(&mut first).unwrap();
    drop(store);

    let mut second = new();
    let mut store = open(&state, "desk", &mut second);
    second.update(Ok(vec![live.clone()]));
    assert_eq!(second.terminal(), Some(7));
    second.update(Err("offline".into()));
    store.save(&mut second).unwrap();
    drop(store);
    let mut third = new();
    let mut store = open(&state, "desk", &mut third);
    third.update(Ok(vec![live]));
    assert_eq!(third.terminal(), Some(7));
    assert!(!third.attached && third.focus_session.is_none());
    third.update(Err("offline".into()));
    third.update(Ok(vec![row(&root, 7, Some("replacement"))]));
    assert_eq!(third.terminal(), None);
    store.save(&mut third).unwrap();
    assert!(!contents(&store).contains("Terminal"));
}

#[test]
fn shared_folder_wins_but_an_isolated_folder_list_keeps_the_saved_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let a = root.join("one");
    let b = root.join("two");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let new = || App::new(vec![a.clone(), b.clone()]).unwrap();
    let mut first = new();
    first.current_mut().open(diff_page(1));
    first.switch(1).unwrap();
    first.current_mut().open(diff_page(2));
    open(&state, "desk", &mut first).save(&mut first).unwrap();
    for (shared, preferred, expected) in [(true, Some(0), 0), (true, None, 1), (false, Some(0), 1)]
    {
        let mut next = new();
        next.shared = shared;
        Store::open_in(&state, named("desk"), &mut next, preferred).unwrap();
        assert_eq!(next.selected, expected);
        assert_eq!(next.current().page(), Some(&diff_page(1 + expected as i64)));
    }
}

#[test]
fn absent_roots_keep_their_views_without_being_added_to_the_catalog() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let state = root.join("state");
    let a = root.join("one");
    let b = root.join("two");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let new = || App::new(vec![a.clone(), b.clone()]).unwrap();
    let mut first = new();
    first.trees[1].open(diff_page(17));
    first.trees[1].panel = Panel::Agents;
    first.collapsed.insert(b.clone());
    open(&state, "desk", &mut first).save(&mut first).unwrap();

    let mut partial = App::new(vec![a.clone()]).unwrap();
    let mut store = open(&state, "desk", &mut partial);
    assert_eq!(partial.roots, std::slice::from_ref(&a));
    partial.current_mut().open(diff_page(3));
    store.save(&mut partial).unwrap();
    partial.replace_catalog(vec![], vec![]).unwrap();
    store.save(&mut partial).unwrap();
    drop(store);

    let mut next = new();
    open(&state, "desk", &mut next);
    assert_eq!(next.trees[0].page(), Some(&diff_page(3)));
    assert_eq!(next.trees[1].page(), Some(&diff_page(17)));
    assert_eq!(next.trees[1].panel, Panel::Agents);
    assert!(next.collapsed.contains(&b));
}
