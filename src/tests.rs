use super::*;
use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::{Terminal, backend::TestBackend};
use std::{fs, path::Path, process::Command};

fn draw(app: &mut App, width: u16, height: u16) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
}
fn key(app: &mut App, code: Key) {
    assert!(
        app.handle(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
            .unwrap()
    );
}
fn click(app: &mut App, target: Action) {
    let p = (0..24)
        .flat_map(|row| (0..120).map(move |column| (column, row)))
        .find(|p| app.layout.hit((*p).into()) == Some(target))
        .expect("visible action");
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle(Event::Mouse(MouseEvent {
            kind,
            column: p.0,
            row: p.1,
            modifiers: KeyModifiers::NONE,
        }))
        .unwrap();
    }
    draw(app, 120, 24);
}
fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn switching_trees_restores_tabs_and_inspectors_by_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let main = base.join("atlas");
    let topic = base.join("topic");
    git(&base, &["init", "-b", "main", "atlas"]);
    fs::write(main.join("file"), "initial\n").unwrap();
    git(&main, &["add", "file"]);
    git(&main, &["commit", "--no-gpg-sign", "-m", "initial"]);
    git(&main, &["worktree", "add", "-b", "feature", "../topic"]);
    fs::write(main.join("file"), "main only\n").unwrap();
    fs::write(topic.join("file"), "topic only\n").unwrap();
    let mut app = App::new(vec![topic.clone(), main.clone()]).unwrap();
    assert_eq!(app.trees.len(), 2);
    assert_eq!(app.selected, 1);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Open(0));
    click(&mut app, Action::Select(Panel::Changes));
    click(&mut app, Action::Open(0));
    assert_eq!(app.current().tabs.len(), 2);
    assert!(app.diff.iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Switch(0));
    assert!(app.current().tabs.is_empty());
    assert_eq!(app.current().panel, Panel::Files);
    assert!(app.diff.is_empty());
    click(&mut app, Action::Open(0));
    click(&mut app, Action::Select(Panel::Agents));
    click(&mut app, Action::Switch(1));
    assert_eq!(app.current().panel, Panel::Changes);
    assert_eq!(app.current().active, Some(1));
    assert!(app.diff.iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Tab(0));
    assert_eq!(
        app.current().files.path(),
        Some(topic.join("file").as_path())
    );
    click(&mut app, Action::Tab(1));
    click(&mut app, Action::Close);
    assert_eq!(app.current().tabs.len(), 1);
    git(&main, &["worktree", "add", "-b", "extra", "../extra"]);
    key(&mut app, Key::Char('r'));
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, topic);
    assert_eq!(app.current().tabs.len(), 1);
    click(&mut app, Action::Switch(0));
    assert_eq!(app.current().panel, Panel::Agents);
    assert_eq!(
        app.current().files.path(),
        Some(main.join("file").as_path())
    );
    key(&mut app, Key::Char('3'));
    key(&mut app, Key::Enter);
    assert!(app.diff.iter().any(|s| s == "+main only"));
}

#[test]
fn empty_window_can_start_adding_a_project() {
    let mut app = App::new(vec![]).unwrap();
    app.shared = true;
    draw(&mut app, 120, 24);
    key(&mut app, Key::Char('p'));
    assert!(app.project.is_some());
    key(&mut app, Key::Esc);
    assert!(app.project.is_none());
    click(&mut app, Action::Project);
    assert!(app.project.is_some());
}

#[test]
fn hide_workbench_hosts_but_keep_member_sessions() {
    use sessions::is_workbench;
    assert!(is_workbench("slc-view-123-1", None));
    assert!(is_workbench("shell", Some("/bin/subline-code")));
    assert!(!is_workbench("slc-member-R4", Some("/bin/slc")));
    assert!(!is_workbench("shell", Some("bash")));
}

#[test]
fn terminal_focus_and_reports_follow_their_own_worktree() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().canonicalize().unwrap();
    let b = a.join("b");
    fs::create_dir(&b).unwrap();
    let mut app = App::new(vec![a.clone(), b.clone()]).unwrap();
    let agent = |p: &Path| subline_terminal_proto::Agent {
        transcript: Some("chat.jsonl".into()),
        resume: None,
        cwd: Some(p.to_string_lossy().into()),
        at_ms: 1,
    };
    app.update(Ok(vec![Session {
        id: 7,
        parent: None,
        name: "layout".into(),
        title: String::new(),
        dir: Some(a.clone()),
        agents: vec![agent(&a), agent(&b)],
        activity: None,
        note: String::new(),
        depth: 0,
        windows: 0,
    }]));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Select(Panel::Agents));
    click(&mut app, Action::Open(0));
    assert_eq!(app.terminal(), Some(7));
    assert_eq!(app.focus_session, Some(7));
    app.detach();
    let body = app.layout.body;
    pointer_event(
        &mut app,
        (body.x, body.y),
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.focus_session, Some(7));
    app.detach();
    assert!(!app.attached);
    app.handle(Event::Paste("qn".into())).unwrap();
    app.attached = true;
    click(&mut app, Action::Switch(1));
    assert!(!app.attached);
    assert_eq!(app.current().history.len(), 1);
    assert!(app.current().sessions.is_empty());
    click(&mut app, Action::Select(Panel::Agents));
    click(&mut app, Action::Open(0));
    assert!(matches!(app.current().page(), Some(Page::Conversation(_))));
    click(&mut app, Action::Switch(0));
    assert_eq!(app.terminal(), Some(7));
    assert_eq!(app.focus_session, Some(7));
    assert!(!app.attached);
    app.attached = true;
    let paths = vec![b.clone(), a.clone()];
    app.replace_catalog(paths.clone(), projects::discover(&paths))
        .unwrap();
    assert!(app.attached);
    assert_eq!(app.current().tree.root, a);
    assert_eq!(app.terminal(), Some(7));
    let reports = app.reports.clone();
    app.update(Err("offline".into()));
    assert!(!app.attached);
    assert!(app.interrupted);
    key(&mut app, Key::Char('q'));
    key(&mut app, Key::Esc);
    app.update(Ok(reports));
    assert!(app.current().session(7).is_none());
    click(&mut app, Action::Open(0));
    assert_eq!(app.focus_session, Some(7));
    app.attached = true;
    app.replace_catalog(vec![], vec![]).unwrap();
    assert!(!app.attached);
    assert!(app.interrupted);
    assert_eq!(app.focus_session, None);
    key(&mut app, Key::Char('q'));
    draw(&mut app, 120, 24);
}

#[test]
fn agents_keep_tasks_sessions_and_history_distinct_across_updates() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let other = root.join("other");
    fs::create_dir(&other).unwrap();
    let mut app = App::new(vec![root.clone(), other]).unwrap();
    app.update(Ok(vec![Session {
        id: 9,
        parent: None,
        name: "worker".into(),
        title: String::new(),
        dir: Some(root),
        agents: vec![],
        activity: None,
        note: String::new(),
        depth: 0,
        windows: 0,
    }]));
    let card = |id, state: &str| tasks::Card {
        id,
        title: format!("Goal {id}"),
        state: state.into(),
        detail: vec!["Which branch?".into()],
    };
    let w = app.current_mut();
    w.history.push(workspace::Record {
        session: "earlier".into(),
        transcript: None,
        at: 0,
    });
    assert!(w.update_board(Ok(vec![card(9, "waiting"), card(8, "running")])));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Select(Panel::Agents));
    key(&mut app, Key::Enter);
    assert_eq!(app.current().page(), Some(&Page::Task(9)));
    let answered = vec![card(8, "waiting"), card(9, "answered")];
    assert!(app.current_mut().update_board(Ok(answered.clone())));
    assert!(!app.current_mut().update_board(Ok(answered)));
    assert_eq!(app.current().agent, 1);
    key(&mut app, Key::Enter);
    assert_eq!(app.current().tabs.len(), 1);
    assert!(!app.attached);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Open(2));
    assert_eq!(app.terminal(), Some(9));
    click(&mut app, Action::Open(3));
    assert!(matches!(app.current().page(), Some(Page::Conversation(_))));
    click(&mut app, Action::Switch(1));
    assert!(app.current().tasks.is_empty());
}

#[test]
fn narrow_task_detail_wraps_and_scrolls_to_the_last_line_offline() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().to_owned()]).unwrap();
    let card = tasks::Card {
        id: 5,
        title: "Measure".into(),
        state: "review".into(),
        detail: vec![
            "東京".repeat(55),
            "Evidence".into(),
            "slc task accept R1 'NOTE'".into(),
        ],
    };
    app.current_mut().update_board(Ok(vec![card]));
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('a'));
    draw(&mut app, 44, 10);
    key(&mut app, Key::Enter);
    draw(&mut app, 44, 10);
    assert!(app.layout.task_end > 0);
    for _ in 0..5 {
        key(&mut app, Key::PageDown);
    }
    let mut terminal = Terminal::new(TestBackend::new(44, 10)).unwrap();
    terminal
        .draw(|frame| app.layout = ui::draw(frame, &app))
        .unwrap();
    // A command can wrap anywhere. Read only the task pane in display order.
    let text: String = app
        .layout
        .body
        .positions()
        .map(|p| terminal.backend().buffer()[p].symbol())
        .collect();
    assert!(text.contains("Evidence"));
    assert!(text.contains("slc task"));
    assert!(text.contains("accept R1 'NOTE'"));
    assert!(text.contains("review"));
    let area = app.layout.body;
    app.handle(Event::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: area.x,
        row: area.y,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
    assert!(app.current().tabs[0].top < app.layout.task_end);
}

#[test]
fn narrow_layout_follows_focus_and_pauses_hidden_input() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().to_owned()]).unwrap();
    for width in [44, 64, 74, 80, 99, 100, 120] {
        app.focus_right = false;
        draw(&mut app, width, 10);
        assert!(!app.layout.left.is_empty());
        assert_eq!(app.layout.right.is_empty(), width < 100);
        key(&mut app, Key::Tab);
        draw(&mut app, width, 10);
        assert!(!app.layout.right.is_empty());
        assert_eq!(app.layout.left.is_empty(), width < 100);
    }
    app.attached = true;
    draw(&mut app, 40, 8);
    key(&mut app, Key::Char('q'));
    app.handle(Event::Paste("example".into())).unwrap();
    assert!(app.attached);
    key(&mut app, Key::F(6));
    assert!(!app.attached);
}

#[test]
fn duplicate_tabs_keep_their_own_scroll_and_survive_overview() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["a", "b"] {
        fs::write(temp.path().join(name), "content\n".repeat(100)).unwrap()
    }
    let mut app = App::new(vec![temp.path().to_owned()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::Open(0));
    key(&mut app, Key::PageDown);
    let top = app.current().files.top();
    assert!(top > 0);
    click(&mut app, Action::Open(1));
    assert_eq!(app.current().files.top(), 0);
    click(&mut app, Action::Open(0));
    assert_eq!(app.current().tabs.len(), 2);
    assert_eq!(app.current().files.top(), top);
    key(&mut app, Key::Esc);
    key(&mut app, Key::Char(']'));
    assert_eq!(app.current().files.top(), top);
}

fn wait_for_creation(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app.form.as_ref().is_some_and(add::Form::busy) {
        assert!(
            Instant::now() < deadline,
            "timed out creating a test worktree"
        );
        app.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    draw(app, 120, 24);
}

#[test]
fn project_plus_adds_and_reveals_a_tree_without_losing_other_tabs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let other = root.join("other");
    let repo = root.join("demo");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("readme"), "notes").unwrap();
    git(&root, &["init", "-b", "main", "demo"]);
    git(
        &repo,
        &["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"],
    );
    let mut app = App::new(vec![other.clone(), repo.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::Open(0));
    click(&mut app, Action::Toggle(1));
    click(&mut app, Action::Add(1));
    app.handle(Event::Paste("feature/panes".into())).unwrap();
    assert_eq!(app.form.as_ref().unwrap().request.source.root, repo);
    let dest = root.join("demo-feature-panes");
    assert_eq!(app.form.as_ref().unwrap().request.target(), dest);
    click(&mut app, Action::Submit);
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    assert!(app.form.is_none());
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, dest);
    assert!(app.collapsed.is_empty());
    click(&mut app, Action::Switch(0));
    assert_eq!(
        app.current().files.path(),
        Some(other.join("readme").as_path())
    );
    click(&mut app, Action::Add(1));
    click(&mut app, Action::Existing(true));
    app.handle(Event::Paste("feature/panes".into())).unwrap();
    key(&mut app, Key::Enter);
    assert_eq!(app.current().tree.root, dest);
    assert!(app.form.is_none());
}

#[test]
fn invalid_base_preserves_the_form_and_escape_never_creates_a_tree() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().canonicalize().unwrap();
    git(&repo, &["init", "-b", "main"]);
    git(
        &repo,
        &["commit", "--no-gpg-sign", "--allow-empty", "-m", "initial"],
    );
    let mut app = App::new(vec![repo.clone()]).unwrap();
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('w'));
    app.handle(Event::Paste("feature/東京".into())).unwrap();
    key(&mut app, Key::Backspace);
    key(&mut app, Key::Tab);
    app.handle(Event::Paste("missing".into())).unwrap();
    key(&mut app, Key::Tab);
    app.handle(Event::Paste("local".into())).unwrap();
    draw(&mut app, 44, 10);
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    let form = app.form.as_ref().unwrap();
    assert!(form.error.as_ref().unwrap().contains("missing"));
    assert_eq!(form.request.branch, "feature/東");
    assert_eq!(form.request.path, "local");
    key(&mut app, Key::Esc);
    assert!(app.form.is_none());
    assert!(!repo.join("local").exists());
}

fn pointer_event(app: &mut App, point: (u16, u16), kind: MouseEventKind) {
    app.handle(Event::Mouse(MouseEvent {
        kind,
        column: point.0,
        row: point.1,
        modifiers: KeyModifiers::NONE,
    }))
    .unwrap();
}

fn drag(app: &mut App, start: (u16, u16), end: (u16, u16)) {
    for (p, kind) in [
        (start, MouseEventKind::Down(MouseButton::Left)),
        (end, MouseEventKind::Drag(MouseButton::Left)),
        (end, MouseEventKind::Up(MouseButton::Left)),
    ] {
        pointer_event(app, p, kind);
        draw(app, 120, 24);
    }
}
fn tab_at(app: &App, n: usize) -> (u16, u16) {
    (0..120)
        .map(|x| (x, 0))
        .find(|p| app.layout.hit((*p).into()) == Some(Action::Tab(n)))
        .unwrap()
}

#[test]
fn dock_files_with_pointer_resize_restore_and_reorder() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    for name in ["one", "two", "three"] {
        fs::write(a.join(name), format!("{name}\n").repeat(80)).unwrap();
    }
    let mut app = App::new(vec![a, b]).unwrap();
    draw(&mut app, 120, 24);
    for i in 0..3 {
        click(&mut app, Action::Open(i))
    }
    let initial = app.current().page().cloned();
    let body = app.layout.body;
    let tab = tab_at(&app, 0);
    drag(&mut app, tab, (body.x, body.y + 6));
    assert_eq!(app.layout.geometry.panes.len(), 2);
    assert_eq!(app.current().active, Some(0));
    let other = app.layout.geometry.panes[1];
    pointer_event(
        &mut app,
        (other.body().x + 1, other.body().y),
        MouseEventKind::ScrollDown,
    );
    assert_eq!(app.current().tabs[2].top, 3);
    assert_eq!(app.current().files.top(), 0);
    let tab = tab_at(&app, 1);
    let body = app.layout.body;
    drag(&mut app, tab, (body.x, body.y + 6));
    assert_eq!(app.layout.geometry.panes.len(), 3);
    let border = app.layout.geometry.dividers[0].line;
    drag(&mut app, (border.x, border.y + 1), (0, border.y + 1));
    assert_eq!(app.layout.geometry.panes.len(), 3);
    assert!(app.layout.geometry.panes.iter().all(|p| p.area.width >= 17));
    let saved = app.current().dock.clone();
    draw(&mut app, 44, 10);
    assert_eq!(app.layout.geometry.panes.len(), 1);
    assert_eq!(app.layout.geometry.panes[0].tab, 1);
    app.switch(1).unwrap();
    assert!(app.current().dock.is_none());
    app.switch(0).unwrap();
    draw(&mut app, 120, 24);
    assert_eq!(app.layout.geometry.panes.len(), 3);
    assert_eq!(app.current().dock, saved);
    let (start, end) = (tab_at(&app, 2), tab_at(&app, 0));
    drag(&mut app, start, end);
    assert_eq!(app.current().tabs[0].page, initial.unwrap());
    assert_eq!(app.current().active, Some(2));
    click(&mut app, Action::Tab(0));
    assert_eq!(app.current().files.top(), 3);
    click(&mut app, Action::Close);
    assert_eq!(app.layout.geometry.panes.len(), 2);
    key(&mut app, Key::Char('u'));
    draw(&mut app, 120, 24);
    assert_eq!(app.layout.geometry.panes.len(), 1);
    assert_eq!(app.current().tabs.len(), 2);
    key(&mut app, Key::Char('s'));
    draw(&mut app, 120, 24);
    assert_eq!(app.layout.geometry.panes.len(), 2);
    assert!(!app.layout.geometry.dividers[0].horizontal);
    key(&mut app, Key::Esc);
    draw(&mut app, 120, 24);
    assert!(app.layout.geometry.panes.is_empty());
    click(&mut app, Action::Tab(0));
    assert_eq!(app.layout.geometry.panes.len(), 2);
}

#[test]
fn drag_cannot_cross_worktrees_or_steal_input_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let second = tempfile::tempdir().unwrap();
    fs::write(root.join("file"), "text").unwrap();
    let mut app = App::new(vec![root.into(), second.path().into()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::Open(0));
    let grip = app.layout.grips[0];
    drag(&mut app, (grip.x, grip.y + 1), (30, grip.y + 1));
    assert_eq!(app.layout.left.width, 30);
    let point = tab_at(&app, 0);
    pointer_event(&mut app, point, MouseEventKind::Down(MouseButton::Left));
    pointer_event(&mut app, (2, 4), MouseEventKind::ScrollDown);
    assert_eq!(app.selected, 0);
    app.switch(1).unwrap();
    assert!(app.drag.is_none());
    draw(&mut app, 120, 24);
    app.attached = true;
    pointer_event(&mut app, (115, 7), MouseEventKind::ScrollDown);
    assert!(!app.focus_right);
    assert!(app.attached);
}

#[test]
fn pick_a_folder_and_review_repositories_without_changing_the_workspace() {
    use picker::{Command as C, Outcome, Picker, View};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let parent = base.join("projects");
    fs::create_dir(&parent).unwrap();
    for repo in ["alpha", "beta", "gamma"] {
        git(&parent, &["init", "-b", "main", repo]);
    }
    let mut app = App::new(vec![parent.join("beta")]).unwrap();
    app.shared = true;
    app.project = Some(catalog::Prompt::Open(Picker::new(&base).unwrap()));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Picker(C::Row(0)));
    click(&mut app, Action::Picker(C::Scan));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.poll_picker() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    draw(&mut app, 44, 10);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Picker(C::All));
    click(&mut app, Action::Picker(C::Row(1)));
    click(&mut app, Action::Picker(C::Row(2)));
    let Some(catalog::Prompt::Open(p)) = &mut app.project else {
        panic!()
    };
    let View::Review(rows) = &p.view else {
        panic!()
    };
    assert!(rows[1].registered);
    let enter = Event::Key(KeyEvent::new(Key::Enter, KeyModifiers::NONE));
    let Outcome::Import(paths) = p.event(enter, None, 10).unwrap() else {
        panic!()
    };
    assert_eq!(paths, vec![parent.join("gamma")]);
    key(&mut app, Key::Esc);
    key(&mut app, Key::Backspace);
    let Some(catalog::Prompt::Open(p)) = &app.project else {
        panic!()
    };
    assert_eq!(p.folder, base);
    key(&mut app, Key::Esc);
    assert!(app.project.is_none());
    assert_eq!(app.paths, vec![parent.join("beta")]);
}

#[test]
fn cancel_a_scan_and_jump_to_a_directory_with_a_pasted_path() {
    use picker::{Picker, View};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("next folder")).unwrap();
    let mut app = App::new(vec![]).unwrap();
    app.project = Some(catalog::Prompt::Open(Picker::new(&root).unwrap()));
    key(&mut app, Key::Char('s'));
    key(&mut app, Key::Esc);
    assert!(!app.poll_picker());
    app.handle(Event::Paste("next folder".into())).unwrap();
    key(&mut app, Key::Enter);
    let Some(catalog::Prompt::Open(p)) = &app.project else {
        panic!()
    };
    assert!(matches!(p.view, View::Folders));
    assert_eq!(p.folder, root.join("next folder"));
}
