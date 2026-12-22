use crate::testing::*;

#[test]
fn changes_staged_and_committed_open_three_different_patches_for_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for value in ["initial", "branch", "index", "working"] {
        fs::write(root.join("shared"), format!("{value}\n")).unwrap();
        if value != "working" {
            git(&root, &["add", "shared"]);
        }
        if matches!(value, "initial" | "branch") {
            git(&root, &["commit", "--no-gpg-sign", "-m", value]);
        }
        if value == "initial" {
            git(&root, &["checkout", "-b", "topic"]);
        }
    }
    let mut app = App::new(vec![root]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    for (i, (old, new)) in [
        ("index", "working"),
        ("branch", "index"),
        ("initial", "branch"),
    ]
    .into_iter()
    .enumerate()
    {
        click(&mut app, Action::View(ViewAction::Open(i)));
        assert_eq!(app.current().tabs.len(), i + 1);
        assert!(app.patch().contains(&format!("-{old}")));
        assert!(app.patch().contains(&format!("+{new}")));
    }
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert!(app.patch().contains(&"+working".to_string()));
}

#[test]
fn changes_in_a_folder_open_distinct_diffs_and_skip_repository_headings() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let folder = root.join("space");
    for name in ["alpha", "clean", "omega"] {
        git(
            &root,
            &["init", "-q", "-b", "main", &format!("space/{name}")],
        );
    }
    let alpha = folder.join("alpha");
    git(
        &alpha,
        &["commit", "--allow-empty", "--no-gpg-sign", "-m", "Initial"],
    );
    git(&alpha, &["worktree", "add", "--detach", "../../outside"]);
    fs::write(root.join("outside/shared.rs"), "external\n").unwrap();
    fs::write(alpha.join("shared.rs"), "first\n").unwrap();
    git(&alpha, &["add", "shared.rs"]);
    fs::write(folder.join("omega/shared.rs"), "last\n").unwrap();
    let mut app = App::new(vec![folder]).unwrap();
    let mut worker = crate::sync::Updates::start();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    let deadline = Instant::now() + Duration::from_secs(60);
    while app.current().changes_requested {
        worker.tick(&mut app);
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    let report = &app.current().changes;
    assert_eq!(report.groups.len(), 3);
    assert_eq!(report.items.len(), 2);
    let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
    terminal.draw(|f| app.layout = ui::draw(f, &app)).unwrap();
    let panel = app.layout.right;
    let line = |y| {
        (panel.x..panel.right())
            .map(|x| terminal.backend().buffer()[(x, panel.y + y)].symbol())
            .collect::<String>()
    };
    assert!(line(2).contains("alpha"));
    assert!(line(3).contains("Staged"));
    assert!(line(4).contains("shared.rs"));
    assert!(line(5).contains("Clean"));
    assert!(line(6).contains("omega"));
    assert!(line(7).contains("Changes"));
    assert_eq!(app.layout.hit((panel.x + 3, panel.y + 5).into()), None);
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(app.current().tabs.is_empty());
    key(&mut app, Key::Enter);
    draw(&mut app, 120, 24);
    assert!(visible(&app, panel, Action::View(ViewAction::Open(0))));
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert_eq!(
        app.current().page(),
        Some(&Page::Diff("omega/shared.rs".into()))
    );
    assert!(app.patch().iter().any(|s| s == "+last"));
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert_eq!(
        app.current().page(),
        Some(&Page::Diff(crate::changes::Key {
            path: "alpha/shared.rs".into(),
            kind: crate::changes::Kind::Staged
        }))
    );
    assert!(app.patch().iter().any(|s| s == "+first"));
    assert_eq!(app.current().tabs.len(), 2);
    assert_eq!(app.selected, 0);
}

#[test]
fn scrolling_a_folder_keeps_the_repository_visible_and_folding_keeps_input() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for name in ["alpha", "beta"] {
        git(&root, &["init", "-q", name]);
        for i in 0..25 {
            fs::write(root.join(name).join(format!("file-{i:02}")), "demo").unwrap();
        }
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.set_changes(crate::changes::scan(
        &root,
        Some(&["alpha".into(), "beta".into()]),
    ));
    app.attached = true;
    draw(&mut app, 120, 24);
    let panel = app.layout.right;
    pointer_event(
        &mut app,
        (panel.x + 3, panel.y + 5),
        MouseEventKind::ScrollDown,
    );
    draw(&mut app, 120, 24);
    assert_eq!(app.current().change, 0);
    assert_eq!(
        app.layout.hit((panel.x + 3, panel.y + 2).into()),
        Some(Action::Changes(ChangeAction::Fold(0)))
    );
    assert_eq!(
        app.layout.hit((panel.x + 3, panel.y + 3).into()),
        Some(Action::View(ViewAction::Open(1)))
    );
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    assert!(app.attached);
    assert_eq!(
        app.layout.hit((panel.x + 3, panel.y + 3).into()),
        Some(Action::Changes(ChangeAction::Fold(1)))
    );
    assert!(visible(&app, panel, Action::View(ViewAction::Open(25))));
}

#[test]
fn changes_tree_preserves_diff_selection_and_separate_section_folds() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let file = root.join("src/ui/input.rs");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    for text in ["base", "branch", "index"] {
        fs::write(&file, format!("{text}\n")).unwrap();
        git(&root, &["add", "."]);
        if text != "index" {
            git(&root, &["commit", "--no-gpg-sign", "-m", text]);
        }
        if text == "base" {
            git(&root, &["checkout", "-b", "topic"]);
        }
    }
    fs::remove_dir_all(root.join("src")).unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    click(&mut app, Action::Changes(ChangeAction::Tree(true)));
    let panel = app.layout.right;
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert!(app.patch().iter().any(|line| line == "-index"));
    // Collapse src/ui for the deletion. Staged and committed use the same path.
    key(&mut app, Key::Backspace);
    draw(&mut app, 120, 24);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(2))));
    click(&mut app, Action::View(ViewAction::Open(2)));
    assert!(app.patch().iter().any(|line| line == "+branch"));
    let patch = app.patch();
    let diff = app.current().page().cloned();
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    click(&mut app, Action::Changes(ChangeAction::Tree(false)));
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(2))));
    key(&mut app, Key::Backspace);
    draw(&mut app, 120, 24);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(2))));
    key(&mut app, Key::Enter);
    key(&mut app, Key::Char('o'));
    draw(&mut app, 120, 24);
    click(&mut app, Action::Changes(ChangeAction::Fold(0)));
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(2))));
    assert_eq!(app.current().page(), diff.as_ref());
    assert_eq!(app.patch(), patch);
    fs::write(root.join("another"), "new").unwrap();
    app.current_mut().refresh_changes();
    let w = app.current();
    assert_eq!(w.change, 3);
    assert!(w.change_tree);
    assert!(w.change_rows().lines[w.change_rows().selected(0).unwrap()].folded);
    assert_eq!(w.tabs.len(), 2);
    assert_eq!(w.page(), diff.as_ref());
}

#[test]
fn changes_tree_uses_checkout_relative_folders_and_keeps_terminal_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for name in ["alpha", "beta"] {
        git(&root, &["init", "-q", name]);
        fs::create_dir(root.join(name).join("src")).unwrap();
        fs::write(root.join(name).join("src/file.rs"), name).unwrap();
    }
    let mut app = App::new(vec![root.clone()]).unwrap();
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.set_changes(crate::changes::scan(
        &root,
        Some(&["alpha".into(), "beta".into()]),
    ));
    app.attached = true;
    draw(&mut app, 120, 24);
    click(&mut app, Action::Changes(ChangeAction::Tree(true)));
    let panel = app.layout.right;
    // Each checkout has a heading, a section, one directory and one file.
    assert_eq!(app.current().change_rows().lines.len(), 8);
    click(&mut app, Action::Changes(ChangeAction::Fold(2)));
    assert!(app.attached);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(0))));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    click(&mut app, Action::Changes(ChangeAction::Fold(1)));
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(app.attached);
    click(&mut app, Action::View(ViewAction::Open(1)));
    assert!(app.patch().iter().any(|line| line == "+beta"));
    assert_eq!(
        app.current().page(),
        Some(&Page::Diff("beta/src/file.rs".into()))
    );
}

#[test]
fn changes_tree_keyboard_follows_display_order_and_reopens_the_selected_directory() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![temp.path().into()]).unwrap();
    app.focus_right = true;
    let w = app.current_mut();
    w.panel = Panel::Changes;
    w.set_changes(crate::changes::Report {
        items: ["a.txt", "src/z.rs", "src/a.rs"]
            .into_iter()
            .map(|path| crate::changes::Change {
                key: path.into(),
                status: "M".into(),
                from: None,
                lines: None,
                comparison: None,
            })
            .collect(),
        ..Default::default()
    });
    draw(&mut app, 44, 10);
    key(&mut app, Key::Char('o'));
    draw(&mut app, 44, 10);
    let panel = app.layout.right;
    for mode in [true, false] {
        assert!(visible(
            &app,
            panel,
            Action::Changes(ChangeAction::Tree(mode))
        ));
    }
    key(&mut app, Key::Up);
    assert_eq!(app.current().change, 1);
    key(&mut app, Key::Up);
    assert_eq!(app.current().change, 2);
    key(&mut app, Key::Backspace);
    draw(&mut app, 44, 10);
    assert!(!visible(&app, panel, Action::View(ViewAction::Open(1))));
    key(&mut app, Key::Down);
    assert_eq!(app.current().change, 0);
    key(&mut app, Key::Up);
    key(&mut app, Key::Enter);
    draw(&mut app, 44, 10);
    assert!(visible(&app, panel, Action::View(ViewAction::Open(1))));
    assert!(app.current().tabs.is_empty());
}

#[test]
fn rows_show_the_size_of_a_change_and_the_former_name_where_they_fit() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("before.rs"), "one\ntwo\nthree\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "--no-gpg-sign", "-m", "first"]);
    git(&root, &["mv", "before.rs", "after.rs"]);
    fs::write(root.join("new.rs"), "one\ntwo\n").unwrap();
    let mut app = App::new(vec![root]).unwrap();
    app.widths[1] = Some(40);
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    crate::sync::read_git(&mut app);
    let lines = screen(&mut app, 120, 24);
    let line = |text: &str| lines.iter().find(|l| l.contains(text)).unwrap();
    assert!(line("new.rs").contains("+2 ??"), "{lines:?}");
    assert!(
        line("after.rs").contains("after.rs ← before.rs"),
        "{lines:?}"
    );
    assert!(line("▾ Changes").contains("+2  1"), "{lines:?}");
    // In a narrow panel the name stays and the rest goes.
    app.widths[1] = Some(23);
    let lines = screen(&mut app, 120, 24);
    assert!(lines.iter().any(|l| l.contains("after.rs")), "{lines:?}");
    // Reading the list again on the input thread does not lose the numbers.
    app.current_mut().refresh_changes();
    app.widths[1] = Some(40);
    assert!(
        screen(&mut app, 120, 24)
            .iter()
            .any(|l| l.contains("+2 ??"))
    );
}

#[test]
fn a_filter_limits_the_list_and_what_a_heading_acts_on() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    fs::create_dir(root.join("src")).unwrap();
    for name in ["src/One.rs", "src/two.rs", "notes.md", "한글.md"] {
        fs::write(root.join(name), "text\n").unwrap();
    }
    let mut app = App::new(vec![root]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    crate::sync::read_git(&mut app);
    draw(&mut app, 120, 24);
    let press = |app: &mut App, code, modifiers| {
        let event = crossterm::event::KeyEvent::new(code, modifiers);
        app.handle(Event::Key(event)).unwrap();
        draw(app, 120, 24);
    };
    let names = |app: &App| {
        let w = app.current();
        let keys = app.current().keys_below(0).into_iter();
        assert_eq!(w.section_items(0).count(), w.keys_below(0).len());
        keys.map(|k| k.path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    };
    app.current_mut().change = 0;
    press(&mut app, Key::Char('f'), KeyModifiers::CONTROL);
    // Letters are text now, also those that are commands of the window.
    for c in "rs O".chars() {
        press(&mut app, Key::Char(c), KeyModifiers::NONE);
    }
    assert_eq!(names(&app), ["src/One.rs", "src/two.rs"]);
    press(&mut app, Key::Char('n'), KeyModifiers::NONE);
    assert_eq!(names(&app), ["src/One.rs"]);
    let lines = screen(&mut app, 120, 24);
    assert!(lines.iter().any(|l| l.contains("⌕ rs On")), "{lines:?}");
    assert!(!lines.iter().any(|l| l.contains("notes.md")));
    // The selection is on a file that is shown, and Enter opens that one.
    press(&mut app, Key::Enter, KeyModifiers::NONE);
    press(&mut app, Key::Enter, KeyModifiers::NONE);
    let page = app.current().page().cloned();
    assert!(matches!(page, Some(Page::Diff(k)) if k.path.ends_with("One.rs")));

    app.focus_right = true;
    draw(&mut app, 120, 24);
    click(&mut app, Action::Changes(ChangeAction::Filter));
    for c in "zz".chars() {
        press(&mut app, Key::Char(c), KeyModifiers::NONE);
    }
    let lines = screen(&mut app, 120, 24);
    assert!(lines.iter().any(|l| l.contains("No changed file")));
    // Nothing is selected, so nothing opens and nothing is staged.
    let before = app.current().tabs.len();
    press(&mut app, Key::Enter, KeyModifiers::NONE);
    press(&mut app, Key::Enter, KeyModifiers::NONE);
    assert_eq!(app.current().tabs.len(), before);
    press(&mut app, Key::Esc, KeyModifiers::NONE);
    assert_eq!(names(&app).len(), 4);
}

/// A repository with one long file, and the Changes panel.
fn renamed_window() -> (tempfile::TempDir, std::path::PathBuf, App) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let long = (0..20).map(|i| format!("line {i}\n")).collect::<String>();
    git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("one"), long).unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "--no-gpg-sign", "-m", "first"]);
    git(&root, &["mv", "one", "two"]);
    let mut app = App::new(vec![root.clone()]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    crate::sync::read_git(&mut app);
    draw(&mut app, 120, 24);
    (tmp, root, app)
}

#[test]
fn a_mark_ends_when_the_filter_does_not_find_the_file_any_more() {
    let (_tmp, root, mut app) = renamed_window();
    key(&mut app, Key::Char('V'));
    let find = |app: &mut App, text: &str| {
        app.act(Action::Changes(ChangeAction::Filter)).unwrap();
        text.chars().for_each(|c| key(app, Key::Char(c)));
        key(app, Key::Enter);
    };
    // The former name finds it.
    find(&mut app, "one");
    assert_eq!(app.marks().len(), 1);
    // The same file is staged as a new one now, without a former name.
    git(&root, &["reset", "-q", "--", "one"]);
    crate::sync::read_git(&mut app);
    let staged = |c: &crate::changes::Change| c.status == "A" && c.key.path.ends_with("two");
    assert!(app.current().changes.items.iter().any(staged));
    assert_eq!(app.marks(), []);
    let verb = crate::changes::act::Verb::Unstage;
    assert_eq!(
        app.targets(verb, crate::app::staging::Target::Selection),
        []
    );
}

#[test]
fn discarding_a_rename_names_both_files() {
    let (_tmp, root, mut app) = renamed_window();
    git(&root, &["reset", "-q"]);
    git(&root, &["add", "--intent-to-add", "two"]);
    crate::sync::read_git(&mut app);
    draw(&mut app, 120, 24);
    key(&mut app, Key::Char('X'));
    let lines = screen(&mut app, 120, 24);
    let named = |l: &String| l.contains("renamed  one → two");
    assert!(lines.iter().any(named), "{lines:?}");
}

#[test]
fn the_filter_has_a_control_in_every_panel() {
    let (_tmp, _root, mut app) = renamed_window();
    let filter = Action::Changes(ChangeAction::Filter);
    let right = app.layout.right;
    assert!(visible(&app, right, filter));
    draw(&mut app, 80, 24);
    let heading = Action::Changes(ChangeAction::Fold(0));
    let mut targets = app.layout.targets.iter();
    let (area, _) = targets.find(|(_, a)| *a == heading).unwrap();
    let at = area.as_position();
    app.open_menu(at);
    let lines = screen(&mut app, 80, 24);
    assert!(
        lines.iter().any(|l| l.contains("Filter files")),
        "{lines:?}"
    );
}
