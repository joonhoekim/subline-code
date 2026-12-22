use super::*;
use crate::testing::{click, draw, key, pointer_event, rendered_point, screen, session_row};

fn app(root: &Path, name: &str, text: &str) -> App {
    std::fs::write(root.join(name), text).unwrap();
    let mut app = App::new(vec![root.into()]).unwrap();
    app.open_file(&root.join(name), None).unwrap();
    app
}

#[test]
fn a_part_of_a_file_is_selected_with_the_mouse_and_offered_with_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = app(&root, "a.rs", "let one = 1;\nlet two = 2;\n");
    for (width, height) in [(44, 10), (120, 24)] {
        let from = rendered_point(&mut app, "one = 1", width, height);
        let to = rendered_point(&mut app, "two = 2", width, height);
        for (at, kind) in [
            (from, MouseEventKind::Down(MouseButton::Left)),
            (to, MouseEventKind::Drag(MouseButton::Left)),
            (to, MouseEventKind::Up(MouseButton::Left)),
        ] {
            pointer_event(&mut app, at, kind);
        }
        let selection = app.selection(app.current().active.unwrap()).unwrap();
        assert_eq!(selection.message(None), "a.rs:1-2\n> one = 1;\n> let t");
        let whole = selection.message(Some(&root));
        assert!(whole.starts_with(&format!("{}/a.rs:1-2\n", root.display())));
        // The first Esc drops the selection, the next one leaves the tab.
        key(&mut app, Key::Esc);
        assert!(app.selection(app.current().active.unwrap()).is_none());
    }
    key(&mut app, Key::Esc);
    assert!(app.current().active.is_none());
}

#[test]
fn lines_are_selected_with_keys_and_the_dialog_shows_the_exact_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = app(&root, "a.rs", "one\u{202e}\ntwo\nthree\n");
    draw(&mut app, 120, 24);
    let tab = app.current().active.unwrap();
    // Without a selection the key says what is missing.
    assert!(
        app.act(Action::Selection(SelectionAction::Send(tab)))
            .is_err()
    );
    for _ in 0..2 {
        app.act(Action::Selection(SelectionAction::Lines(1)))
            .unwrap();
        draw(&mut app, 120, 24);
    }
    app.trees[0].sessions = vec![session_row(4, None, &root), session_row(5, None, &root)];
    app.offline = false;
    let name = app.trees[0].sessions[0].name.clone();
    for (width, height) in [(44, 10), (120, 24)] {
        draw(&mut app, width, height);
        key(&mut app, Key::Char('H'));
        let text = screen(&mut app, width, height).join("\n");
        for part in ["without Enter", &name, "a.rs:1-2", "Send"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(!text.contains('\u{202e}'), "{text}");
        click(&mut app, Action::Selection(SelectionAction::Close));
        assert!(!app.overlay.is_open());
    }
}

#[test]
fn a_selection_that_no_session_takes_is_refused_before_the_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut app = app(&root, "a.txt", &format!("{}\n", "x".repeat(LIMIT)));
    draw(&mut app, 120, 24);
    let tab = app.current().active.unwrap();
    app.act(Action::Selection(SelectionAction::Lines(1)))
        .unwrap();
    let refused = app.act(Action::Selection(SelectionAction::Send(tab)));
    assert!(refused.unwrap_err().contains("over 128 KiB"));
    assert!(!app.overlay.is_open());
}
