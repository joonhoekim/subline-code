use crate::testing::*;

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
    let deadline = Instant::now() + Duration::from_secs(60);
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
