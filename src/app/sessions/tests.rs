use crate::testing::*;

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
        away: false,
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
        resume: None,
        cwd: None,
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

fn past(program: &str, id: &str, cwd: &Path) -> subline_terminal_proto::Agent {
    subline_terminal_proto::Agent {
        transcript: None,
        resume: Some(format!("{program} --resume {id}")),
        cwd: Some(cwd.to_str().unwrap().into()),
        at_ms: 1,
    }
}

#[test]
fn resuming_goes_to_the_session_that_runs_the_conversation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut app = App::new(vec![root.into()]).unwrap();
    let mut first = session_row(8, None, root);
    first.agents = vec![past("claude", "b", root), past("claude", "a", root)];
    let mut second = session_row(9, None, root);
    second.agents = vec![past("claude", "a", root)];
    second.agent_program = Some("claude".into());
    app.update(Ok(vec![first, second]));
    let row = (0..app.current().agent_count())
        .find(|&i| matches!(app.current().agent_page(i), Some(Page::Conversation(_))))
        .unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    click(&mut app, Action::View(ViewAction::Open(row)));
    rendered_point(&mut app, "Go to session", 120, 24);
    key(&mut app, Key::Char('O'));
    assert_eq!(app.terminal(), Some(9));
    assert!(app.starting.is_none());
}

#[test]
fn a_conversation_that_cannot_resume_says_why() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    let record = |program: &str, cwd: &str| workspace::Record {
        session: "earlier".into(),
        transcript: None,
        resume: Some(format!("{program} --resume a1")),
        cwd: Some(cwd.into()),
        at: 0,
    };
    let tree = app.current().tree.clone();
    let start = |r| crate::agents::resume::start(&r, &tree, &[], true).unwrap_err();
    assert!(start(record("claude", "/gone/away")).contains("folder is gone"));
    assert!(start(record("unheard-of", "/")).contains("No agent named"));
    let mut unknown = record("claude", "/");
    unknown.resume = None;
    app.current_mut().open(Page::Conversation(unknown));
    draw(&mut app, 80, 24);
    let error = app.handle(Event::Key(Key::Char('O').into())).unwrap_err();
    assert!(error.contains("which conversation"));
}

#[test]
fn a_session_opens_again_after_its_tab_lost_the_connection() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let rows = vec![session_row(7, None, root.path())];
    app.update(Ok(rows.clone()));
    app.act(Action::Sessions(SessionAction::Open(7))).unwrap();
    app.current_mut().open(Page::File(root.path().join("a")));
    app.focus_session = None;
    app.update(Err("offline".into()));
    app.update(Ok(rows));
    assert!(app.current().session(7).is_none());
    app.act(Action::Sessions(SessionAction::Open(7))).unwrap();
    assert_eq!(app.terminal(), Some(7));
    assert_eq!(app.focus_session, Some(7));
    assert!(app.current().session(7).is_some());
}
