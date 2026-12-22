use super::*;
use crate::testing::*;

fn window(root: &Path) -> App {
    for name in ["mine", "a", "b", "c"] {
        fs::write(root.join(name), "one\ntwo\nthree\n").unwrap();
    }
    let mut app = App::new(vec![root.into()]).unwrap();
    app.act(Action::View(ViewAction::Select(Panel::Files)))
        .unwrap();
    app.open_file(&root.join("mine"), None).unwrap();
    draw(&mut app, 120, 24);
    app
}

fn file(path: &Path, line: u32) -> Target {
    Target::File {
        path: path.into(),
        place: Some((line, None)),
    }
}

fn told(step: Step) -> Result<String, String> {
    match step {
        Step::Done(Answer::Shown(text)) => Ok(text),
        Step::Done(Answer::Refused(text)) => Err(text),
        _ => panic!("the window wants to read something"),
    }
}

fn show(app: &mut App, target: &Target, focus: bool) -> Result<String, String> {
    let result = told(app.receive(target, focus, Read::default()));
    draw(app, 120, 24);
    result
}

fn pages(app: &App) -> Vec<String> {
    let w = app.current();
    w.tabs.iter().map(|t| t.page.title(w)).collect()
}

#[test]
fn files_opened_by_a_command_share_a_tab_and_leave_the_user_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = window(&root);
    for name in ["a", "b", "c"] {
        let text = show(&mut app, &file(&root.join(name), 3), false).unwrap();
        assert!(text.contains(&format!("{name}:3")), "{text}");
        assert_eq!(pages(&app), ["mine", name]);
        assert_eq!(app.current().active, Some(0));
    }
    // A page the user is on keeps its tab and its place.
    show(&mut app, &file(&root.join("mine"), 2), false).unwrap();
    assert_eq!(pages(&app), ["mine", "c"]);
    show(&mut app, &file(&root.join("a"), 2), false).unwrap();
    click(&mut app, Action::Incoming(IncomingAction::Show));
    assert_eq!(app.current().page(), Some(&Page::File(root.join("a"))));
    assert!(app.incoming.notice.is_none());
    // The user has seen it, so the next one gets a tab of its own.
    show(&mut app, &file(&root.join("b"), 1), false).unwrap();
    assert_eq!(pages(&app), ["mine", "a", "b"]);
    click(&mut app, Action::Incoming(IncomingAction::Dismiss));
    assert!(app.incoming.notice.is_none());
    assert_eq!(pages(&app).len(), 3);
}

#[test]
fn the_line_of_an_offered_file_is_shown_when_its_tab_is() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = window(&root);
    fs::write(root.join("long"), "line\n".repeat(400)).unwrap();
    show(&mut app, &file(&root.join("long"), 300), false).unwrap();
    app.act(Action::Tabs(TabAction::Select(1))).unwrap();
    draw(&mut app, 120, 24);
    assert!((275..300).contains(&app.current().files.top()));
    assert!(app.current().tabs[1].goal.is_none());
    app.poll_incoming();
    assert!(app.incoming.notice.is_none(), "the user is there");
    // The page in front does not move by itself, so the way there stays.
    show(&mut app, &file(&root.join("long"), 20), false).unwrap();
    app.poll_incoming();
    assert!(app.incoming.notice.is_some());
    click(&mut app, Action::Incoming(IncomingAction::Show));
    assert!(app.current().files.top() < 20);
}

#[test]
fn focus_moves_only_when_asked_and_never_from_a_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = window(&root);
    app.update(Ok(vec![session_row(7, None, &root)]));
    app.current_mut().open(Page::Terminal(7));
    app.attached = true;
    show(&mut app, &file(&root.join("a"), 1), false).unwrap();
    assert!(app.attached && app.terminal() == Some(7));
    app.overlay.open(ui::Help::default());
    let text = show(&mut app, &file(&root.join("b"), 1), true).unwrap();
    assert!(text.contains("dialog"), "{text}");
    assert!(app.overlay.is::<ui::Help>() && app.terminal() == Some(7));
    app.close_overlay();
    app.attached = true;
    show(&mut app, &file(&root.join("c"), 1), true).unwrap();
    assert_eq!(app.current().page(), Some(&Page::File(root.join("c"))));
    assert!(!app.attached);
    // What the user was typing for the terminal does not quit the window.
    assert!(app.handle(Event::Key(Key::Char('q').into())).unwrap());
    app.incoming.guard = Some(Instant::now());
    assert!(!app.handle(Event::Key(Key::Char('q').into())).unwrap());
}

#[test]
fn a_path_outside_the_projects_is_looked_for_once_and_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let inside = root.join("inside");
    fs::create_dir(&inside).unwrap();
    let mut app = window(&inside);
    fs::write(root.join("outside"), "").unwrap();
    let target = file(&root.join("outside"), 1);
    let Step::Discover(paths, false) = app.receive(&target, false, Read::default()) else {
        panic!("new worktrees can hold it");
    };
    let trees = crate::projects::discover(&paths);
    let read = Read {
        catalog: Some((paths, trees)),
        ..Read::default()
    };
    let error = told(app.receive(&target, false, read)).unwrap_err();
    assert!(error.contains("no project"), "{error}");
    assert!(app.incoming.notice.is_none());
}

#[test]
fn changes_and_worktrees_are_offered_in_the_worktree_that_holds_them() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in ["one", "two"] {
        git(&root, &["init", "-q", "-b", "main", name]);
        fs::write(root.join(name).join("new"), "text").unwrap();
    }
    let (one, two) = (root.join("one"), root.join("two"));
    let mut app = App::new(vec![one, two.clone()]).unwrap();
    let diff = |name: &str| Target::Diff {
        path: two.join(name).into(),
    };
    let ask = |app: &mut App, target: &Target| {
        let Step::Scan(root, None) = app.receive(target, false, Read::default()) else {
            panic!("the changes are not known yet");
        };
        let report = crate::changes::scan(&root, None);
        let read = Read {
            report: Some((root, report)),
            ..Read::default()
        };
        told(app.receive(target, false, read))
    };
    assert!(
        ask(&mut app, &diff("same"))
            .unwrap_err()
            .contains("No changes")
    );
    ask(&mut app, &diff("new")).unwrap();
    assert_eq!((app.selected, app.current().tabs.len()), (0, 0));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Incoming(IncomingAction::Show));
    assert_eq!(app.selected, 1);
    assert!(matches!(app.current().page(), Some(Page::Diff(_))));
    assert!(app.diff.iter().any(|line| line == "+text"));
    let one = Target::Worktree {
        path: app.roots[0].clone().into(),
    };
    show(&mut app, &one, false).unwrap();
    assert_eq!(app.selected, 1);
    key(&mut app, Key::Char('O'));
    assert_eq!(app.selected, 0);
}

#[test]
fn a_session_belongs_to_the_window_that_shows_it_or_its_nearest_parent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = window(&root);
    let rows = [(7, None), (8, Some(7)), (9, Some(99)), (10, None)];
    let rows = rows.map(|(id, parent)| session_row(id, parent, &root));
    app.update(Ok(rows.into()));
    app.workers.push(crate::sessions::Worker {
        id: 30,
        parent: 8,
        name: "worker".into(),
    });
    app.current_mut().open(Page::Terminal(7));
    assert_eq!(app.near(7, None), Some(1));
    app.attached = true;
    assert_eq!(app.near(7, None), Some(0));
    assert_eq!(app.near(8, None), Some(2));
    assert_eq!(app.near(30, None), Some(4));
    assert_eq!(app.near(9, Some(99)), Some(3), "started from this window");
    assert_eq!(app.near(10, Some(99)), None);
}
