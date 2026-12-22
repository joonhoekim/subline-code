use crate::{context_menu::Close, testing::*};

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

fn titles(app: &App) -> Vec<String> {
    let w = app.current();
    (0..w.tabs.len()).map(|i| w.tab_title(i)).collect()
}

#[test]
fn closed_tabs_come_back_in_reverse_with_their_place_and_name() {
    let temp = tempfile::tempdir().unwrap();
    for name in ["a", "b"] {
        fs::write(temp.path().join(name), "content\n".repeat(100)).unwrap()
    }
    let mut app = App::new(vec![temp.path().to_owned()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    key(&mut app, Key::PageDown);
    let top = app.current().files.top();
    app.current_mut().tabs[0].name = Some("Plan".into());
    click(&mut app, Action::View(ViewAction::Open(1)));
    app.current_mut().open(Page::Terminal(9));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    for _ in 0..3 {
        key(&mut app, Key::Char('x'));
    }
    assert!(app.current().tabs.is_empty());
    // The session of the terminal is not there any more.
    key(&mut app, Key::Char('X'));
    key(&mut app, Key::Char('X'));
    assert_eq!(titles(&app).len(), 2);
    assert!(!app.current().has_closed());
    let plan = titles(&app).iter().position(|t| t == "Plan").unwrap();
    click(&mut app, Action::Tabs(TabAction::Select(plan)));
    assert_eq!(app.current().files.top(), top);
}

#[test]
fn a_closed_terminal_comes_back_only_with_the_same_program() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    let mut session = session_row(9, None, &root);
    session.identity = Some("50:boot:1".into());
    app.trees[0].sessions = vec![session.clone()];
    let w = app.current_mut();
    w.open(Page::Terminal(9));
    w.put_away(0);
    assert!(w.has_closed());
    // The daemon started again and counts from the beginning.
    w.sessions[0].identity = Some("70:boot:2".into());
    assert!(!w.has_closed() && !w.reopen());
    w.sessions = vec![session];
    w.open(Page::Terminal(9));
    w.put_away(0);
    assert!(w.reopen());
    assert_eq!(w.tabs[0].page, Page::Terminal(9));
}

#[test]
fn a_pinned_tab_stays_until_it_is_unpinned() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    let all = app.current().tabs.len();
    let page = app.current().tabs[1].page.clone();
    click_tab(&mut app, 1);
    app.act(Action::Tabs(TabAction::Pin(1))).unwrap();
    rendered_point(&mut app, "◆", 150, 24);
    let why = app.close_tabs(1, Close::Selected).unwrap_err();
    assert!(why.contains("pinned"), "{why}");
    assert_eq!(app.current().tabs.len(), all);
    app.close_tabs(1, Close::All).unwrap();
    assert_eq!(app.current().tabs.len(), 1);
    assert!(app.current().tabs[0].page == page);
    app.act(Action::Tabs(TabAction::Pin(0))).unwrap();
    app.close_tabs(0, Close::Selected).unwrap();
    assert!(app.current().tabs.is_empty());
}

fn click_tab(app: &mut App, i: usize) {
    select_tab(app, i, KeyModifiers::NONE);
}

#[test]
fn a_tab_takes_the_name_the_user_gives_it_and_an_empty_one_gives_it_back() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = tab_fixture(tmp.path());
    click_tab(&mut app, 0);
    let own = titles(&app)[0].clone();
    app.act(Action::Tabs(TabAction::Name(0))).unwrap();
    for c in " Plan ".chars() {
        key(&mut app, Key::Char(c));
    }
    key(&mut app, Key::Enter);
    assert!(titles(&app)[0].ends_with("Plan"), "{:?}", titles(&app));
    rendered_point(&mut app, "Plan", 150, 24);
    app.act(Action::Tabs(TabAction::Name(0))).unwrap();
    for _ in 0..4 {
        key(&mut app, Key::Backspace);
    }
    key(&mut app, Key::Enter);
    assert_eq!(titles(&app)[0], own);
}
