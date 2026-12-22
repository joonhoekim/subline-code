use super::*;
use crate::{live::Live, testing::*};
use subline_terminal_proto::{
    self as wire, Cell as Glyph, Cursor, CursorShape, Modes, Request, Stream,
};

struct Desk {
    app: App,
    peer: Stream,
    size: (u16, u16),
    _dir: tempfile::TempDir,
}

fn screen(area: Rect, text: &[&str]) -> Screen {
    let blank = Glyph {
        c: ' ',
        extra: None,
        fg: wire::Color::Foreground,
        bg: wire::Color::Background,
        flags: 0,
        underline: None,
        link: None,
    };
    let mut cells = vec![blank; area.area() as usize];
    for (row, line) in text.iter().enumerate() {
        for (col, c) in line.chars().enumerate() {
            cells[row * area.width as usize + col].c = c;
        }
    }
    Screen {
        cols: area.width,
        rows: area.height,
        cells,
        cursor: Cursor {
            col: 0,
            row: 0,
            shape: CursorShape::Block,
            visible: false,
            blinking: false,
        },
        modes: Modes {
            mouse: true,
            sgr_mouse: true,
            ..Modes::default()
        },
        offset: 0,
        history: 0,
        above: 0,
        links: vec![],
        scrolled: 0,
        images: vec![],
    }
}

/// A focused terminal of a session in `work`, showing `text`.
fn desk(size: (u16, u16), text: &[&str]) -> Desk {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("repo");
    fs::create_dir_all(root.join("work")).unwrap();
    fs::write(root.join("work/a b.rs"), "line\n".repeat(200)).unwrap();
    fs::write(root.join("work/c.rs"), "line\n".repeat(200)).unwrap();
    fs::write(root.join("../outside.rs"), "").unwrap();
    let mut app = App::new(vec![root.clone()]).unwrap();
    app.update(Ok(vec![session_row(7, None, &root.join("work"))]));
    app.current_mut().open(Page::Terminal(7));
    app.attached = true;
    draw(&mut app, size.0, size.1);
    let (live, mut peer) = Live::attached(screen(app.layout.body, text));
    peer.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    wire::write(&mut peer, &wire::Notice::Attached { name: "x".into() }).unwrap();
    app.live = live;
    Desk {
        app,
        peer,
        size,
        _dir: dir,
    }
}

impl Desk {
    fn mouse(&mut self, kind: MouseEventKind, col: u16, modifiers: KeyModifiers) {
        let body = self.app.layout.body;
        let event = MouseEvent {
            kind,
            column: body.x + col,
            row: body.y,
            modifiers,
        };
        self.app.handle(Event::Mouse(event)).unwrap();
    }

    fn settle(&mut self) {
        let end = Instant::now() + Duration::from_secs(10);
        while self.app.links.waiting() {
            self.app.poll_links();
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        draw(&mut self.app, self.size.0, self.size.1);
    }

    fn click(&mut self, col: u16) {
        self.mouse(
            MouseEventKind::Down(MouseButton::Left),
            col,
            KeyModifiers::CONTROL,
        );
        self.mouse(
            MouseEventKind::Up(MouseButton::Left),
            col,
            KeyModifiers::CONTROL,
        );
        self.settle();
    }

    fn sent(&mut self) -> Vec<u8> {
        match wire::read(&mut self.peer).unwrap() {
            Some(Request::Input(bytes)) => bytes,
            other => panic!("{other:?}"),
        }
    }

    fn pages(&self) -> Vec<String> {
        let w = self.app.current();
        w.tabs.iter().map(|t| t.page.title(w)).collect()
    }
}

#[test]
fn a_file_opens_beside_the_terminal_at_its_line_and_the_terminal_stays() {
    let mut desk = desk((160, 24), &["see a b.rs:150 and c.rs:3"]);
    desk.click(6);
    let app = &desk.app;
    assert!(app.attached && app.terminal() == Some(7), "{:?}", app.error);
    assert_eq!(app.layout.geometry.panes.len(), 2);
    let top = app.file_preview(1).unwrap().top();
    assert!((125..150).contains(&top), "{top}");
    // Another one takes the same pane, and nothing reached the program.
    desk.click(20);
    assert_eq!(desk.app.layout.geometry.panes.len(), 2);
    assert_eq!(desk.pages().len(), 3);
    assert_eq!(desk.app.terminal(), Some(7));
    desk.mouse(
        MouseEventKind::Down(MouseButton::Left),
        1,
        KeyModifiers::NONE,
    );
    assert_eq!(desk.sent(), b"\x1b[<0;2;1M");
}

#[test]
fn a_ctrl_click_beside_a_link_reaches_the_program_whole() {
    let mut desk = desk((160, 24), &["none c.rs"]);
    desk.click(1);
    assert_eq!(desk.sent(), b"\x1b[<16;2;1M");
    assert_eq!(desk.sent(), b"\x1b[<16;2;1m");
    assert_eq!(desk.pages().len(), 1);
}

#[test]
fn a_window_without_room_shows_the_file_in_place() {
    let mut desk = desk((80, 24), &["c.rs:3"]);
    desk.click(1);
    assert!(!desk.app.attached);
    assert!(matches!(desk.app.current().page(), Some(Page::File(_))));
    assert_eq!(desk.app.layout.geometry.panes.len(), 1);
}

#[test]
fn a_file_outside_and_one_of_another_machine_are_not_opened() {
    let mut outside = desk((160, 24), &["../../outside.rs"]);
    outside.click(2);
    let error = outside.app.error.clone().unwrap();
    assert!(error.contains("no project"), "{error}");
    let mut away = desk((160, 24), &["c.rs"]);
    away.app.reports[0].away = true;
    away.click(1);
    assert_eq!(away.sent(), b"\x1b[<16;2;1M");
}

#[test]
fn a_link_is_underlined_while_ctrl_is_held_over_it() {
    let mut desk = desk((160, 24), &["see a b.rs:15"]);
    desk.mouse(MouseEventKind::Moved, 6, KeyModifiers::CONTROL);
    desk.settle();
    let cells: Vec<_> = (4..13).map(|col| (0, col)).collect();
    assert_eq!(desk.app.links.cells, cells);
    let mut terminal = Terminal::new(TestBackend::new(160, 24)).unwrap();
    terminal
        .draw(|frame| desk.app.layout = ui::draw(frame, &desk.app))
        .unwrap();
    let body = desk.app.layout.body;
    let lined = |col| {
        let cell = &terminal.backend().buffer()[(body.x + col, body.y)];
        cell.modifier.contains(Modifier::UNDERLINED)
    };
    assert!(!lined(3) && lined(4) && lined(12) && !lined(13));
    desk.mouse(MouseEventKind::Moved, 6, KeyModifiers::NONE);
    assert!(desk.app.links.cells.is_empty());
}

#[test]
fn addresses_and_marked_files_are_told_apart() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().canonicalize().unwrap().join("a.rs");
    fs::write(&file, "").unwrap();
    let area = Rect::new(0, 0, 60, 1);
    let mut screen = screen(area, &["https://example.org/x a.rs"]);
    let look = |screen: &Screen, col, local| {
        find(screen, (0, col), &Ground::default(), local).and_then(|f| f.destination)
    };
    let web = Destination::Web("https://example.org/x".into());
    assert_eq!(look(&screen, 3, true), Some(web));
    screen.links = vec![format!("file://desk{}#L4", file.display())];
    screen.cells[23].link = Some(0);
    let place = Place {
        line: 3,
        column: Column::Whole,
    };
    let marked = Destination::File(file, Some(place));
    assert_eq!(look(&screen, 23, true), Some(marked));
    assert_eq!(look(&screen, 23, false), None);
}

#[test]
fn a_disk_that_does_not_answer_gives_the_click_back_and_lets_the_window_rest() {
    let mut desk = desk((160, 24), &["c.rs"]);
    let (_never, answer) = mpsc::sync_channel(1);
    let stuck = |answer| Look {
        session: 7,
        at: (0, 1),
        answer,
        until: Instant::now(),
    };
    desk.app.links.hover = Some(stuck(answer));
    assert!(!desk.app.links.waiting());
    desk.mouse(
        MouseEventKind::Down(MouseButton::Left),
        1,
        KeyModifiers::CONTROL,
    );
    let (_never, answer) = mpsc::sync_channel(1);
    desk.app.links.press.as_mut().unwrap().look = stuck(answer);
    desk.app.poll_links();
    assert_eq!(desk.sent(), b"\x1b[<16;2;1M");
    assert_eq!(desk.pages().len(), 1);
}

#[test]
fn a_disk_that_never_answers_holds_only_a_few_threads() {
    let mut desk = desk((160, 24), &["c.rs"]);
    let stuck: Vec<_> = (0..LOOKS).map(|_| desk.app.links.looks.clone()).collect();
    desk.click(1);
    assert_eq!(
        desk.sent(),
        b"\x1b[<16;2;1M",
        "the program has it meanwhile"
    );
    assert_eq!(desk.pages().len(), 1);
    drop(stuck);
    desk.click(1);
    assert_eq!(desk.pages().len(), 2);
}
