use crate::testing::*;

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
