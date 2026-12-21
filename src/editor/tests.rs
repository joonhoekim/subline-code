use super::*;
use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::{Terminal, backend::TestBackend};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn key(code: Key) -> Event {
    Event::Key(KeyEvent::new(code, Mod::NONE))
}
fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: Mod::NONE,
    })
}

#[test]
fn saving_preserves_crlf_final_newline_and_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("example.sh");
    fs::write(&path, "echo 안녕\r\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(Event::Paste("# head\n".into()));
    assert!(e.dirty);
    e.handle(Event::Key(KeyEvent::new(Key::Char('s'), Mod::CONTROL)));
    assert!(!e.dirty);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# head\r\necho 안녕\r\n"
    );
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o755);
    assert!(e.handle(key(Key::Esc)));
}

#[test]
fn closing_requires_a_decision_and_save_does_not_replace_external_changes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("file");
    fs::write(&path, "initial").unwrap();
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('a')));
    assert!(!e.handle(key(Key::Esc)));
    assert!(e.confirm);
    assert!(!e.handle(key(Key::Esc)));
    assert!(!e.confirm);
    fs::write(&path, "other").unwrap();
    assert!(e.save().is_err());
    assert!(e.dirty);
    assert_eq!(e.area.lines(), ["ainitial"]);
    assert!(!e.handle(key(Key::Esc)));
    assert!(e.handle(key(Key::Char('d'))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "other");
}

#[test]
fn links_binary_and_truncated_files_are_not_saved() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("file");
    for data in [vec![0; 8], vec![0xff], vec![b'a'; LIMIT as usize + 1]] {
        fs::write(&path, data).unwrap();
        assert!(Editor::open(&path, 0).is_err());
    }
    fs::write(&path, "hello").unwrap();
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('x')));
    let moved = root.join("original");
    fs::rename(&path, &moved).unwrap();
    symlink(&moved, &path).unwrap();
    assert!(e.save().is_err());
    assert!(Editor::open(&path, 0).is_err());
    assert_eq!(fs::read_to_string(moved).unwrap(), "hello");
}

#[test]
fn wheel_keeps_caret_and_click_accounts_for_gutter_and_wide_characters() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("notes");
    fs::write(&path, "한글\n".repeat(50)).unwrap();
    let mut e = Editor::open(&path, 0).unwrap();
    let mut t = Terminal::new(TestBackend::new(60, 12)).unwrap();
    t.draw(|f| e.draw(f)).unwrap();
    e.handle(mouse(MouseEventKind::ScrollDown, 5, 4));
    t.draw(|f| e.draw(f)).unwrap();
    assert_eq!(e.area.cursor(), (0, 0));
    assert_eq!(e.scrolled.as_ref().unwrap().scroll_offset().0, 3);
    let down = MouseEventKind::Down(MouseButton::Left);
    e.handle(mouse(down, e.area.line_number_width() + 2, 1));
    assert_eq!(e.area.cursor(), (3, 1));
    e.handle(key(Key::Char('a')));
    t.draw(|f| e.draw(f)).unwrap();
    e.handle(mouse(down, 3, 11));
    assert_eq!(
        fs::read_to_string(path).unwrap().lines().nth(3),
        Some("한a글")
    );
}

#[test]
fn external_editor_receives_one_path_argument() {
    let req = Request {
        path: "/tmp/a b/--file; $name".into(),
        root: "/tmp".into(),
        top: 0,
    };
    let command = command(&req, "nvim -u 'my config'").unwrap();
    assert_eq!(command.get_program(), "nvim");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["-u", "my config", "/tmp/a b/--file; $name"]
    );
    assert_eq!(command.get_current_dir(), Some(req.root.as_path()));
}
