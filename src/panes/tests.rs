use crate::testing::*;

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
        Action::Agents(crate::app::AgentAction::LaunchIn(3))
    ));
    assert!(visible(
        &app,
        strips[1].0,
        Action::Agents(crate::app::AgentAction::Launch)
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
