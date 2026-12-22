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

#[test]
fn usage_fits_beside_buttons_and_keeps_the_period_in_compact_windows() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let window = |used| {
        Some(usage::Window {
            used,
            reset: u64::MAX,
        })
    };
    app.usage.codex = usage::Limits {
        short: window(0),
        week: window(81),
    };
    app.usage.claude = usage::Limits {
        short: window(100),
        week: window(40),
    };
    for (width, expected) in [
        (140, &["CX 7d 81%", "CL 5h 100%"][..]),
        (82, &["CX 7d 81%", "CL 5h 100%"]),
        (44, &["Usage"]),
    ] {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal
            .draw(|frame| app.layout = ui::draw(frame, &app))
            .unwrap();
        let footer: String = (0..width)
            .map(|x| terminal.backend().buffer()[(x, 23)].symbol())
            .collect();
        for text in expected {
            let start = footer.find(text).unwrap_or_else(|| panic!("{footer}"));
            let start = footer[..start].chars().count() as u16;
            for x in start..start + text.len() as u16 {
                assert_eq!(app.layout.hit((x, 23).into()), Some(Action::Usage));
            }
        }
        let quit = footer.find("Quit").unwrap_or_else(|| panic!("{footer}"));
        let x = footer[..quit].chars().count() as u16;
        for col in x..x + 4 {
            assert_eq!(app.layout.hit((col, 23).into()), Some(Action::Quit));
        }
        assert!(footer.ends_with(" Settings "));
        assert_eq!(
            app.layout.hit((width - 2, 23).into()),
            Some(Action::Settings)
        );
    }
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
fn changes_staged_and_committed_open_three_different_patches_for_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for value in ["initial", "branch", "index", "working"] {
        fs::write(root.join("shared"), format!("{value}\n")).unwrap();
        if value != "working" {
            git(&root, &["add", "shared"]);
        }
        if matches!(value, "initial" | "branch") {
            git(&root, &["commit", "--no-gpg-sign", "-m", value]);
        }
        if value == "initial" {
            git(&root, &["checkout", "-b", "topic"]);
        }
    }
    let mut app = App::new(vec![root]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    for (i, (old, new)) in [
        ("index", "working"),
        ("branch", "index"),
        ("initial", "branch"),
    ]
    .into_iter()
    .enumerate()
    {
        click(&mut app, Action::View(ViewAction::Open(i)));
        assert_eq!(app.current().tabs.len(), i + 1);
        assert!(app.diff.contains(&format!("-{old}")));
        assert!(app.diff.contains(&format!("+{new}")));
    }
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert!(app.diff.contains(&"+working".to_string()));
}

#[test]
fn changes_in_a_folder_open_distinct_diffs_and_skip_repository_headings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let folder = root.join("space");
    for name in ["alpha", "clean", "omega"] {
        git(
            &root,
            &["init", "-q", "-b", "main", &format!("space/{name}")],
        );
    }
    let alpha = folder.join("alpha");
    git(
        &alpha,
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
    );
    git(&alpha, &["worktree", "add", "--detach", "../../outside"]);
    fs::write(root.join("outside/shared.rs"), "external\n").unwrap();
    fs::write(alpha.join("shared.rs"), "first\n").unwrap();
    git(&alpha, &["add", "shared.rs"]);
    fs::write(folder.join("omega/shared.rs"), "last\n").unwrap();
    let mut app = App::new(vec![folder]).unwrap();
    let mut worker = crate::sync::Updates::start();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.current().changes_requested {
        worker.tick(&mut app);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let report = &app.current().changes;
    assert_eq!(report.groups.len(), 3);
    assert_eq!(report.items.len(), 2);
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    terminal.draw(|f| app.layout = ui::draw(f, &app)).unwrap();
    let panel = app.layout.right;
    let line = |y| {
        (panel.x..panel.right())
            .map(|x| terminal.backend().buffer()[(x, panel.y + y)].symbol())
            .collect::<String>()
    };
    assert!(line(2).contains("alpha"));
    assert!(line(3).contains("Staged"));
    assert!(line(4).contains("shared.rs"));
    assert!(line(5).contains("Clean"));
    assert!(line(6).contains("omega"));
    assert!(line(7).contains("Changes"));
    assert_eq!(app.layout.hit((panel.x + 3, panel.y + 5).into()), None);
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(app.current().tabs.is_empty());
    key(&mut app, Key::Enter);
    draw(&mut app, 120, 24);
    assert!(visible(&app, panel, Action::View(ViewAction::Open(0))));
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert_eq!(
        app.current().page(),
        Some(&Page::Diff("omega/shared.rs".into()))
    );
    assert!(app.diff.iter().any(|s| s == "+last"));
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert_eq!(
        app.current().page(),
        Some(&Page::Diff(crate::changes::Key {
            path: "alpha/shared.rs".into(),
            kind: crate::changes::Kind::Staged
        }))
    );
    assert!(app.diff.iter().any(|s| s == "+first"));
    assert_eq!(app.current().tabs.len(), 2);
    assert_eq!(app.selected, 0);
}

#[test]
fn scrolling_a_folder_keeps_the_repository_visible_and_folding_keeps_input() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for name in ["alpha", "beta"] {
        git(&root, &["init", "-q", name]);
        for i in 0..25 {
            fs::write(root.join(name).join(format!("file-{i:02}")), "demo").unwrap();
        }
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.set_changes(crate::changes::scan(
        &root,
        Some(&["alpha".into(), "beta".into()]),
    ));
    app.attached = true;
    draw(&mut app, 120, 24);
    let panel = app.layout.right;
    pointer_event(
        &mut app,
        (panel.x + 3, panel.y + 5),
        MouseEventKind::ScrollDown,
    );
    draw(&mut app, 120, 24);
    assert_eq!(app.current().change, 0);
    assert_eq!(
        app.layout.hit((panel.x + 3, panel.y + 2).into()),
        Some(Action::Changes(ChangeAction::Fold(0)))
    );
    assert_eq!(
        app.layout.hit((panel.x + 3, panel.y + 3).into()),
        Some(Action::View(ViewAction::Open(1)))
    );
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    assert!(app.attached);
    assert_eq!(
        app.layout.hit((panel.x + 3, panel.y + 3).into()),
        Some(Action::Changes(ChangeAction::Fold(1)))
    );
    assert!(visible(&app, panel, Action::View(ViewAction::Open(25))));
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
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert_eq!(app.current().tabs.len(), 2);
    assert!(app.diff.iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert!(app.current().tabs.is_empty());
    assert_eq!(app.current().panel, Panel::Files);
    assert!(app.diff.is_empty());
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(1)));
    assert_eq!(app.current().panel, Panel::Changes);
    assert_eq!(app.current().active, Some(1));
    assert!(app.diff.iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert_eq!(
        app.current().files.path(),
        Some(topic.join("file").as_path())
    );
    click(&mut app, Action::Tabs(TabAction::Select(1)));
    click(&mut app, Action::Tabs(TabAction::CloseActive));
    assert_eq!(app.current().tabs.len(), 1);
    git(&main, &["worktree", "add", "-b", "extra", "../extra"]);
    key(&mut app, Key::Char('r'));
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, topic);
    assert_eq!(app.current().tabs.len(), 1);
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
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
    assert!(app.overlay.is::<crate::catalog::Prompt>());
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::catalog::Prompt>());
    click(&mut app, Action::Projects(ProjectAction::Open));
    assert!(app.overlay.is::<crate::catalog::Prompt>());
}

#[test]
fn hide_workbench_hosts() {
    use crate::sessions::is_workbench;
    assert!(is_workbench("slc-view-123-1", None));
    assert!(is_workbench("shell", Some("/bin/subline-code")));
    assert!(is_workbench("shell", Some("/bin/slc")));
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
        identity: None,
        ports: vec![],
        parent: None,
        name: "layout".into(),
        title: String::new(),
        dir: Some(a.clone()),
        agent_program: None,
        agents: vec![agent(&a), agent(&b)],
        activity: subline_terminal_proto::activity::Display::direct(
            subline_terminal_proto::SessionId(7),
            None,
        ),
        note: String::new(),
        depth: 0,
        windows: 0,
    }]));
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    click(&mut app, Action::View(ViewAction::Open(0)));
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
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(1)));
    assert!(!app.attached);
    assert_eq!(app.current().history.len(), 1);
    assert!(app.current().sessions.is_empty());
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert!(matches!(app.current().page(), Some(Page::Conversation(_))));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert_eq!(app.terminal(), Some(7));
    assert_eq!(app.focus_session, Some(7));
    assert!(!app.attached);
    app.attached = true;
    let paths = vec![b.clone(), a.clone()];
    app.replace_catalog(paths.clone(), crate::projects::discover(&paths))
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
    click(&mut app, Action::View(ViewAction::Open(0)));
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
fn agents_keep_sessions_and_history_distinct() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    app.update(Ok(vec![session_row(9, None, temp.path())]));
    let w = app.current_mut();
    w.history.push(workspace::Record {
        session: "earlier".into(),
        transcript: None,
        at: 0,
    });
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    key(&mut app, Key::Enter);
    assert_eq!(app.terminal(), Some(9));
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(1)));
    assert!(matches!(app.current().page(), Some(Page::Conversation(_))));
    assert!(!app.attached);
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
    click(&mut app, Action::View(ViewAction::Open(0)));
    key(&mut app, Key::PageDown);
    let top = app.current().files.top();
    assert!(top > 0);
    click(&mut app, Action::View(ViewAction::Open(1)));
    assert_eq!(app.current().files.top(), 0);
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert_eq!(app.current().tabs.len(), 2);
    assert_eq!(app.current().files.top(), top);
    key(&mut app, Key::Esc);
    key(&mut app, Key::Char(']'));
    assert_eq!(app.current().files.top(), top);
}

fn wait_for_creation(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while app
        .overlay
        .get::<crate::add::Form>()
        .is_some_and(add::Form::busy)
    {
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
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::Projects(ProjectAction::Fold(1)));
    click(&mut app, Action::Worktrees(WorktreeAction::Add(1)));
    app.handle(Event::Paste("feature/panes".into())).unwrap();
    assert_eq!(
        app.overlay
            .get::<crate::add::Form>()
            .unwrap()
            .request
            .source
            .root,
        repo
    );
    let dest = root.join("demo-feature-panes");
    assert_eq!(
        app.overlay
            .get::<crate::add::Form>()
            .unwrap()
            .request
            .target(),
        dest
    );
    click(&mut app, Action::Submit);
    key(&mut app, Key::Enter);
    wait_for_creation(&mut app);
    assert!(!app.overlay.is::<crate::add::Form>());
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, dest);
    assert!(app.collapsed.is_empty());
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert_eq!(
        app.current().files.path(),
        Some(other.join("readme").as_path())
    );
    click(&mut app, Action::Worktrees(WorktreeAction::Add(1)));
    click(&mut app, Action::Existing(true));
    app.handle(Event::Paste("feature/panes".into())).unwrap();
    key(&mut app, Key::Enter);
    assert_eq!(app.current().tree.root, dest);
    assert!(!app.overlay.is::<crate::add::Form>());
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
    let form = app.overlay.get::<crate::add::Form>().unwrap();
    assert!(form.error.as_ref().unwrap().contains("missing"));
    assert_eq!(form.request.branch, "feature/東");
    assert_eq!(form.request.path, "local");
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::add::Form>());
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
    app.layout
        .tab_strips
        .iter()
        .flat_map(|(r, _)| r.positions())
        .map(|p| (p.x, p.y))
        .find(|p| app.layout.hit((*p).into()) == Some(Action::Tabs(TabAction::Select(n))))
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
        click(&mut app, Action::View(ViewAction::Open(i)))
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
    assert_eq!(app.current().active, Some(0));
    assert_eq!(app.current().group_tabs(0), [0, 1]);
    assert_eq!(app.layout.geometry.panes.len(), 2);
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert_eq!(app.current().files.top(), 3);
    click(&mut app, Action::Tabs(TabAction::CloseActive));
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
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert_eq!(app.layout.geometry.panes.len(), 2);
}

#[test]
fn stacked_panes_keep_their_own_tabs_selection_and_close_buttons() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    app.current_mut()
        .place(1, 3, Some(dock::Edge::Bottom))
        .unwrap();
    app.current_mut().place(2, 1, None).unwrap();
    app.load().unwrap();
    draw(&mut app, 120, 24);
    let strips = &app.layout.tab_strips;
    assert_eq!(strips.len(), 2);
    assert!(strips[0].0.y < strips[1].0.y);
    for (i, group) in [[0, 3], [1, 2]].iter().enumerate() {
        for index in 0..4 {
            assert_eq!(
                visible(&app, strips[i].0, Action::Tabs(TabAction::Select(index))),
                group.contains(&index)
            );
        }
    }
    assert!(visible(
        &app,
        strips[0].0,
        Action::Sessions(SessionAction::NewIn(3))
    ));
    assert!(visible(
        &app,
        strips[1].0,
        Action::Sessions(SessionAction::New)
    ));
    click(&mut app, Action::Tabs(TabAction::Select(1)));
    key(&mut app, Key::Char(']'));
    assert_eq!(app.current().active, Some(2));
    key(&mut app, Key::Char(']'));
    assert_eq!(app.current().active, Some(1));
    key(&mut app, Key::F(7));
    assert_eq!(app.current().active, Some(3));
    draw(&mut app, 120, 24);
    select_tab(&mut app, 0, KeyModifiers::SHIFT);
    assert_eq!(app.current().marked, [0, 3].into());
    draw(&mut app, 120, 24);
    click(&mut app, Action::Tabs(TabAction::Close(1)));
    assert_eq!(app.current().active, Some(0));
    assert_eq!(app.layout.geometry.panes.len(), 2);
    assert_eq!(app.current().group_tabs(0), [0, 2]);
    click(&mut app, Action::Tabs(TabAction::Close(1)));
    assert_eq!(app.layout.geometry.panes.len(), 1);
    assert_eq!(app.current().group_tabs(0), [0, 1]);
}

#[test]
fn a_bottom_strip_accepts_a_tab_and_scrolls_independently() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![tmp.path().into()]).unwrap();
    for id in 1..=9 {
        app.current_mut().open(Page::Terminal(id));
    }
    app.current_mut()
        .place(8, 8, Some(dock::Edge::Bottom))
        .unwrap();
    for id in 10..=16 {
        app.current_mut().open(Page::Terminal(id));
    }
    draw(&mut app, 120, 24);
    let lower = app.layout.tab_strips[1].0;
    let (x, y) = (lower.x + 6, lower.y);
    pointer_event(&mut app, (x, y), MouseEventKind::ScrollUp);
    draw(&mut app, 120, 24);
    assert!(!visible(&app, lower, Action::Tabs(TabAction::Select(15))));
    assert!(visible(
        &app,
        app.layout.tab_strips[0].0,
        Action::Tabs(TabAction::Select(7))
    ));
    assert_eq!(app.terminal(), Some(16));
    let (from, to) = (tab_at(&app, 7), tab_at(&app, 14));
    drag(&mut app, from, to);
    assert_eq!(app.terminal(), Some(8));
    assert_eq!(app.layout.geometry.panes.len(), 2);
    assert_eq!(app.current().group_tabs(14).len(), 9);
    assert!(visible(&app, lower, Action::Tabs(TabAction::Select(14))));
    assert!(visible(
        &app,
        app.layout.tab_strips[0].0,
        Action::Tabs(TabAction::Select(6))
    ));
    app.current_mut().open(Page::Terminal(17));
    assert_eq!(app.current().group_tabs(16).len(), 10);
    assert_eq!(app.current().group_tabs(6).len(), 7);
}

#[test]
fn drag_cannot_cross_worktrees_or_steal_input_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let second = tempfile::tempdir().unwrap();
    fs::write(root.join("file"), "text").unwrap();
    let mut app = App::new(vec![root.into(), second.path().into()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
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
fn workspace_folder_actions_fit_and_create_only_on_confirmation() {
    use picker::{Command as C, Outcome, Picker};
    for (width, height) in [(44, 10), (60, 15), (120, 24)] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut app = App::new(Vec::new()).unwrap();
        app.overlay
            .open(catalog::Prompt::Open(Picker::new(&root).unwrap()));
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| app.layout = ui::draw(f, &app)).unwrap();
        for (label, action) in [
            ("Add folder", Action::Submit),
            ("New folder", Action::Picker(C::NewFolder)),
            ("Find repos", Action::Picker(C::Scan)),
        ] {
            let shown: String = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .filter(|&pos| app.layout.hit(pos.into()) == Some(action))
                .map(|pos| terminal.backend().buffer()[pos].symbol())
                .collect();
            assert!(shown.contains(label), "{width}: {shown}");
        }
        click(&mut app, Action::Picker(C::NewFolder));
        app.handle(Event::Paste("cancel".into())).unwrap();
        draw(&mut app, width, height);
        click(&mut app, Action::Picker(C::Back));
        assert!(!root.join("cancel").exists());
        key(&mut app, Key::Char('n'));
        app.handle(Event::Paste("새 프로젝트".into())).unwrap();
        draw(&mut app, width, height);
        let (column, row) = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .find(|&pos| app.layout.hit(pos.into()) == Some(Action::Submit))
            .unwrap();
        let event = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
        let Some(catalog::Prompt::Open(p)) = app.overlay.get_mut::<crate::catalog::Prompt>() else {
            panic!()
        };
        let Outcome::Add(path) = p.event(event, Some(Action::Submit), 1).unwrap() else {
            panic!()
        };
        assert_eq!(path, root.join("새 프로젝트"));
        assert_eq!(p.folder, path);
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }
}

#[test]
fn new_folder_keeps_invalid_names_for_correction_and_preserves_existing_files() {
    use picker::{Outcome, Picker, View};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("taken")).unwrap();
    fs::write(root.join("file"), "original").unwrap();
    std::os::unix::fs::symlink("missing", root.join("link")).unwrap();
    let mut p = Picker::new(&root).unwrap();
    let press = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    for name in [
        "",
        "  ",
        ".",
        "..",
        "../escape",
        "/absolute",
        "a/b",
        "taken",
        "file",
        "link",
    ] {
        p.event(press(Key::Char('n')), None, 1).unwrap();
        p.event(Event::Paste(name.into()), None, 1).unwrap();
        assert!(p.event(press(Key::Enter), None, 1).is_err(), "{name}");
        assert!(matches!(&p.view, View::NewFolder(text) if text == name));
        p.event(press(Key::Esc), None, 1).unwrap();
    }
    assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "original");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 3);
    p.event(press(Key::Char('n')), None, 1).unwrap();
    assert!(p.event(Event::Paste("one\ntwo".into()), None, 1).is_err());
    for c in "ans".chars() {
        p.event(press(Key::Char(c)), None, 1).unwrap();
    }
    let Outcome::Add(path) = p.event(press(Key::Enter), None, 1).unwrap() else {
        panic!()
    };
    assert_eq!(path, root.join("ans"));
    assert!(path.is_dir());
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
    app.overlay
        .open(catalog::Prompt::Open(Picker::new(&base).unwrap()));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Picker(C::Row(0)));
    click(&mut app, Action::Picker(C::Scan));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.poll_overlay() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    draw(&mut app, 44, 10);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Picker(C::All));
    click(&mut app, Action::Picker(C::Row(1)));
    click(&mut app, Action::Picker(C::Row(2)));
    let Some(catalog::Prompt::Open(p)) = app.overlay.get_mut::<crate::catalog::Prompt>() else {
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
    let Some(catalog::Prompt::Open(p)) = app.overlay.get::<crate::catalog::Prompt>() else {
        panic!()
    };
    assert_eq!(p.folder, base);
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::catalog::Prompt>());
    assert_eq!(app.paths, vec![parent.join("beta")]);
}

#[test]
fn cancel_a_scan_and_jump_to_a_directory_with_a_pasted_path() {
    use picker::{Picker, View};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("next folder")).unwrap();
    let mut app = App::new(vec![]).unwrap();
    app.overlay
        .open(catalog::Prompt::Open(Picker::new(&root).unwrap()));
    key(&mut app, Key::Char('s'));
    key(&mut app, Key::Esc);
    assert!(!app.poll_overlay());
    app.handle(Event::Paste("next folder".into())).unwrap();
    key(&mut app, Key::Enter);
    let Some(catalog::Prompt::Open(p)) = app.overlay.get::<crate::catalog::Prompt>() else {
        panic!()
    };
    assert!(matches!(p.view, View::Folders));
    assert_eq!(p.folder, root.join("next folder"));
}

fn session_row(id: u64, parent: Option<u64>, root: &Path) -> Session {
    Session {
        id,
        identity: None,
        ports: vec![],
        parent,
        name: format!("job-{id}"),
        agent_program: None,
        agents: vec![],
        title: String::new(),
        dir: Some(root.into()),
        activity: subline_terminal_proto::activity::Display::direct(
            subline_terminal_proto::SessionId(id),
            Some(subline_terminal_proto::activity::State::Working),
        ),
        note: String::new(),
        depth: 0,
        windows: 0,
    }
}

fn visible(app: &App, area: ratatui::layout::Rect, action: Action) -> bool {
    area.positions().any(|p| app.layout.hit(p) == Some(action))
}

#[test]
fn working_moves_in_place_and_stops_when_hidden_or_finished() {
    use subline_terminal_proto::activity::{Motion, State};
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let mut session = session_row(7, None, root.path());
    session.agent_program = Some("Agent".into());
    session.activity.inferred = true;
    app.update(Ok(vec![session.clone()]));
    app.current_mut().panel = Panel::Agents;
    let start = app.motion_start;
    let step = Motion::until_next(Duration::ZERO);
    let render = |app: &mut App, width, height, at| {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| app.layout = ui::draw_at(f, app, at)).unwrap();
        let cells = term.backend().buffer();
        app.layout
            .screen
            .positions()
            .map(|p| (cells[p].symbol().to_string(), app.layout.hit(p)))
            .collect::<Vec<_>>()
    };
    let initial = render(&mut app, 138, 24, start);
    assert_eq!(app.layout.next_frame, Some(start + step));
    let next = render(&mut app, 138, 24, start + step);
    let mut changes = 0;
    for ((old, hit), (new, target)) in initial.iter().zip(&next) {
        assert_eq!(hit, target);
        if old != new {
            assert_eq!(old, Motion::default().glyph());
            assert_eq!(new, Motion::at(step).glyph());
            changes += 1;
        }
    }
    assert_eq!(changes, 3, "workspace, overview and agents");
    assert!(
        initial
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<String>()
            .contains("~working")
    );

    app.current_mut().open(Page::Terminal(7));
    app.attached = true;
    for style in subline_terminal_proto::activity::MotionStyle::ALL {
        app.preferences.activity_style = style;
        let mut previous = style.glyph(Motion::at(step * 7));
        for i in 0..8 {
            let at = step * i;
            let cells = render(&mut app, 44, 10, start + at);
            let spinner = style.glyph(Motion::at(at));
            assert_ne!(previous, spinner);
            previous = spinner;
            assert_eq!(unicode_width::UnicodeWidthStr::width(spinner), 1);
            assert!(
                cells.iter().any(
                    |(s, hit)| s == spinner && *hit == Some(Action::Tabs(TabAction::Select(0)))
                )
            );
            assert_eq!(app.terminal(), Some(7));
            assert!(app.attached);
        }
    }
    render(&mut app, 43, 10, start);
    assert!(app.layout.next_frame.is_none());
    app.preferences.motion = false;
    let still = render(&mut app, 138, 24, start);
    assert!(app.layout.next_frame.is_none());
    assert_eq!(still, render(&mut app, 138, 24, start + step));
    app.preferences.motion = true;
    session.activity.state = Some(State::Waiting);
    session.activity.own = Some(State::Waiting);
    app.update(Ok(vec![session.clone()]));
    let waiting = render(&mut app, 138, 24, start);
    assert!(app.layout.next_frame.is_some());
    assert!(
        waiting
            .iter()
            .any(|(mark, hit)| mark == "?" && *hit == Some(Action::Tabs(TabAction::Select(0))))
    );
    assert_eq!(waiting, render(&mut app, 138, 24, start + step * 12));
    app.preferences.waiting_effect = subline_terminal_proto::activity::TextEffect::Off;
    assert_eq!(waiting, render(&mut app, 138, 24, start + step));
    assert!(app.layout.next_frame.is_none());
    app.preferences.waiting_effect = subline_terminal_proto::activity::TextEffect::Breathe;
    for state in [State::Monitoring, State::Done, State::Error, State::Idle] {
        session.activity.state = Some(state);
        session.activity.own = Some(state);
        app.update(Ok(vec![session.clone()]));
        render(&mut app, 138, 24, start);
        assert!(app.layout.next_frame.is_none(), "{state:?}");
    }
}

#[test]
fn only_visible_pending_operations_schedule_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![tmp.path().into()]).unwrap();
    draw(&mut app, 128, 24);
    assert!(app.layout.next_frame.is_none());
    app.current_mut().panel = Panel::Changes;
    app.current_mut().changes_requested = true;
    draw(&mut app, 128, 24);
    assert!(app.layout.next_frame.is_some());
    draw(&mut app, 44, 10);
    assert!(app.layout.next_frame.is_none(), "panel hidden");
    app.pending = Some((9, Instant::now()));
    draw(&mut app, 44, 10);
    assert!(app.layout.next_frame.is_some());
    app.open_settings();
    draw(&mut app, 44, 10);
    assert!(app.layout.next_frame.is_some(), "style preview");
    key(&mut app, Key::Char(' '));
    draw(&mut app, 44, 10);
    assert!(
        app.layout.next_frame.is_none(),
        "theme picker covers the preview and status bar"
    );
    app.close_overlay();
    app.pending = None;
    app.overlay.open(catalog::Prompt::Importing(
        mpsc::channel().1,
        tmp.path().into(),
    ));
    draw(&mut app, 44, 10);
    assert!(app.layout.next_frame.is_some());
    app.preferences.motion = false;
    draw(&mut app, 44, 10);
    assert!(app.layout.next_frame.is_none());
}

#[test]
fn wheel_can_hide_the_active_worktree_without_moving_input() {
    let temp = tempfile::tempdir().unwrap();
    let paths = (0..12)
        .map(|i| {
            let path = temp.path().join(format!("project-{i}"));
            fs::create_dir(&path).unwrap();
            path
        })
        .collect();
    let mut app = App::new(paths).unwrap();
    app.attached = true;
    app.focus_right = false;
    draw(&mut app, 120, 12);
    for _ in 0..20 {
        pointer_event(&mut app, (2, 4), MouseEventKind::ScrollDown);
    }
    draw(&mut app, 120, 12);
    assert!(app.attached && !app.focus_right);
    assert_eq!(app.selected, 0);
    assert!(!visible(
        &app,
        app.layout.left,
        Action::Worktrees(WorktreeAction::Switch(0))
    ));
    assert!(visible(
        &app,
        app.layout.left,
        Action::Worktrees(WorktreeAction::Switch(11))
    ));
    key(&mut app, Key::F(6));
    key(&mut app, Key::Down);
    draw(&mut app, 120, 12);
    assert_eq!(app.selected, 1);
    assert!(visible(
        &app,
        app.layout.left,
        Action::Worktrees(WorktreeAction::Switch(1))
    ));
}

#[test]
fn side_panels_scroll_independently_and_click_the_displayed_item() {
    let temp = tempfile::tempdir().unwrap();
    for i in 0..40 {
        fs::write(temp.path().join(format!("file-{i:02}")), "").unwrap();
    }
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    app.update(Ok((1..=40)
        .map(|i| session_row(i, None, temp.path()))
        .collect()));
    app.current_mut().changes.items = (0..40)
        .map(|i| crate::changes::Change {
            key: crate::changes::Key {
                path: format!("file-{i:02}").into(),
                kind: crate::changes::Kind::Changes,
            },
            status: "M".into(),
            comparison: None,
        })
        .collect();
    for panel in [Panel::Files, Panel::Agents, Panel::Changes] {
        app.current_mut().panel = panel;
        draw(&mut app, 120, 24);
        let right = app.layout.right;
        pointer_event(
            &mut app,
            (right.x + 2, right.y + 4),
            MouseEventKind::ScrollDown,
        );
        draw(&mut app, 120, 24);
        assert!(!app.focus_right);
        assert_eq!(app.current_mut().panel_view().first(), 3);
        if panel != Panel::Files {
            let first = if panel == Panel::Changes { 2 } else { 3 };
            assert!(visible(&app, right, Action::View(ViewAction::Open(first))));
            assert!(!visible(&app, right, Action::View(ViewAction::Open(0))));
        }
    }
    assert_eq!((app.current().agent, app.current().change), (0, 0));
    app.current_mut().panel = Panel::Files;
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert!(app.current().files.path().unwrap().ends_with("file-03"));
    app.current_mut().panel = Panel::Agents;
    app.focus_right = true;
    key(&mut app, Key::Down);
    draw(&mut app, 120, 24);
    assert_eq!(app.current().agent, 1);
    assert!(visible(
        &app,
        app.layout.right,
        Action::View(ViewAction::Open(1))
    ));
}

#[test]
fn wheel_over_tabs_and_overview_preserves_the_active_page() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    app.update(Ok((1..=12)
        .map(|i| session_row(i, None, temp.path()))
        .collect()));
    draw(&mut app, 120, 24);
    let body = app.layout.body;
    pointer_event(
        &mut app,
        (body.x + 2, body.y + 8),
        MouseEventKind::ScrollDown,
    );
    draw(&mut app, 120, 24);
    assert!(!visible(
        &app,
        body,
        Action::Sessions(SessionAction::Open(1))
    ));
    assert!(visible(
        &app,
        body,
        Action::Sessions(SessionAction::Open(2))
    ));
    assert!(app.current().active.is_none());
    for i in 1..=12 {
        app.current_mut().open(Page::Terminal(i))
    }
    draw(&mut app, 120, 24);
    let tabs = app.layout.tab_strips[0].0;
    pointer_event(&mut app, (tabs.x + 9, tabs.y), MouseEventKind::ScrollUp);
    draw(&mut app, 120, 24);
    assert_eq!(app.terminal(), Some(12));
    assert!(!visible(&app, tabs, Action::Tabs(TabAction::Select(11))));
    key(&mut app, Key::Char(']'));
    draw(&mut app, 120, 24);
    assert!(visible(&app, tabs, Action::Tabs(TabAction::Select(0))));
}

#[test]
fn picker_wheel_does_not_move_the_keyboard_selection() {
    use picker::{Command::Row, Picker};
    let temp = tempfile::tempdir().unwrap();
    for i in 0..40 {
        fs::create_dir(temp.path().join(format!("folder-{i:02}"))).unwrap();
    }
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    app.overlay
        .open(catalog::Prompt::Open(Picker::new(temp.path()).unwrap()));
    draw(&mut app, 120, 24);
    let list = app.layout.picker_list;
    pointer_event(&mut app, (0, 0), MouseEventKind::ScrollDown);
    draw(&mut app, 120, 24);
    assert!(visible(&app, list, Action::Picker(Row(0))));
    pointer_event(&mut app, (list.x + 1, list.y), MouseEventKind::ScrollDown);
    draw(&mut app, 120, 24);
    assert!(!visible(&app, list, Action::Picker(Row(0))));
    key(&mut app, Key::Down);
    draw(&mut app, 120, 24);
    let Some(catalog::Prompt::Open(p)) = app.overlay.get::<crate::catalog::Prompt>() else {
        panic!()
    };
    assert_eq!(p.list.index, 1);
    assert!(visible(&app, list, Action::Picker(Row(1))));
}

#[test]
fn session_titles_update_without_moving_focus_or_reopening_the_tab() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![tmp.path().into()]).unwrap();
    let mut session = session_row(7, None, tmp.path());
    app.update(Ok(vec![session.clone()]));
    app.current_mut().open(Page::Terminal(7));
    app.attached = true;
    for expected in ["Fix tabs", "Test tabs"] {
        session.title = expected.into();
        app.update(Ok(vec![session.clone()]));
        let mut terminal = Terminal::new(TestBackend::new(164, 24)).unwrap();
        terminal
            .draw(|frame| app.layout = ui::draw(frame, &app))
            .unwrap();
        let text: String = app.layout.tab_strips[0]
            .0
            .positions()
            .map(|p| terminal.backend().buffer()[p].symbol())
            .collect();
        assert!(text.contains(expected), "{text}");
        assert_eq!(app.terminal(), Some(7));
        assert!(app.attached);
        assert_eq!(app.current().tabs.len(), 1);
    }
}

#[test]
fn clicking_the_inherited_state_opens_a_nested_shell_in_its_own_checkout() {
    use subline_terminal_proto::{
        SessionId,
        activity::{Display, State},
    };
    let lead = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![lead.path().into(), other.path().into()]).unwrap();
    let mut parent = session_row(1, None, lead.path());
    parent.activity = Display {
        own: Some(State::Done),
        state: Some(State::Waiting),
        source: SessionId(2),
        inferred: false,
    };
    let mut child = session_row(2, Some(1), other.path());
    child.activity = Display::direct(SessionId(2), Some(State::Waiting));
    app.update(Ok(vec![parent, child]));
    app.current_mut().panel = Panel::Agents;
    draw(&mut app, 120, 24);
    assert!(visible(
        &app,
        app.layout.right,
        Action::Sessions(SessionAction::Open(2))
    ));
    click(&mut app, Action::Sessions(SessionAction::Open(2)));
    assert_eq!(app.selected, 1);
    assert_eq!(app.focus_session, Some(2));
}

#[test]
fn workspace_keeps_a_folder_team_together_without_moving_input() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().canonicalize().unwrap();
    let repo = folder.join("child");
    for name in ["child", "sibling"] {
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .arg(folder.join(name))
                .status()
                .unwrap()
                .success()
        );
    }
    for width in [80, 140] {
        let mut app = App::new(vec![folder.clone()]).unwrap();
        let mut lead = session_row(1, None, &folder);
        lead.agent_program = Some("aider".into());
        let mut child = session_row(2, Some(1), &repo);
        child.agent_program = Some("aider".into());
        let shell = session_row(3, Some(2), &repo);
        let mut nested = session_row(4, Some(3), &repo);
        nested.agent_program = Some("aider".into());
        let rows = vec![nested, shell, child, lead.clone()];
        app.update(Ok(rows.clone()));
        draw(&mut app, width, 18);
        assert!(visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(1))
        ));
        assert!(!visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(2))
        ));
        assert!(visible(
            &app,
            app.layout.left,
            Action::Worktrees(WorktreeAction::Switch(2))
        ));
        click(&mut app, Action::Sessions(SessionAction::Open(1)));
        app.attached = true;
        draw(&mut app, width, 18);
        click(&mut app, Action::Sessions(SessionAction::Team(1)));
        assert!(app.attached);
        assert_eq!(app.terminal(), Some(1));
        assert_eq!(app.selected, 0);
        app.update(Ok(rows));
        draw(&mut app, width, 18);
        assert!(visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(2))
        ));
        assert!(!visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(3))
        ));
        assert!(visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(4))
        ));
        key(&mut app, Key::F(6));
        key(&mut app, Key::Char('o'));
        draw(&mut app, width, 18);
        assert!(!visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(4))
        ));
        key(&mut app, Key::Char('o'));
        draw(&mut app, width, 18);
        click(&mut app, Action::Sessions(SessionAction::Open(4)));
        assert_eq!(app.current().tree.root, repo);
        assert_eq!(app.focus_session, Some(4));
        app.update(Ok(vec![lead]));
        draw(&mut app, width, 18);
        assert!(!visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Team(1))
        ));
        assert!(visible(
            &app,
            app.layout.left,
            Action::Sessions(SessionAction::Open(1))
        ));
    }
}

#[test]
fn expanding_above_the_selected_worktree_keeps_the_arrow_in_place() {
    let temp = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..3)
        .map(|i| {
            let path = temp.path().join(format!("project-{i}"));
            fs::create_dir(&path).unwrap();
            path
        })
        .collect();
    let mut app = App::new(paths.clone()).unwrap();
    let mut lead = session_row(1, None, &paths[0]);
    lead.agent_program = Some("aider".into());
    app.workers = (2..12)
        .map(|id| crate::sessions::Worker {
            id,
            parent: 1,
            name: format!("slc-worker-R{id}"),
        })
        .collect();
    app.update(Ok(vec![lead]));
    app.switch(2).unwrap();
    draw(&mut app, 80, 10);
    let arrow = app
        .layout
        .left
        .positions()
        .find(|p| app.layout.hit(*p) == Some(Action::Sessions(SessionAction::Team(1))))
        .unwrap();
    pointer_event(
        &mut app,
        (arrow.x, arrow.y),
        MouseEventKind::Down(MouseButton::Left),
    );
    draw(&mut app, 80, 10);
    assert_eq!(
        app.layout.hit(arrow),
        Some(Action::Sessions(SessionAction::Team(1)))
    );
    assert_eq!(app.selected, 2);
    key(&mut app, Key::Up);
    draw(&mut app, 80, 10);
    assert!(visible(
        &app,
        app.layout.left,
        Action::Worktrees(WorktreeAction::Switch(1))
    ));
}

#[test]
fn nested_workers_show_only_their_names_in_the_expanded_team() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.workers = vec![
        crate::sessions::Worker {
            id: 3,
            parent: 2,
            name: "slc-worker-R3".into(),
        },
        crate::sessions::Worker {
            id: 2,
            parent: 1,
            name: "slc-worker-R2".into(),
        },
    ];
    app.update(Ok(vec![session_row(1, None, &root)]));
    let sidebar = |app: &mut App| {
        let mut terminal = Terminal::new(TestBackend::new(44, 10)).unwrap();
        terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
        app.layout
            .left
            .rows()
            .map(|row| {
                row.positions()
                    .map(|p| terminal.backend().buffer()[p].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
    };
    let folded = sidebar(&mut app);
    assert!(
        folded
            .iter()
            .any(|row| row.contains("▸3 ") && row.contains("job-1"))
    );
    assert!(!folded.iter().any(|row| row.contains("Worker")));
    click(&mut app, Action::Sessions(SessionAction::Team(1)));
    let expanded = sidebar(&mut app);
    let first = expanded
        .iter()
        .position(|row| row.contains("└· Worker R2"))
        .unwrap();
    assert!(expanded[first + 1].contains("└· Worker R3"));
    assert!(expanded[first + 1].find('·') > expanded[first].find('·'));
    assert!(!visible(
        &app,
        app.layout.left,
        Action::Sessions(SessionAction::Open(2))
    ));
    assert_eq!(app.current().agent_count(), 1);
    click(&mut app, Action::Projects(ProjectAction::Fold(0)));
    assert!(!sidebar(&mut app).iter().any(|row| row.contains("Worker")));
    app.update(Err("offline".into()));
    assert!(app.workers.is_empty() && app.expanded_teams.is_empty());
}

#[test]
fn workspace_navigation_stays_identical_as_ordinary_jobs_arrive() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![tmp.path().into()]).unwrap();
    let workspace = |app: &mut App, width| {
        let mut terminal = Terminal::new(TestBackend::new(width, 18)).unwrap();
        terminal
            .draw(|frame| app.layout = ui::draw(frame, app))
            .unwrap();
        let area = app.layout.left;
        assert!(visible(
            app,
            area,
            Action::Worktrees(WorktreeAction::Switch(0))
        ));
        assert!(area.positions().all(|p| !matches!(
            app.layout.hit(p),
            Some(Action::Sessions(SessionAction::Open(_)))
        )));
        area.positions()
            .map(|p| terminal.backend().buffer()[p].symbol())
            .collect::<String>()
    };
    for width in [80, 140] {
        app.update(Ok(vec![]));
        let empty = workspace(&mut app, width);
        app.update(Ok((1..=50)
            .map(|id| session_row(id, (id > 1).then_some(1), tmp.path()))
            .collect()));
        assert_eq!(workspace(&mut app, width), empty);
    }
}

#[test]
fn file_tab_offers_the_same_editor_by_keyboard_and_pointer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("hello.rs");
    fs::write(&path, "fn main() {}\n").unwrap();
    let mut app = App::new(vec![root]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert!(app.edit.is_none());
    key(&mut app, Key::Char('e'));
    assert_eq!(app.edit.take().unwrap().path, path);
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Edit(0)));
    assert_eq!(app.edit.take().unwrap().path, path);
    assert_eq!(app.current().tabs.len(), 1);
}

#[test]
fn terminal_created_outside_roots_stays_with_its_tab_until_closed() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![a.path().into(), b.path().into()]).unwrap();
    app.update(Ok(vec![session_row(7, None, outside.path())]));
    app.pending = Some((7, Instant::now()));
    assert!(app.tick());
    assert_eq!(app.focus_session, Some(7));
    app.attached = true;
    app.update(Ok(vec![session_row(7, None, b.path())]));
    assert!(app.attached && !app.interrupted);
    assert!(app.trees[1].sessions.is_empty());
    app.act(Action::Worktrees(WorktreeAction::Switch(1)))
        .unwrap();
    app.update(Ok(vec![session_row(7, None, outside.path())]));
    app.act(Action::Worktrees(WorktreeAction::Switch(0)))
        .unwrap();
    assert_eq!(app.focus_session, Some(7));
    app.update(Ok(vec![session_row(7, None, b.path())]));
    app.act(Action::Tabs(TabAction::CloseActive)).unwrap();
    assert!(app.current().sessions.is_empty());
    assert!(app.trees[1].session(7).is_some());
}

#[test]
fn terminal_exit_removes_docked_tabs_without_redirecting_input() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.update(Ok((1..=3)
        .map(|id| session_row(id, None, root.path()))
        .collect()));
    for id in 1..=3 {
        app.current_mut().open(Page::Terminal(id));
    }
    app.current_mut()
        .place(0, 2, Some(dock::Edge::Left))
        .unwrap();
    app.current_mut().select(2);
    app.attached = true;
    app.request_focus();
    assert!(app.end_sessions(&[1].into()));
    assert!(app.attached);
    assert_eq!(app.terminal(), Some(3));
    assert_eq!(app.current().active, Some(1));
    assert!(app.current().dock.as_ref().unwrap().contains(1));
    app.live_ended(3);
    assert_eq!(app.terminal(), Some(2));
    assert!(!app.attached && !app.interrupted);
    assert_eq!(app.focus_session, None);
    assert!(!app.focus_after_layout());
}

#[test]
fn terminal_missing_without_exit_stops_input_even_if_name_is_reused() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let mut row = session_row(7, None, root.path());
    app.update(Ok(vec![row.clone()]));
    app.act(Action::Sessions(SessionAction::Open(7))).unwrap();
    app.attached = true;
    row.id = 8;
    app.update(Ok(vec![row]));
    assert!(app.interrupted && !app.attached);
    assert_eq!(app.terminal(), Some(7));
    assert_eq!(app.focus_session, None);
    assert!(app.end_sessions(&[7].into()));
    assert!(!app.interrupted && !app.attached);
    assert!(app.current().tabs.is_empty());
    assert!(app.current().session(8).is_some());
}

#[test]
fn terminal_background_exit_keeps_the_other_worktree_attached() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![a.path().into(), b.path().into()]).unwrap();
    app.update(Ok(vec![
        session_row(1, None, a.path()),
        session_row(2, None, b.path()),
    ]));
    app.act(Action::Sessions(SessionAction::Open(1))).unwrap();
    app.act(Action::Sessions(SessionAction::Open(2))).unwrap();
    app.focus_session = None;
    app.attached = true;
    assert!(app.end_sessions(&[1].into()));
    assert!(app.trees[0].tabs.is_empty());
    assert!(app.attached && !app.interrupted);
    assert_eq!(app.terminal(), Some(2));
}

#[test]
fn changes_tree_preserves_diff_selection_and_separate_section_folds() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let file = root.join("src/ui/input.rs");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for text in ["base", "branch", "index"] {
        fs::write(&file, format!("{text}\n")).unwrap();
        git(&root, &["add", "."]);
        if text != "index" {
            git(&root, &["commit", "--no-gpg-sign", "-m", text]);
        }
        if text == "base" {
            git(&root, &["checkout", "-b", "topic"]);
        }
    }
    fs::remove_dir_all(root.join("src")).unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    click(&mut app, Action::Changes(ChangeAction::Tree(true)));
    let panel = app.layout.right;
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert!(app.diff.iter().any(|line| line == "-index"));
    // Collapse src/ui for the deletion. Staged and committed use the same path.
    key(&mut app, Key::Backspace);
    draw(&mut app, 120, 24);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(2))));
    click(&mut app, Action::View(ViewAction::Open(2)));
    assert!(app.diff.iter().any(|line| line == "+branch"));
    let patch = app.diff.clone();
    let diff = app.current().page().cloned();
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    click(&mut app, Action::Changes(ChangeAction::Tree(false)));
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(2))));
    key(&mut app, Key::Backspace);
    draw(&mut app, 120, 24);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(2))));
    key(&mut app, Key::Enter);
    key(&mut app, Key::Char('o'));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(2))));
    assert_eq!(app.current().page(), diff.as_ref());
    assert_eq!(app.diff, patch);
    fs::write(root.join("another"), "new").unwrap();
    app.current_mut().refresh_changes();
    let w = app.current();
    assert_eq!(w.change, 3);
    assert!(w.change_tree);
    assert!(w.change_rows().lines[w.change_rows().selected(0).unwrap()].folded);
    assert_eq!(w.tabs.len(), 2);
    assert_eq!(w.page(), diff.as_ref());
}

#[test]
fn changes_tree_uses_checkout_relative_folders_and_keeps_terminal_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for name in ["alpha", "beta"] {
        git(&root, &["init", "-q", name]);
        fs::create_dir(root.join(name).join("src")).unwrap();
        fs::write(root.join(name).join("src/file.rs"), name).unwrap();
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.set_changes(crate::changes::scan(
        &root,
        Some(&["alpha".into(), "beta".into()]),
    ));
    app.attached = true;
    draw(&mut app, 120, 24);
    click(&mut app, Action::Changes(ChangeAction::Tree(true)));
    let panel = app.layout.right;
    // Each checkout has a heading, a section, one directory and one file.
    assert_eq!(app.current().change_rows().lines.len(), 8);
    click(&mut app, Action::Changes(ChangeAction::Fold(2)));
    assert!(app.attached);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    click(&mut app, Action::Changes(ChangeAction::Fold(1)));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(app.attached);
    click(&mut app, Action::View(ViewAction::Open(1)));
    assert!(app.diff.iter().any(|line| line == "+beta"));
    assert_eq!(
        app.current().page(),
        Some(&Page::Diff("beta/src/file.rs".into()))
    );
}

#[test]
fn changes_tree_keyboard_follows_display_order_and_reopens_the_selected_directory() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    app.focus_right = true;
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.set_changes(crate::changes::Report {
        items: ["a.txt", "src/z.rs", "src/a.rs"]
            .into_iter()
            .map(|path| crate::changes::Change {
                key: path.into(),
                status: "M".into(),
                comparison: None,
            })
            .collect(),
        ..Default::default()
    });
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('o'));
    draw(&mut app, 44, 10);
    let panel = app.layout.right;
    for mode in [true, false] {
        assert!(visible(
            &app,
            panel,
            Action::Changes(ChangeAction::Tree(mode))
        ));
    }
    key(&mut app, Key::Up);
    assert_eq!(app.current().change, 1);
    key(&mut app, Key::Up);
    assert_eq!(app.current().change, 2);
    key(&mut app, Key::Backspace);
    draw(&mut app, 44, 10);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(1))));
    key(&mut app, Key::Down);
    assert_eq!(app.current().change, 0);
    key(&mut app, Key::Up);
    key(&mut app, Key::Enter);
    draw(&mut app, 44, 10);
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(app.current().tabs.is_empty());
}

fn tab_fixture(root: &Path) -> App {
    for file in ["first", "second", "third", "z-last"] {
        fs::write(root.join(file), file).unwrap();
    }
    let mut app = App::new(vec![root.into()]).unwrap();
    draw(&mut app, 150, 24);
    for i in 0..4 {
        app.act(Action::View(ViewAction::Open(i))).unwrap();
    }
    draw(&mut app, 150, 24);
    app
}

fn select_tab(app: &mut App, i: usize, modifiers: KeyModifiers) {
    let (column, row) = tab_at(app, i);
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle(Event::Mouse(MouseEvent {
            column,
            row,
            kind,
            modifiers,
        }))
        .unwrap();
    }
    draw(app, 150, 24);
}

fn rendered_point(app: &mut App, label: &str, width: u16, height: u16) -> (u16, u16) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = terminal
        .draw(|frame| app.layout = ui::draw(frame, app))
        .unwrap();
    for y in 0..height {
        let line: String = (0..width).map(|x| frame.buffer[(x, y)].symbol()).collect();
        if let Some((before, _)) = line.split_once(label) {
            return (unicode_width::UnicodeWidthStr::width(before) as u16, y);
        }
    }
    panic!("Missing {label}");
}

#[test]
fn tab_range_shrinks_around_its_anchor_and_ctrl_w_closes_exactly_the_selection() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    select_tab(&mut app, 1, KeyModifiers::NONE);
    select_tab(&mut app, 3, KeyModifiers::SHIFT);
    assert_eq!(app.current().marked, [1, 2, 3].into());
    rendered_point(&mut app, "✓", 150, 24);
    rendered_point(&mut app, "3 selected", 150, 24);
    select_tab(&mut app, 2, KeyModifiers::SHIFT);
    assert_eq!(app.current().marked, [1, 2].into());
    select_tab(&mut app, 0, KeyModifiers::CONTROL);
    assert_eq!(app.current().marked, [0, 1, 2].into());
    select_tab(&mut app, 1, KeyModifiers::ALT);
    assert_eq!(app.current().marked, [0, 2].into());
    let second = app.current().tabs[1].page.clone();
    let last = app.current().tabs[3].page.clone();
    app.handle(Event::Key(KeyEvent::new(
        Key::Char('w'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    assert_eq!(
        app.current()
            .tabs
            .iter()
            .map(|t| t.page.clone())
            .collect::<Vec<_>>(),
        [second, last]
    );
    assert!(!app.overlay.is::<crate::add::Form>() && app.current().marked.is_empty());
    assert!(
        app.current()
            .dock
            .as_ref()
            .unwrap()
            .contains(app.current().active.unwrap())
    );
}

#[test]
fn tab_context_menu_handles_range_close_and_dismissal_without_click_through() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    let point = tab_at(&app, 1);
    pointer_event(&mut app, point, MouseEventKind::Down(MouseButton::Right));
    assert_eq!(app.current().active, Some(3));
    let range = rendered_point(&mut app, "Select range to here", 150, 24);
    pointer_event(&mut app, range, MouseEventKind::Down(MouseButton::Left));
    assert_eq!(app.current().marked, [1, 2, 3].into());
    draw(&mut app, 150, 24);
    let point = tab_at(&app, 2);
    pointer_event(&mut app, point, MouseEventKind::Down(MouseButton::Right));
    rendered_point(&mut app, "Close 3 selected tabs", 150, 24);
    pointer_event(&mut app, (0, 0), MouseEventKind::Down(MouseButton::Left));
    assert!(!app.overlay.is::<crate::context_menu::Menu>());
    assert_eq!(app.current().marked.len(), 3);
    pointer_event(&mut app, point, MouseEventKind::Down(MouseButton::Right));
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert_eq!(app.current().tabs.len(), 1);
    assert_eq!(
        app.current().page(),
        Some(&Page::File(
            tmp.path().canonicalize().unwrap().join("first")
        ))
    );
}

#[test]
fn compact_menu_fits_and_stale_targets_cannot_close_another_tab() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    app.wide = true;
    draw(&mut app, 44, 10);
    let point = tab_at(&app, 3);
    pointer_event(&mut app, point, MouseEventKind::Down(MouseButton::Right));
    let close = rendered_point(&mut app, "Close tab", 44, 10);
    app.current_mut().close_at(0);
    draw(&mut app, 44, 10);
    pointer_event(&mut app, close, MouseEventKind::Down(MouseButton::Left));
    assert_eq!(app.current().tabs.len(), 3);
    assert!(!app.overlay.is::<crate::context_menu::Menu>());
    app.handle(Event::Key(KeyEvent::new(Key::Left, KeyModifiers::SHIFT)))
        .unwrap();
    assert_eq!(app.current().marked, [1, 2].into());
    key(&mut app, Key::Esc);
    assert!(app.current().marked.is_empty());
    assert_eq!(app.current().active, Some(1));
}

#[test]
fn files_menu_targets_the_clicked_file_and_does_not_activate_it_on_cancel() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    let at = (app.layout.right.right() - 1, app.layout.right.y + 2);
    pointer_event(&mut app, at, MouseEventKind::Down(MouseButton::Right));
    rendered_point(&mut app, "Save snapshot", 150, 24);
    rendered_point(&mut app, "Copy path", 150, 24);
    key(&mut app, Key::Esc);
    assert_eq!(app.current().active, Some(3));
    pointer_event(&mut app, at, MouseEventKind::Down(MouseButton::Right));
    let edit = rendered_point(&mut app, "Edit file", 150, 24);
    pointer_event(&mut app, edit, MouseEventKind::Down(MouseButton::Left));
    assert!(app.edit.as_ref().unwrap().path.ends_with("first"));
}

#[test]
fn background_tab_menu_keeps_the_active_terminal_and_split_mapping() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    app.current_mut().open(Page::Terminal(71));
    app.current_mut()
        .place(2, 4, Some(dock::Edge::Right))
        .unwrap();
    app.current_mut().select(4);
    app.attached = true;
    draw(&mut app, 150, 24);
    let bar = app.layout.tab_strips[0].0;
    for _ in 0..4 {
        pointer_event(&mut app, (bar.x + 4, bar.y), MouseEventKind::ScrollUp);
    }
    draw(&mut app, 150, 24);
    let first = tab_at(&app, 0);
    pointer_event(&mut app, first, MouseEventKind::Down(MouseButton::Right));
    let close = rendered_point(&mut app, "Close tab", 150, 24);
    pointer_event(&mut app, close, MouseEventKind::Down(MouseButton::Left));
    assert!(app.attached);
    assert_eq!(app.terminal(), Some(71));
    let dock = app.current().dock.as_ref().unwrap();
    assert!(dock.contains(1) && dock.contains(3));
    app.close_tabs(1, context_menu::Close::Right).unwrap();
    assert!(app.attached);
    assert_eq!(app.current().tabs.len(), 4);
    app.close_tabs(0, context_menu::Close::Right).unwrap();
    assert!(!app.attached);
    assert_eq!(app.current().tabs.len(), 2);
    assert_eq!(app.current().active, Some(0));
}

#[test]
fn changes_menu_switches_to_tree_and_workspace_menu_clamps_to_the_window() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "hello").unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.current_mut().panel = Panel::Changes;
    app.current_mut()
        .set_changes(crate::changes::scan(&root, None));
    draw(&mut app, 120, 24);
    let row = (0..24)
        .find(|&y| app.layout.hit((119, y).into()) == Some(Action::View(ViewAction::Open(0))))
        .unwrap();
    pointer_event(
        &mut app,
        (119, row),
        MouseEventKind::Down(MouseButton::Right),
    );
    let tree = rendered_point(&mut app, "Show tree", 120, 24);
    pointer_event(&mut app, tree, MouseEventKind::Down(MouseButton::Left));
    assert!(app.current().change_tree);
    draw(&mut app, 120, 24);
    let at = (0..24)
        .flat_map(|y| (0..20).map(move |x| (x, y)))
        .find(|&p| app.layout.hit(p.into()) == Some(Action::Worktrees(WorktreeAction::Switch(0))))
        .unwrap();
    pointer_event(&mut app, at, MouseEventKind::Down(MouseButton::Right));
    rendered_point(&mut app, "New shell here", 120, 24);
    app.handle(Event::Resize(50, 15)).unwrap();
    assert!(!app.overlay.is::<crate::context_menu::Menu>());
}

#[test]
fn saved_items_search_review_follow_parent_and_return_to_the_worktree() {
    use saved::Choice;
    use subline_core::artifacts::{Library, New};
    for (width, height) in [(44, 10), (120, 24)] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let mut app = App::new(vec![path.clone()]).unwrap();
        let mut library = Library::open(&path.join(".history")).unwrap();
        let first = New {
            project: &path,
            worktree: &path,
            kind: "text",
            title: "First idea",
            note: "Request",
            session: None,
            revision: None,
            parent: None,
        };
        let request = library.save(first, b"Compare the options").unwrap();
        let answer = library
            .save(
                New {
                    parent: Some(request.id),
                    kind: "json",
                    title: "Decision",
                    note: "",
                    ..first
                },
                br#"{"size":2}"#,
            )
            .unwrap();
        let point = rendered_point(&mut app, "Saved", width, height);
        assert_eq!(app.layout.hit(point.into()), Some(Action::Saved));
        app.overlay
            .open(saved::Browser::new(library, &path).unwrap());
        key(&mut app, Key::Char('D'));
        let at = rendered_point(&mut app, "Decision", width, height);
        assert_eq!(
            app.layout.hit(at.into()),
            Some(Action::Browse(Choice::Row(0)))
        );
        click(&mut app, Action::Browse(Choice::Row(0)));
        assert_eq!(
            app.overlay
                .get::<crate::saved::Browser>()
                .unwrap()
                .detail
                .as_ref()
                .unwrap()
                .entry
                .id,
            answer.id
        );
        rendered_point(&mut app, "size", width, height);
        for _ in 0..4 {
            key(&mut app, Key::PageDown);
        }
        rendered_point(&mut app, "size", width, height);
        click(&mut app, Action::Browse(Choice::Parent));
        rendered_point(&mut app, "First idea", width, height);
        key(&mut app, Key::Esc);
        assert_eq!(
            app.overlay.get::<crate::saved::Browser>().unwrap().query,
            "D"
        );
        key(&mut app, Key::Enter);
        rendered_point(&mut app, "Decision", width, height);
        click(&mut app, Action::Browse(Choice::Close));
        assert!(!app.overlay.is::<crate::saved::Browser>());
        assert!(app.current().tabs.is_empty());
    }
}

#[test]
fn opening_saved_does_not_forward_input_to_an_attached_program() {
    use subline_core::artifacts::Library;
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let store = Library::open(&root.path().join("saved")).unwrap();
    app.attached = true;
    app.overlay
        .open(saved::Browser::new(store, root.path()).unwrap());
    let paste = Event::Paste("design\n".to_owned());
    assert!(app.redraw_for_input(&paste));
    app.handle(paste).unwrap();
    assert_eq!(
        app.overlay.get::<crate::saved::Browser>().unwrap().query,
        "design"
    );
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::saved::Browser>() && app.attached);
    assert!(!app.redraw_for_input(&Event::Paste("text".into())));
    let browser = || {
        let store = Library::open(&root.path().join("saved")).unwrap();
        saved::Browser::new(store, root.path()).unwrap()
    };
    app.overlay.open(browser());
    app.interrupted = true;
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::saved::Browser>() && !app.interrupted);
    app.overlay.open(browser());
    app.replace_catalog(vec![], vec![]).unwrap();
    assert!(!app.overlay.is::<crate::saved::Browser>());
}

#[test]
fn file_panes_pan_and_wrap_independently_without_changing_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    for name in ["a.rs", "b.md"] {
        let path = root.join(name);
        fs::write(&path, "abcdefgh long text ".repeat(200)).unwrap();
        app.current_mut().open(Page::File(path));
    }
    app.current_mut()
        .place(0, 1, Some(dock::Edge::Right))
        .unwrap();
    app.current_mut().select(1);
    app.load().unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::Files(FileAction::Pan(0, 8)));
    rendered_point(&mut app, "Col 9", 180, 24);
    draw(&mut app, 120, 24);
    let body = app
        .layout
        .geometry
        .panes
        .iter()
        .find(|p| p.tab == 0)
        .unwrap()
        .body();
    app.handle(Event::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: body.x,
        row: body.y,
        modifiers: KeyModifiers::SHIFT,
    }))
    .unwrap();
    assert_eq!(app.file_preview(0).unwrap().view().left, 12);
    pointer_event(&mut app, (body.x, body.y), MouseEventKind::ScrollLeft);
    assert_eq!(app.file_preview(0).unwrap().view().left, 8);
    click(&mut app, Action::Files(FileAction::Wrap(0)));
    pointer_event(&mut app, (body.x, body.y), MouseEventKind::ScrollDown);
    let passive = app.file_preview(0).unwrap().view();
    assert!(passive.wrap && passive.byte > 0);
    assert_eq!(app.current().active, Some(1));
    assert_eq!(app.file_preview(1).unwrap().view(), Default::default());

    app.handle(Event::Key(KeyEvent::new(Key::Right, KeyModifiers::CONTROL)))
        .unwrap();
    assert_eq!(app.file_preview(1).unwrap().view().left, 8);
    app.handle(Event::Key(KeyEvent::new(
        Key::Char('G'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )))
    .unwrap();
    assert!(app.file_preview(1).unwrap().view().wrap);
    app.act(Action::Tabs(TabAction::Select(0))).unwrap();
    draw(&mut app, 120, 24);
    assert_eq!(app.file_preview(0).unwrap().view(), passive);
    click(&mut app, Action::Files(FileAction::Wrap(1)));
    let view = app.file_preview(1).unwrap().view();
    assert!(!view.wrap);
    assert_eq!(view.left, 8);
}

#[test]
fn compact_file_preview_has_pan_and_wrap_controls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("text.md");
    fs::write(&path, "a long line ".repeat(25)).unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    app.current_mut().open(Page::File(path));
    app.load().unwrap();
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Pan(0, 8)));
    assert_eq!(app.file_preview(0).unwrap().view().left, 8);
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Wrap(0)));
    assert!(app.file_preview(0).unwrap().view().wrap);
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Wrap(0)));
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Pan(0, -8)));
    assert_eq!(app.file_preview(0).unwrap().view().left, 0);
}

#[test]
fn style_gallery_previews_every_option_and_preserves_choices_on_back() {
    use settings::{Control, Field};
    use subline_terminal_proto::activity::MotionStyle;
    for (width, height) in [(44, 10), (76, 15), (120, 24), (120, 32)] {
        let mut app = App::new(vec![]).unwrap();
        app.open_settings();
        draw(&mut app, width, height);
        click(&mut app, Action::Preference(Control::Styles));
        draw(&mut app, width, height);
        assert!(app.layout.next_frame.is_some());
        for style in MotionStyle::ALL {
            click(&mut app, Action::Preference(Control::Style(style)));
            assert_eq!(app.preferences.activity_style, style);
            draw(&mut app, width, height);
            key(&mut app, Key::Char(' '));
            draw(&mut app, width, height);
        }
        key(&mut app, Key::Down);
        key(&mut app, Key::Esc);
        assert_eq!(app.preferences.activity_style, MotionStyle::Scan);
        key(&mut app, Key::Char(' '));
        key(&mut app, Key::Right);
        key(&mut app, Key::Enter);
        assert_eq!(app.preferences.activity_style, MotionStyle::Orbit);
        draw(&mut app, width, height);
        click(
            &mut app,
            Action::Preference(Control::Choose(Field::Motion, 0)),
        );
        click(&mut app, Action::Preference(Control::Styles));
        draw(&mut app, width, height);
        assert!(app.layout.next_frame.is_none());
        click(&mut app, Action::Preference(Control::Back));
        key(&mut app, Key::Esc);
        assert_eq!(app.preferences, settings::Preferences::default());
    }
}

#[test]
fn text_effects_preview_separately_and_keep_the_same_targets() {
    use settings::{Control, Field};
    use subline_terminal_proto::activity::TextEffect;
    for (width, height) in [(44, 10), (76, 15), (120, 32)] {
        let mut app = App::new(vec![]).unwrap();
        app.open_settings();
        draw(&mut app, width, height);
        if height == 10 {
            click(
                &mut app,
                Action::Preference(Control::Jump(Field::Declared(&crate::files::WRAP))),
            );
            draw(&mut app, width, height);
        }
        for field in [Field::TextEffect, Field::WaitingEffect] {
            click(&mut app, Action::Preference(Control::Effects(field)));
            for effect in TextEffect::ALL {
                draw(&mut app, width, height);
                assert!(app.layout.next_frame.is_some());
                click(&mut app, Action::Preference(Control::Effect(effect)));
                assert_eq!(field.selected(&app.preferences), effect as usize);
                key(&mut app, Key::Char(' '));
            }
            key(&mut app, Key::Esc);
            key(&mut app, Key::Right);
            assert_eq!(
                field.selected(&app.preferences),
                TextEffect::Highlight as usize
            );
            key(&mut app, Key::Char(' '));
            key(&mut app, Key::Down);
            key(&mut app, Key::Enter);
            assert_eq!(
                field.selected(&app.preferences),
                TextEffect::Aurora as usize
            );
            draw(&mut app, width, height);
            click(&mut app, Action::Preference(Control::Choose(field, 0)));
            assert_eq!(
                field.selected(&app.preferences),
                TextEffect::Highlight as usize
            );
            draw(&mut app, width, height);
            if field == Field::TextEffect {
                assert_eq!(app.preferences.waiting_effect, TextEffect::Breathe);
            }
        }
        click(
            &mut app,
            Action::Preference(Control::Choose(Field::Motion, 0)),
        );
        click(
            &mut app,
            Action::Preference(Control::Effects(Field::WaitingEffect)),
        );
        draw(&mut app, width, height);
        assert!(app.layout.next_frame.is_none());
        click(&mut app, Action::Preference(Control::Back));
        key(&mut app, Key::Esc);
        assert_eq!(app.preferences, settings::Preferences::default());
    }
}

#[test]
fn settings_are_reachable_and_modal_even_in_compact_and_empty_workspaces() {
    use settings::{Control, Field};
    let root = tempfile::tempdir().unwrap();
    for paths in [vec![], vec![root.path().to_owned()]] {
        let mut app = App::new(paths).unwrap();
        for (width, height) in [(44, 10), (76, 15), (120, 24)] {
            draw(&mut app, width, height);
            click(&mut app, Action::Settings);
            draw(&mut app, width, height);
            let fields: Vec<_> = Field::visible(&app.preferences).collect();
            for field in fields {
                if field == Field::Theme {
                    continue;
                }
                key(&mut app, Key::Tab);
                draw(&mut app, width, height);
                assert_eq!(
                    app.overlay.get::<crate::settings::Dialog>().unwrap().focus,
                    field
                );
                for index in 0..field.options().len() {
                    let action = Action::Preference(Control::Choose(field, index));
                    assert!(
                        (0..height)
                            .any(|y| (0..width)
                                .any(|x| app.layout.hit((x, y).into()) == Some(action))),
                        "missing {action:?} at {width}×{height}"
                    );
                }
            }
            for control in [Control::Defaults, Control::Cancel, Control::Apply] {
                assert!(
                    (0..height).any(|y| (0..width).any(
                        |x| app.layout.hit((x, y).into()) == Some(Action::Preference(control))
                    ))
                );
            }
            key(&mut app, Key::Char('q'));
            assert!(app.overlay.is::<crate::settings::Dialog>());
            key(&mut app, Key::Home);
            draw(&mut app, width, height);
            click(
                &mut app,
                Action::Preference(Control::Choose(Field::Shortcuts, 1)),
            );
            assert!(app.show_keys());
            click(&mut app, Action::Preference(Control::Cancel));
            assert!(!app.show_keys());
            assert!(!app.overlay.is::<crate::settings::Dialog>());
            key(&mut app, Key::Char(','));
            key(&mut app, Key::Up);
            key(&mut app, Key::Right);
            assert!(app.preferences.on(&crate::files::WRAP));
            key(&mut app, Key::Esc);
            assert_eq!(app.preferences, settings::Preferences::default());
        }
    }
}

#[test]
fn settings_keep_terminal_input_and_focus_until_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.attached = true;
    draw(&mut app, 120, 24);
    click(&mut app, Action::Settings);
    assert!(app.attached);
    assert!(app.redraw_for_input(&Event::Key(Key::Esc.into())));
    app.handle(Event::Paste("input".into())).unwrap();
    key(&mut app, Key::Char('q'));
    app.handle(Event::Resize(44, 10)).unwrap();
    draw(&mut app, 44, 10);
    key(&mut app, Key::Esc);
    assert!(app.attached && !app.overlay.is::<crate::settings::Dialog>() && !app.interrupted);
}

#[test]
fn new_file_wrap_default_never_overwrites_a_tab_choice() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("a.md"), "line ".repeat(120)).unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.preferences.choose(&crate::files::WRAP, 1);
    app.open_right(Some(0)).unwrap();
    assert!(app.current().tabs[0].text_view.wrap);
    app.act(Action::Files(FileAction::Wrap(0))).unwrap();
    app.open_right(Some(0)).unwrap();
    assert!(!app.current().tabs[0].text_view.wrap);
}

fn pointer_at((column, row): (u16, u16), kind: MouseEventKind) -> Event {
    Event::Mouse(MouseEvent {
        column,
        row,
        kind,
        modifiers: KeyModifiers::NONE,
    })
}

#[test]
fn usage_popup_captures_input_and_keeps_the_previous_focus() {
    let root = tempfile::tempdir().unwrap();
    for paths in [vec![], vec![root.path().to_owned()]] {
        let mut app = App::new(paths).unwrap();
        let attached = !app.trees.is_empty();
        app.attached = attached;
        app.usage.codex.short = Some(usage::Window {
            used: 45,
            reset: u64::MAX,
        });
        draw(&mut app, 120, 24);
        click(&mut app, Action::Usage);
        assert!(app.overlay.is::<crate::usage::Details>() && !app.layout.usage_area.is_empty());
        app.handle(Event::Paste("not for the terminal".into()))
            .unwrap();
        key(&mut app, Key::Char('q'));
        assert!(app.overlay.is::<crate::usage::Details>() && !app.interrupted);
        let area = app.layout.usage_area;
        let down = MouseEventKind::Down(MouseButton::Left);
        app.handle(pointer_at((area.x + 2, area.y + 1), down))
            .unwrap();
        assert!(app.overlay.is::<crate::usage::Details>());
        app.handle(pointer_at((118, 23), down)).unwrap();
        assert!(
            !app.overlay.is::<crate::usage::Details>()
                && !app.overlay.is::<crate::settings::Dialog>()
        );
        assert_eq!(app.attached, attached);
        app.attached = false;
        draw(&mut app, 44, 10);
        key(&mut app, Key::Char('U'));
        draw(&mut app, 44, 10);
        assert!(app.overlay.is::<crate::usage::Details>());
        key(&mut app, Key::Esc);
        assert!(!app.overlay.is::<crate::usage::Details>());
        app.preferences.usage = false;
        draw(&mut app, 120, 24);
        key(&mut app, Key::Char('U'));
        assert!(!app.overlay.is::<crate::usage::Details>());
        assert!((0..120).all(|x| app.layout.hit((x, 23).into()) != Some(Action::Usage)));
    }
}

#[test]
fn hover_and_tap_change_the_control_without_activating_on_motion() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().to_owned()]).unwrap();
    app.preferences.shortcuts = true;
    let mut terminal = Terminal::new(TestBackend::new(140, 24)).unwrap();
    let mut render = |app: &mut App| {
        terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
        terminal.backend().buffer().clone()
    };
    let initial = render(&mut app);
    let at = (0..140)
        .find(|&x| {
            app.layout.hit((x, 0).into()) == Some(Action::View(ViewAction::Select(Panel::Agents)))
        })
        .unwrap();
    let hover = pointer_at((at, 0), MouseEventKind::Moved);
    assert!(app.redraw_for_input(&hover));
    app.handle(hover).unwrap();
    let hovered = render(&mut app);
    assert_ne!(initial[(at, 0)].bg, hovered[(at, 0)].bg);
    assert_eq!(app.current().panel, Panel::Files);
    assert!(!app.redraw_for_input(&pointer_at((at + 1, 0), MouseEventKind::Moved)));
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle(pointer_at((at, 0), kind)).unwrap();
    }
    let pressed = render(&mut app);
    assert_eq!(app.current().panel, Panel::Agents);
    assert_eq!(pressed[(at, 0)].bg, theme::get().blue);
    assert!(app.feedback.expire(Instant::now() + Duration::from_secs(1)));
    assert_ne!(render(&mut app)[(at, 0)].bg, pressed[(at, 0)].bg);
    app.handle(pointer_at((50, 20), MouseEventKind::Moved))
        .unwrap();
    let idle = render(&mut app);
    let key = (at..140).find(|&x| idle[(x, 0)].symbol() == "2").unwrap();
    assert_ne!(idle[(key, 0)].bg, idle[(key + 3, 0)].bg);
    assert_eq!(
        app.layout.hit((key, 0).into()),
        Some(Action::View(ViewAction::Select(Panel::Agents)))
    );
}
