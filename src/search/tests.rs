use super::*;
use crate::{app::SearchAction, testing::*};

fn fixture() -> (tempfile::TempDir, PathBuf, App) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join("a.md"), "one\ntwo needle\n").unwrap();
    let text = "x\n".repeat(50) + "\t한 needle\n" + &"y\n".repeat(50) + "needles\n";
    fs::write(root.join("src/b.rs"), text).unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    (dir, root, app)
}

fn settle(app: &mut App) {
    let end = Instant::now() + Duration::from_secs(20);
    while app.current().search.running() {
        assert!(Instant::now() < end, "timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(2));
    }
    draw(app, 120, 24);
}

fn shown(app: &App) -> (PathBuf, usize) {
    let Some(Page::File(path)) = app.current().page() else {
        panic!("no file")
    };
    (path.clone(), app.current().files.top())
}

#[test]
fn a_query_runs_as_it_is_typed_and_its_matches_open_one_after_another() {
    let (_dir, root, mut app) = fixture();
    key(&mut app, Key::Char('/'));
    // Letters that are commands elsewhere are text here.
    for c in "needle".chars() {
        key(&mut app, Key::Char(c));
    }
    assert_eq!(app.current().tabs.len(), 1);
    settle(&mut app);
    let search = &app.current().search;
    assert_eq!((search.count, search.groups.len()), (3, 2));
    key(&mut app, Key::Enter);
    assert!(!app.current().search.running(), "the answer is on screen");
    key(&mut app, Key::Enter);
    assert_eq!(shown(&app).0, root.join("a.md"));
    // From the file on, the results stay one key away.
    for line in [50, 101] {
        key(&mut app, Key::F(4));
        draw(&mut app, 120, 24);
        let (path, top) = shown(&app);
        assert_eq!(path, root.join("src/b.rs"));
        let height = usize::from(app.layout.body.height);
        assert!((top..top + height).contains(&line), "{top}");
    }
    app.act(Action::Search(SearchAction::Step(1))).unwrap();
    assert_eq!(shown(&app).0, root.join("a.md"));
    app.act(Action::Search(SearchAction::Step(-1))).unwrap();
    assert_eq!(shown(&app).0, root.join("src/b.rs"));
}

#[test]
fn every_part_of_the_page_answers_to_the_pointer_in_a_small_window() {
    let (_dir, root, mut app) = fixture();
    click(&mut app, Action::Search(SearchAction::Show));
    app.handle(Event::Paste("NEEDLE\nmore".into())).unwrap();
    settle(&mut app);
    assert_eq!(app.current().search.count, 3);
    app.wide = true;
    draw(&mut app, 44, 14);
    click(
        &mut app,
        Action::Search(SearchAction::Focus(Focus::Exclude)),
    );
    for c in "*.md".chars() {
        key(&mut app, Key::Char(c));
    }
    settle(&mut app);
    assert_eq!(app.current().search.count, 2);
    draw(&mut app, 44, 14);
    click(&mut app, Action::Search(SearchAction::Toggle(Toggle::Word)));
    settle(&mut app);
    assert_eq!(app.current().search.count, 1);
    draw(&mut app, 44, 14);
    click(&mut app, Action::Search(SearchAction::Row((0, None))));
    assert!(app.current().search.groups[0].folded);
    draw(&mut app, 44, 14);
    click(&mut app, Action::Search(SearchAction::Row((0, None))));
    draw(&mut app, 44, 14);
    click(&mut app, Action::Search(SearchAction::Row((0, Some(0)))));
    assert_eq!(shown(&app).0, root.join("src/b.rs"));
}

#[test]
fn keys_leave_the_fields_and_reach_the_window_again() {
    let (_dir, _root, mut app) = fixture();
    key(&mut app, Key::Char('/'));
    key(&mut app, Key::Char('q'));
    key(&mut app, Key::Tab);
    assert_eq!(app.current().search.focus, Focus::Include);
    key(&mut app, Key::Esc);
    assert_eq!(app.current().search.focus, Focus::Results);
    key(&mut app, Key::Char('?'));
    assert!(app.overlay.is::<ui::Help>());
    key(&mut app, Key::Esc);
    key(&mut app, Key::Esc);
    assert_eq!(app.current().active, None);
    // Without its tab a search ends.
    key(&mut app, Key::Char('/'));
    key(&mut app, Key::Char('x'));
    app.handle(Event::Key(KeyEvent::new(
        Key::Char('w'),
        KeyModifiers::CONTROL,
    )))
    .unwrap();
    app.tick();
    assert!(app.current().tabs.is_empty() && !app.current().search.running());
}

#[test]
fn a_search_that_lost_its_tab_starts_over_and_enter_leaves_a_running_one_alone() {
    let (_dir, _root, mut app) = fixture();
    let close = |app: &mut App| {
        let w = KeyEvent::new(Key::Char('w'), KeyModifiers::CONTROL);
        app.handle(Event::Key(w)).unwrap();
        app.tick();
    };
    key(&mut app, Key::Char('/'));
    app.handle(Event::Paste("needle".into())).unwrap();
    key(&mut app, Key::Enter);
    let search = &mut app.current_mut().search;
    assert!(search.run.is_some());
    // A result that is there shows whether the search began again.
    search.count = 7;
    search.focus = Focus::Query;
    key(&mut app, Key::Enter);
    assert_eq!(app.current().search.count, 7);
    close(&mut app);
    assert!(!app.current().search.running());
    key(&mut app, Key::Char('/'));
    settle(&mut app);
    assert_eq!(app.current().search.count, 3);
    // A complete answer is still there.
    close(&mut app);
    key(&mut app, Key::Char('/'));
    assert!(!app.current().search.running());
    assert_eq!(app.current().search.count, 3);
}

#[test]
fn results_that_arrive_leave_the_chosen_row_alone() {
    let hit = |path: &str, line| Hit {
        path: path.into(),
        line,
        column: 0,
        text: "text".into(),
        ranges: vec![],
    };
    let mut search = Search::default();
    search.add(hit("m", 1));
    search.add(hit("c", 1));
    assert_eq!(search.cursor, (0, Some(0)));
    search.select((1, Some(0)));
    search.add(hit("a", 1));
    search.add(hit("z", 1));
    assert_eq!(search.cursor, (2, Some(0)));
    assert_eq!(search.groups[2].path, PathBuf::from("m"));
    search.fold(true);
    search.step(1);
    assert!(!search.groups[2].folded);
    assert_eq!(search.cursor, (2, Some(0)));
}

#[test]
fn a_folder_menu_limits_the_search_to_it() {
    let (_dir, root, mut app) = fixture();
    app.search_below(&root.join("src")).unwrap();
    app.handle(Event::Paste("needle".into())).unwrap();
    settle(&mut app);
    assert_eq!(app.current().search.groups.len(), 1);
}
