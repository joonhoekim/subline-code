use crate::testing::*;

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
            from: None,
            lines: None,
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
