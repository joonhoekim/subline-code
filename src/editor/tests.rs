use super::*;
use crossterm::event::{KeyCode as Key, KeyEvent, KeyModifiers as Mod, MouseButton, MouseEvent};
use ratatui::{Terminal, backend::TestBackend};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    time::Instant,
};

fn key(code: Key) -> Event {
    Event::Key(KeyEvent::new(code, Mod::NONE))
}
fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent::new(Key::Char(c), Mod::CONTROL))
}
fn mouse(kind: MouseEventKind, column: u16, row: u16) -> Event {
    Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: Mod::NONE,
    })
}

fn file(name: &str, text: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join(name);
    fs::write(&path, text).unwrap();
    (temp, path)
}

fn screen(e: &mut Editor, width: u16, height: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = t.draw(|f| e.draw(f)).unwrap();
    let row = |y| (0..width).map(move |x| (x, y));
    let text = |y| row(y).map(|p| frame.buffer[p].symbol()).collect();
    (0..height).map(text).collect()
}

fn press(e: &mut Editor, label: &str) {
    let rows = screen(e, 100, 12);
    let find = |r: &String| {
        r.split_once(label)
            .map(|(before, _)| before.chars().count())
    };
    let (y, x) = rows
        .iter()
        .enumerate()
        .find_map(|(y, r)| Some((y, find(r)?)))
        .unwrap_or_else(|| panic!("{label} in {rows:#?}"));
    let down = MouseEventKind::Down(MouseButton::Left);
    e.handle(mouse(down, x as u16, y as u16));
}

fn text(e: &Editor) -> String {
    e.buffer.lines().join("\n")
}

#[test]
fn saving_preserves_crlf_final_newline_and_permissions() {
    let (_temp, path) = file("example.sh", "echo 안녕\r\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(Event::Paste("# head\n".into()));
    assert!(e.is_dirty());
    e.handle(ctrl('s'));
    assert!(!e.is_dirty());
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# head\r\necho 안녕\r\n"
    );
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o755);
    assert!(e.handle(key(Key::Esc)));
}

#[test]
fn closing_requires_a_decision_and_save_does_not_replace_external_changes() {
    let (_temp, path) = file("file", "initial");
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('a')));
    assert!(!e.handle(key(Key::Esc)));
    assert!(e.confirm);
    assert!(!e.handle(key(Key::Esc)));
    assert!(!e.confirm);
    fs::write(&path, "other").unwrap();
    assert!(e.save().is_err());
    assert!(e.is_dirty());
    assert_eq!(e.buffer.lines(), ["ainitial"]);
    assert!(!e.handle(key(Key::Esc)));
    assert!(e.handle(key(Key::Char('d'))));
    assert_eq!(fs::read_to_string(&path).unwrap(), "other");
    // Edits that were taken back need no decision.
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('a')));
    e.handle(ctrl('z'));
    assert!(e.handle(key(Key::Esc)));
}

#[test]
fn links_binary_and_truncated_files_are_not_saved() {
    let (temp, path) = file("file", "");
    let root = temp.path().canonicalize().unwrap();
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
    let (_temp, path) = file("notes", &"한글\n".repeat(50));
    let mut e = Editor::open(&path, 0).unwrap();
    screen(&mut e, 60, 12);
    e.handle(mouse(MouseEventKind::ScrollDown, 5, 4));
    screen(&mut e, 60, 12);
    assert_eq!((e.buffer.cursor, e.view.top.0), ((0, 0), 3));
    let down = MouseEventKind::Down(MouseButton::Left);
    // The gutter has five cells and a letter two.
    e.handle(mouse(down, 7, 1));
    assert_eq!(e.buffer.cursor, (3, 3));
    e.handle(key(Key::Char('a')));
    screen(&mut e, 60, 12);
    e.handle(mouse(down, 3, 11));
    assert_eq!(
        fs::read_to_string(path).unwrap().lines().nth(3),
        Some("한a글")
    );
}

#[test]
fn a_file_that_changes_under_a_clean_editor_is_read_again() {
    let (_temp, path) = file("a", "one\ntwo\nthree\n");
    let mut e = Editor::open(&path, 2).unwrap();
    e.watch = Watch::start(path.clone(), Duration::from_millis(5));
    fs::write(&path, "zero\none\ntwo\nthree\n").unwrap();
    let start = Instant::now();
    while text(&e) != "zero\none\ntwo\nthree\n" {
        assert!(start.elapsed() < Duration::from_secs(20));
        e.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    // The cursor is still on the third word, and nothing needs saving.
    assert_eq!(e.buffer.cursor, (3, 0));
    assert!(e.handle(key(Key::Esc)));
}

const FIVE: &str = "one\n2\ntwo\n4\nthree\n";

#[test]
fn both_changes_can_be_compared_merged_and_taken_back() {
    let disk = "one\n2\ntwo\n4\nTHREE\n";
    let (_temp, path) = file("a", FIVE);
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('X')));
    fs::write(&path, disk).unwrap();
    e.look_at_disk();
    press(&mut e, "F5 Compare");
    let rows = screen(&mut e, 100, 12).join("\n");
    assert!(rows.contains("− one") && rows.contains("+ Xone"), "{rows}");
    assert!(
        rows.contains("− THREE") && rows.contains("+ three"),
        "{rows}"
    );
    e.handle(key(Key::Esc));
    press(&mut e, "F6 Merge");
    assert_eq!(text(&e), "Xone\n2\ntwo\n4\nTHREE\n");
    assert!(e.conflict.is_none() && e.is_dirty());
    e.handle(ctrl('s'));
    assert_eq!(fs::read_to_string(&path).unwrap(), text(&e));
    e.handle(ctrl('z'));
    assert_eq!(text(&e), "Xone\n2\ntwo\n4\nthree\n");
}

#[test]
fn an_overlap_keeps_the_text_here_and_is_named() {
    let disk = "ONE\n2\ntwo\n4\nTHREE\n";
    let (_temp, path) = file("a", FIVE);
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('X')));
    fs::write(&path, disk).unwrap();
    e.look_at_disk();
    e.handle(key(Key::F(6)));
    assert_eq!(text(&e), "Xone\n2\ntwo\n4\nTHREE\n");
    assert!(e.message.contains("1 place"), "{}", e.message);
}

#[test]
fn theirs_and_mine_settle_the_question() {
    let disk = "other\n";
    let (_temp, path) = file("a", FIVE);
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('X')));
    fs::write(&path, disk).unwrap();
    e.look_at_disk();
    press(&mut e, "F7 Take theirs");
    assert!(text(&e) == disk && !e.is_dirty());
    e.handle(ctrl('z'));
    assert_eq!(text(&e), "Xone\n2\ntwo\n4\nthree\n");
    fs::write(&path, "again\n").unwrap();
    e.look_at_disk();
    press(&mut e, "F8 Keep mine");
    e.handle(ctrl('s'));
    assert_eq!(fs::read_to_string(&path).unwrap(), text(&e));
    // A change that is taken back leaves nothing to decide.
    e.handle(key(Key::Char('Y')));
    let own = fs::read_to_string(&path).unwrap();
    fs::write(&path, "third\n").unwrap();
    e.look_at_disk();
    assert!(e.conflict.is_some());
    fs::write(&path, own).unwrap();
    e.look_at_disk();
    assert!(e.conflict.is_none());
}

#[test]
fn a_deleted_file_is_made_again_only_when_asked() {
    let (_temp, path) = file("a", "text\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    let mut e = Editor::open(&path, 0).unwrap();
    fs::remove_file(&path).unwrap();
    e.look_at_disk();
    e.handle(ctrl('s'));
    assert!(!path.exists());
    press(&mut e, "F8 Keep mine");
    e.handle(ctrl('s'));
    assert_eq!(fs::read_to_string(&path).unwrap(), "text\n");
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o750);
}

#[test]
fn copied_text_goes_to_the_terminal_and_comes_back_here() {
    let (_temp, path) = file("a", "one\ntwo");
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(Event::Key(KeyEvent::new(Key::Right, Mod::SHIFT)));
    e.handle(ctrl('c'));
    // "o" in base64.
    assert_eq!(e.copied, b"\x1b]52;c;bw==\x07");
    e.handle(key(Key::End));
    e.handle(ctrl('v'));
    assert_eq!(text(&e), "oneo\ntwo");
    // Without a selection it is the whole line.
    e.handle(ctrl('x'));
    assert_eq!((text(&e).as_str(), e.clip.as_str()), ("two", "oneo\n"));
}

#[test]
fn find_and_replace_work_from_the_bar() {
    let (_temp, path) = file("a", "one two\nOne three\nnone");
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(ctrl('f'));
    for c in "one".chars() {
        e.handle(key(Key::Char(c)));
    }
    let rows = screen(&mut e, 80, 12).join("\n");
    assert!(rows.contains("1/3"), "{rows}");
    e.handle(key(Key::Enter));
    assert_eq!(e.buffer.cursor, (1, 0));
    e.handle(key(Key::Tab));
    e.handle(key(Key::Char('1')));
    e.handle(key(Key::Enter));
    assert_eq!(text(&e), "one two\n1 three\nnone");
    press(&mut e, "All");
    assert_eq!(text(&e), "1 two\n1 three\nn1");
    e.handle(key(Key::Esc));
    e.handle(ctrl('z'));
    assert_eq!(text(&e), "one two\n1 three\nnone");
}

#[test]
fn enter_and_tab_keep_the_style_of_the_file() {
    let (_temp, path) = file("a", "\tone\n\ttwo\n");
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::End));
    e.handle(key(Key::Enter));
    e.handle(key(Key::Tab));
    e.handle(key(Key::Char('x')));
    assert_eq!(text(&e), "\tone\n\t\tx\n\ttwo\n");
    e.handle(ctrl('a'));
    e.handle(key(Key::BackTab));
    assert_eq!(text(&e), "one\n\tx\ntwo\n");
}

#[test]
fn a_small_window_shows_the_text_or_says_why_not() {
    let (_temp, path) = file("a.rs", "let a = 1;\n");
    let mut e = Editor::open(&path, 0).unwrap();
    e.handle(key(Key::Char('/')));
    fs::write(&path, "other").unwrap();
    e.look_at_disk();
    e.handle(ctrl('f'));
    for (width, height) in [(1, 1), (32, 4), (44, 10), (33, 5), (200, 50)] {
        for wrap in [false, true] {
            e.view.wrap = wrap;
            let rows = screen(&mut e, width, height).join("\n");
            assert!(height < 10 || rows.contains("/let a"), "{rows}");
        }
    }
}

#[test]
fn colours_follow_typing_in_a_long_file() {
    let line = "let value = 1; // note\n";
    let (_temp, path) = file("a.rs", &line.repeat(20_000));
    let mut e = Editor::open(&path, 19_000).unwrap();
    let start = Instant::now();
    let settle = |e: &mut Editor| {
        e.poll();
        while e.colour.waiting() {
            assert!(start.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(2));
            e.poll();
        }
    };
    settle(&mut e);
    assert_eq!(e.colour.line(19_000), e.colour.line(0));
    assert!(!e.colour.line(0).is_empty());
    // A new line moves the colours below at once, before the thread answers.
    e.handle(key(Key::Enter));
    let _ = screen(&mut e, 80, 20);
    assert!(e.colour.line(19_000).is_empty() || e.colour.line(19_001) == e.colour.line(0));
    e.handle(Event::Paste("/*".into()));
    settle(&mut e);
    // Everything below is a comment now.
    assert_eq!(e.colour.line(19_500).len(), 1);
}

#[test]
fn external_editor_receives_one_path_argument() {
    let req = Request {
        path: "/tmp/a b/--file; $name".into(),
        root: "/tmp".into(),
        top: 0,
        wrap: false,
    };
    let command = command(&req, "nvim -u 'my config'").unwrap();
    assert_eq!(command.get_program(), "nvim");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        ["-u", "my config", "/tmp/a b/--file; $name"]
    );
    assert_eq!(command.get_current_dir(), Some(req.root.as_path()));
}
