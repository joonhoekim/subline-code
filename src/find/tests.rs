use super::*;
use crate::{Action, app::FileAction, background::Reader, background::Source, testing::*};

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

#[test]
fn letters_match_in_either_case_and_positions_stay_in_the_text() {
    let text = lines("Foo foofoo\nİstanbul ΣΑΣ 한글FOO\n\nẞ");
    let found = |query: &str, case| {
        let (hits, _) = search(&text, query, case, LIMIT);
        hits.iter()
            .map(|h| (h.line, &text[h.line][h.start..h.end]))
            .collect::<Vec<_>>()
    };
    let all = [(0, "Foo"), (0, "foo"), (0, "foo"), (1, "FOO")];
    assert_eq!(found("foo", false), all);
    assert_eq!(found("Foo", true), [(0, "Foo")]);
    assert_eq!(found("글foo", false), [(1, "글FOO")]);
    assert_eq!(found("i", false), [(1, "İ")]);
    assert_eq!(found("st", false), [(1, "st")]);
    let (hits, more) = search(&vec!["aaaa".into(); LIMIT], "a", false, LIMIT);
    assert_eq!((hits.len(), more), (LIMIT, true));
}

struct Window {
    app: App,
    finder: Box<dyn Source>,
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Window {
    fn new(text: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("text");
        fs::write(&path, text).unwrap();
        let mut app = App::new(vec![root]).unwrap();
        app.open_file(&path, None).unwrap();
        draw(&mut app, 120, 24);
        Self {
            app,
            finder: Reader::<Request>::start(),
            _dir: dir,
            path,
        }
    }

    fn settle(&mut self) {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            self.finder.tick(&mut self.app);
            let (find, text) = self.app.finding().unwrap();
            if find.answered(text.version()) {
                break;
            }
            assert!(Instant::now() < end, "timed out");
            std::thread::yield_now();
        }
        draw(&mut self.app, 120, 24);
    }

    fn status(&self) -> String {
        let (find, text) = self.app.finding().unwrap();
        find.status(text)
    }

    fn top(&self) -> usize {
        self.app.current().files.top()
    }

    fn reload(&mut self) {
        let old = self.app.current().files.preview().unwrap();
        let new = crate::files::Preview::changed(&self.path, Some(old.known())).unwrap();
        new.adopt(old);
        self.app.current_mut().files.install_preview(new);
    }
}

fn press(app: &mut App, code: Key, modifiers: KeyModifiers) {
    app.handle(Event::Key(KeyEvent::new(code, modifiers)))
        .unwrap();
}

#[test]
fn matches_are_counted_marked_and_visited_by_key() {
    let mut text = "line\n".repeat(100);
    text += "a needle\n";
    text += &"line\n".repeat(100);
    text += "Needle needle\n";
    let mut w = Window::new(&text);
    press(&mut w.app, Key::Char('f'), KeyModifiers::CONTROL);
    // Letters that are commands elsewhere are text here.
    for c in "needle".chars() {
        key(&mut w.app, Key::Char(c));
    }
    w.settle();
    assert_eq!(w.status(), "1/3");
    assert!((w.top()..w.top() + 20).contains(&100));
    let marks = w.app.find_marks(0);
    assert_eq!(marks.line(201).len(), 2);
    assert_eq!(marks.current.unwrap().line, 100);
    key(&mut w.app, Key::Enter);
    assert_eq!(w.status(), "2/3");
    draw(&mut w.app, 120, 24);
    assert!((w.top()..w.top() + 21).contains(&201));
    press(&mut w.app, Key::Enter, KeyModifiers::SHIFT);
    press(&mut w.app, Key::Enter, KeyModifiers::SHIFT);
    assert_eq!(w.status(), "3/3", "past the first comes the last");
    press(&mut w.app, Key::Char('c'), KeyModifiers::ALT);
    w.settle();
    assert_eq!(w.app.find_marks(0).hits.len(), 2);
    key(&mut w.app, Key::Esc);
    assert!(w.app.find.is_none());
    assert_eq!(w.app.current().active, Some(0), "Esc closed the bar only");
}

#[test]
fn the_pointer_reaches_every_control_and_the_page_takes_its_keys_back() {
    let mut w = Window::new("one\ntwo one\n");
    let act = |control| Action::Files(FileAction::Find(control));
    click(&mut w.app, act(Control::Show(0)));
    w.app.handle(Event::Paste("one\nrest".into())).unwrap();
    w.settle();
    click(&mut w.app, act(Control::Step(1)));
    assert_eq!(w.status(), "2/2");
    click(&mut w.app, act(Control::Step(-1)));
    assert_eq!(w.status(), "1/2");
    click(&mut w.app, act(Control::Case));
    let body = w.app.layout.body;
    let down = MouseEventKind::Down(MouseButton::Left);
    pointer_event(&mut w.app, (body.x, body.y), down);
    key(&mut w.app, Key::Char('?'));
    assert!(w.app.overlay.is::<ui::Help>());
    key(&mut w.app, Key::Esc);
    key(&mut w.app, Key::F(3));
    assert!(w.app.find.is_some());
    w.settle();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(44, 10)).unwrap();
    terminal
        .draw(|f| w.app.layout = ui::draw(f, &w.app))
        .unwrap();
    let screen = format!("{}", terminal.backend());
    assert!(screen.contains("/2 "), "the count has room: {screen}");
    click(&mut w.app, act(Control::Close));
    assert!(w.app.find.is_none());
}

#[test]
fn the_whole_file_is_searched_and_a_reload_keeps_the_place() {
    let line = "0123456789abcde\n";
    let count = 70_000;
    let mut w = Window::new(&(line.repeat(count) + "needle\n"));
    press(&mut w.app, Key::Char('f'), KeyModifiers::CONTROL);
    w.app.handle(Event::Paste("needle".into())).unwrap();
    w.settle();
    assert_eq!(w.status(), "…", "the rest is still to come");
    w.reload();
    w.settle();
    assert_eq!(w.status(), "1/1");
    assert!((w.top()..w.top() + 21).contains(&count));

    let mut w = Window::new("needle\nx\nneedle\n");
    press(&mut w.app, Key::Char('f'), KeyModifiers::CONTROL);
    w.app.handle(Event::Paste("needle".into())).unwrap();
    w.settle();
    key(&mut w.app, Key::Enter);
    fs::write(&w.path, "needle\nx\nneedle\nneedle\n").unwrap();
    w.reload();
    assert!(w.app.find_marks(0).hits.is_empty(), "old marks are gone");
    w.settle();
    assert_eq!(w.status(), "2/3");
}
