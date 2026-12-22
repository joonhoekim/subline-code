use crate::testing::*;

#[test]
fn file_tab_offers_the_same_editor_by_keyboard_and_pointer() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("hello.rs");
    fs::write(&path, "fn main() {}\n").unwrap();
    let mut app = App::new(vec![root]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert!(app.edit.is_none());
    key(&mut app, Key::Char('e'));
    assert_eq!(app.edit.take().unwrap().path, path);
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Edit(0)));
    assert_eq!(app.edit.take().unwrap().path, path);
    assert_eq!(app.current().tabs.len(), 1);
}

#[test]
fn file_panes_pan_and_wrap_independently_without_changing_focus() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    for name in ["a.rs", "b.md"] {
        let path = root.join(name);
        fs::write(&path, "abcdefgh long text ".repeat(200)).unwrap();
        app.current_mut().open(Page::File(path));
    }
    app.current_mut()
        .place(0, 1, Some(dock::Edge::Right))
        .unwrap();
    app.current_mut().select(1);
    app.load().unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::Files(FileAction::Pan(0, 8)));
    rendered_point(&mut app, "Col 9", 180, 24);
    draw(&mut app, 120, 24);
    let body = app
        .layout
        .geometry
        .panes
        .iter()
        .find(|p| p.tab == 0)
        .unwrap()
        .body();
    app.handle(Event::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: body.x,
        row: body.y,
        modifiers: KeyModifiers::SHIFT,
    }))
    .unwrap();
    assert_eq!(app.file_preview(0).unwrap().view().left, 12);
    pointer_event(&mut app, (body.x, body.y), MouseEventKind::ScrollLeft);
    assert_eq!(app.file_preview(0).unwrap().view().left, 8);
    click(&mut app, Action::Files(FileAction::Wrap(0)));
    pointer_event(&mut app, (body.x, body.y), MouseEventKind::ScrollDown);
    let passive = app.file_preview(0).unwrap().view();
    assert!(passive.wrap && passive.byte > 0);
    assert_eq!(app.current().active, Some(1));
    assert_eq!(app.file_preview(1).unwrap().view(), Default::default());

    app.handle(Event::Key(KeyEvent::new(Key::Right, KeyModifiers::CONTROL)))
        .unwrap();
    assert_eq!(app.file_preview(1).unwrap().view().left, 8);
    app.handle(Event::Key(KeyEvent::new(
        Key::Char('G'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )))
    .unwrap();
    assert!(app.file_preview(1).unwrap().view().wrap);
    app.act(Action::Tabs(TabAction::Select(0))).unwrap();
    draw(&mut app, 120, 24);
    assert_eq!(app.file_preview(0).unwrap().view(), passive);
    click(&mut app, Action::Files(FileAction::Wrap(1)));
    let view = app.file_preview(1).unwrap().view();
    assert!(!view.wrap);
    assert_eq!(view.left, 8);
}

#[test]
fn compact_file_preview_has_pan_and_wrap_controls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("text.md");
    fs::write(&path, "a long line ".repeat(25)).unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    app.current_mut().open(Page::File(path));
    app.load().unwrap();
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Pan(0, 8)));
    assert_eq!(app.file_preview(0).unwrap().view().left, 8);
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Wrap(0)));
    assert!(app.file_preview(0).unwrap().view().wrap);
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Wrap(0)));
    draw(&mut app, 44, 10);
    click(&mut app, Action::Files(FileAction::Pan(0, -8)));
    assert_eq!(app.file_preview(0).unwrap().view().left, 0);
}

#[test]
fn new_file_wrap_default_never_overwrites_a_tab_choice() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("a.md"), "line ".repeat(120)).unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.preferences.choose(&crate::files::WRAP, 1);
    app.open_right(Some(0)).unwrap();
    assert!(app.current().tabs[0].text_view.wrap);
    app.act(Action::Files(FileAction::Wrap(0))).unwrap();
    app.open_right(Some(0)).unwrap();
    assert!(!app.current().tabs[0].text_view.wrap);
}

#[test]
fn selected_lines_of_a_file_go_into_a_note_and_a_mark_opens_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.open_file(&root.join("a.txt"), None).unwrap();
    let from = rendered_point(&mut app, "two", 120, 24);
    let to = rendered_point(&mut app, "three", 120, 24);
    drag(&mut app, from, (to.0 + 1, to.1));
    let file = app.current().files.preview().unwrap();
    assert_eq!(file.selected().unwrap().text, ["two", "th"]);
    key(&mut app, Key::Char('C'));
    let text = screen(&mut app, 120, 24).join("\n");
    assert!(text.contains("Lines 2-3"), "{text}");
    key(&mut app, Key::Esc);
    // The keyboard goes on from there, and Esc drops only the selection.
    let shift = KeyEvent::new(Key::Down, KeyModifiers::SHIFT);
    app.handle(Event::Key(shift)).unwrap();
    let file = app.current().files.preview().unwrap();
    assert_eq!(file.selected().unwrap().text, ["two", "three", "four"]);
    key(&mut app, Key::Esc);
    assert!(!app.current().files.preview().unwrap().has_selection());
    // A click names the line for a note.
    pointer_event(&mut app, to, MouseEventKind::Down(MouseButton::Right));
    let menu = rendered_point(&mut app, "Copy path and line", 120, 24);
    assert!(menu.1 >= to.1);
    let note = rendered_point(&mut app, "Add note", 120, 24);
    pointer_event(&mut app, note, MouseEventKind::Down(MouseButton::Left));
    pointer_event(&mut app, note, MouseEventKind::Up(MouseButton::Left));
    let text = screen(&mut app, 120, 24).join("\n");
    assert!(text.contains("Lines 3 "), "{text}");
}

/// Do what the background reader does for the first tab.
fn read_table(app: &mut App) {
    while let Some(wanted) = app.file_preview(0).unwrap().table_wanted() {
        assert!(app.file_preview(0).unwrap().install_table(wanted.read()));
    }
}

#[test]
fn a_table_keeps_its_heading_and_turns_into_text_for_a_search() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let path = root.join("a.csv");
    let rows = |n: usize| (0..n).map(|i| format!("r{i},한글 {i}\n"));
    fs::write(
        &path,
        format!("name,note\n{}", rows(900).collect::<String>()),
    )
    .unwrap();
    let mut app = App::new(vec![root]).unwrap();
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    app.load().unwrap();
    draw(&mut app, 120, 24);
    read_table(&mut app);
    rendered_point(&mut app, "name │ note", 120, 24);
    rendered_point(&mut app, "900 rows · 2 columns", 120, 24);
    key(&mut app, Key::End);
    draw(&mut app, 120, 24);
    read_table(&mut app);
    rendered_point(&mut app, "name │ note", 120, 24);
    rendered_point(&mut app, "r899 │ ", 120, 24);
    // A shorter file takes the place of the old one.
    fs::write(&path, "name,other\nonly,1\n").unwrap();
    app.current_mut().files.refresh();
    app.load().unwrap();
    draw(&mut app, 120, 24);
    read_table(&mut app);
    rendered_point(&mut app, "only │ 1", 120, 24);
    // Nothing can be selected in cells that are not the text of the file.
    assert!(!app.file_preview(0).unwrap().shows_text());
    click(
        &mut app,
        Action::Files(FileAction::Find(crate::find::Control::Show(0))),
    );
    assert!(app.file_preview(0).unwrap().shows_text());
    key(&mut app, Key::Esc);
    key(&mut app, Key::Char('m'));
    assert!(app.file_preview(0).unwrap().shows_table());
    for (width, height) in [(44, 10), (76, 15), (200, 60)] {
        draw(&mut app, width, height);
    }
}

#[test]
fn a_picture_opens_with_its_facts_and_its_own_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let path = root.join("shot.png");
    image::DynamicImage::new_rgb8(4000, 1000)
        .save(&path)
        .unwrap();
    let mut app = App::new(vec![root]).unwrap();
    app.current_mut().open(Page::File(path.clone()));
    app.load().unwrap();
    rendered_point(&mut app, "PNG · 4000×1000", 120, 24);
    // It has no lines to blame, to note or to name.
    assert!((crate::app::command::blame::SHOW.action)(&app).is_none());
    assert!(!screen(&mut app, 120, 24).join("\n").contains("Blame"));
    assert!(!screen(&mut app, 120, 24).join("\n").contains("Note"));
    assert!((crate::app::command::files::COPY_PLACE.action)(&app).is_none());
    assert!(
        app.act(Action::Review(crate::app::ReviewAction::Note(0)))
            .is_err()
    );
    draw(&mut app, 120, 24);
    let fitted = app.file_preview(0).unwrap().picture_on_screen().unwrap();
    for _ in 0..20 {
        key(&mut app, Key::Char('+'));
        draw(&mut app, 120, 24);
    }
    let percent = |app: &App| app.file_preview(0).unwrap().picture().unwrap().percent();
    let large = percent(&app);
    assert!(large > 50);
    // The file is written again: the same part of it stays on screen.
    image::DynamicImage::new_rgb8(4000, 1002)
        .save(&path)
        .unwrap();
    app.current_mut().files.refresh();
    app.load().unwrap();
    draw(&mut app, 120, 24);
    assert_eq!(percent(&app), large);
    click(&mut app, Action::Files(FileAction::Fit(0)));
    draw(&mut app, 120, 24);
    let again = app.file_preview(0).unwrap().picture_on_screen().unwrap();
    assert!(app.file_preview(0).unwrap().picture().unwrap().is_fitted());
    assert!(again != fitted);
    for code in [Key::Char('m'), Key::Char('y'), Key::Down] {
        key(&mut app, code);
        draw(&mut app, 44, 10);
    }
}

#[test]
fn the_keys_of_a_damaged_picture_open_no_dialog() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let head = b"\x89PNG\r\n\x1a\nnothing that follows is right";
    for (name, bytes) in [("cut", &head[..]), ("empty.png", b"")] {
        let path = root.join(name);
        fs::write(&path, bytes).unwrap();
        let mut app = App::new(vec![root.clone()]).unwrap();
        app.shared = true;
        app.current_mut().open(Page::File(path.clone()));
        // Nothing can be shown at first, and a moment later its error is.
        assert_eq!(app.load().is_err(), name == "cut");
        for read in [false, true] {
            if read {
                let preview = crate::files::Preview::changed(&path, None).unwrap();
                app.current_mut().files.install_preview(preview);
            }
            draw(&mut app, 120, 24);
            for code in ['+', '=', '-', '0'] {
                key(&mut app, Key::Char(code));
                assert!(!app.overlay.is_open(), "{name} {code} {read}");
            }
            let blame = (crate::app::command::blame::SHOW.action)(&app);
            assert!(!read || name != "cut" || blame.is_none());
        }
    }
}
