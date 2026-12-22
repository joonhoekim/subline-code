use crate::testing::*;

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
