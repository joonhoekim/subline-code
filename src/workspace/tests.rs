use crate::testing::*;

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
fn workspace_keeps_a_folder_team_together_without_moving_input() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().canonicalize().unwrap();
    let repo = folder.join("child");
    for name in ["child", "sibling"] {
        assert!(
            std::process::Command::new("git")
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
