use super::*;
use crate::{Page, files::READ, find::Control, testing::*};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

const GUIDE: &str = "# Guide\n\n[next](more.md#part-two) [line](code.rs#L40) \
                     [web](https://example.org/a) [bad](../../etc/x) [down](#end)\n";

struct Window {
    app: App,
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Window {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let guide = format!(
            "{GUIDE}{}\n## End\nlast\n",
            (0..60).map(|i| format!("\ntext {i}\n")).collect::<String>()
        );
        fs::write(root.join("guide.md"), guide).unwrap();
        let more = format!(
            "# More\n{}\n## Part two\n{}",
            "\na\n".repeat(50),
            "\nb\n".repeat(50)
        );
        fs::write(root.join("more.md"), more).unwrap();
        fs::write(root.join("code.rs"), "// line\n".repeat(90)).unwrap();
        let mut app = App::new(vec![root.clone()]).unwrap();
        app.open_file(&root.join("guide.md"), None).unwrap();
        draw(&mut app, 120, 24);
        Self {
            app,
            _dir: dir,
            root,
        }
    }

    fn page(&self) -> &Page {
        self.app.current().page().unwrap()
    }

    fn top(&self) -> usize {
        self.app.current().files.top()
    }
}

fn link(tab: usize, link: usize) -> Action {
    Action::Files(FileAction::Link(tab, link))
}

#[test]
fn a_click_follows_a_link_to_a_heading_a_line_or_a_place_below() {
    let mut w = Window::new();
    click(&mut w.app, link(0, 0));
    assert_eq!(w.page(), &Page::File(w.root.join("more.md")));
    draw(&mut w.app, 120, 24);
    assert_eq!(w.top(), 102, "the heading is the first row");
    w.app.open_file(&w.root.join("guide.md"), None).unwrap();
    draw(&mut w.app, 120, 24);
    click(&mut w.app, link(0, 1));
    draw(&mut w.app, 120, 24);
    assert_eq!(w.page(), &Page::File(w.root.join("code.rs")));
    assert!((w.top()..w.top() + 22).contains(&39));
    w.app.open_file(&w.root.join("guide.md"), None).unwrap();
    draw(&mut w.app, 120, 24);
    click(&mut w.app, link(0, 4));
    draw(&mut w.app, 120, 24);
    assert!(w.top() > 80);
    let error = w.app.act(link(0, 3)).unwrap_err();
    assert_eq!(error, "This link leaves the worktree");
    assert_eq!(w.app.current().tabs.len(), 3);
}

#[test]
fn a_web_link_goes_to_the_browser_and_its_failure_is_shown() {
    let mut w = Window::new();
    let opener = w.root.join("opener");
    let script = "#!/bin/sh\nprintf %s \"$*\" > \"$0.out\"\nexit 3\n";
    fs::write(&opener, script).unwrap();
    fs::set_permissions(&opener, fs::Permissions::from_mode(0o755)).unwrap();
    w.app.tools.opener = opener;
    // Another test may be starting a program while the script is still open.
    while let Err(e) = w.app.act(link(0, 2)) {
        assert!(e.contains("busy"), "{e}");
    }
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !w.app.poll_tools() {
        assert!(std::time::Instant::now() < end, "timed out");
        std::thread::yield_now();
    }
    let given = fs::read_to_string(w.root.join("opener.out")).unwrap();
    assert_eq!(given, "https://example.org/a");
    assert!(w.app.error.as_deref().unwrap().contains("exit status: 3"));
}

#[test]
fn a_link_chosen_from_the_list_is_the_one_that_was_shown() {
    let mut w = Window::new();
    key(&mut w.app, Key::Char('L'));
    let guide = w.root.join("guide.md");
    fs::write(&guide, "[other](guide.md) [next](code.rs)\n").unwrap();
    // The file is read again under the dialog.
    w.app.current_mut().files.refresh();
    draw(&mut w.app, 120, 24);
    key(&mut w.app, Key::Enter);
    assert_eq!(w.page(), &Page::File(w.root.join("more.md")));
}

#[test]
fn the_keyboard_chooses_a_link_from_a_list() {
    let mut w = Window::new();
    key(&mut w.app, Key::Char('L'));
    assert!(w.app.overlay.is::<Dialog>());
    for c in "more".chars() {
        key(&mut w.app, Key::Char(c));
    }
    draw(&mut w.app, 44, 10);
    key(&mut w.app, Key::Enter);
    assert_eq!(w.page(), &Page::File(w.root.join("more.md")));
}

#[test]
fn both_views_share_the_place_the_find_bar_and_the_tab() {
    let mut w = Window::new();
    w.app.scroll(40);
    draw(&mut w.app, 120, 24);
    let top = w.top();
    assert!(top > 30);
    click(&mut w.app, Action::Files(FileAction::Read(0)));
    draw(&mut w.app, 120, 24);
    let view = w.app.current().tabs[0].text_view;
    assert_eq!((w.top(), view.rendered), (top, false));
    assert!(
        w.app
            .layout
            .targets
            .iter()
            .all(|(_, a)| !matches!(a, Action::Files(FileAction::Link(..))))
    );
    key(&mut w.app, Key::Char('m'));
    draw(&mut w.app, 120, 24);
    assert_eq!(w.top(), top);

    // Markup is not part of what can be found while reading.
    use crate::background::Reader;
    let mut finder = Reader::<crate::find::Request>::start();
    w.app.run_find(Control::Show(0)).unwrap();
    w.app.handle(Event::Paste("## End".into())).unwrap();
    let mut settle = |app: &mut App| {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.find_waits() {
            finder.tick(app);
            assert!(std::time::Instant::now() < end, "timed out");
            std::thread::yield_now();
        }
    };
    settle(&mut w.app);
    assert_eq!(w.app.find_marks(0).hits.len(), 0);
    w.app.act(Action::Files(FileAction::Read(0))).unwrap();
    draw(&mut w.app, 120, 24);
    settle(&mut w.app);
    assert_eq!(w.app.find_marks(0).hits.len(), 1);
    draw(&mut w.app, 120, 24);
    assert!(w.top() > top, "the match is on screen");
}

#[test]
fn the_setting_decides_how_a_new_tab_starts_and_only_for_markdown() {
    let mut w = Window::new();
    assert!(w.app.current().tabs[0].text_view.rendered);
    w.app.open_file(&w.root.join("code.rs"), None).unwrap();
    assert!(!w.app.current().tabs[1].text_view.rendered);
    draw(&mut w.app, 120, 24);
    key(&mut w.app, Key::Char('L'));
    assert!(!w.app.overlay.is_open());
    w.app.preferences.choose(&READ, 0);
    w.app.open_file(&w.root.join("more.md"), None).unwrap();
    assert!(!w.app.current().tabs[2].text_view.rendered);
    w.app.open_file(&w.root.join("guide.md"), None).unwrap();
    assert!(w.app.current().tabs[0].text_view.rendered);
}

#[test]
fn a_document_that_is_being_written_keeps_the_reading_place() {
    let mut w = Window::new();
    w.app.scroll(40);
    draw(&mut w.app, 60, 24);
    let path = w.root.join("guide.md");
    let old = w.app.current().files.preview().unwrap();
    let (top, known) = (old.top(), old.known());
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("# New\n\nintro\n\n{text}\nmore\n")).unwrap();
    let new = crate::files::Preview::changed(&path, Some(known)).unwrap();
    new.adopt(old);
    w.app.current_mut().files.install_preview(new);
    draw(&mut w.app, 60, 24);
    assert_eq!(w.top(), top + 4);
    assert!(w.app.current().files.preview().unwrap().is_reading());
}

#[test]
fn a_long_document_is_read_on_a_thread_and_everything_waits_for_it() {
    let mut w = Window::new();
    let long = w.root.join("long.md");
    let text = "word [a](code.rs) needle\n\n".repeat(4000);
    fs::write(&long, format!("{text}## Far\n\nend\n")).unwrap();
    fs::write(
        w.root.join("guide.md"),
        "[far](long.md#far) [no](long.md#no)\n",
    )
    .unwrap();
    w.app.current_mut().files.refresh();
    draw(&mut w.app, 120, 24);
    let mut updates = crate::sync::Updates::start();
    let mut settle = |app: &mut App| {
        let end = Instant::now() + Duration::from_secs(60);
        while app.waits() {
            app.tick();
            updates.tick(app);
            draw(app, 120, 24);
            assert!(Instant::now() < end, "timed out");
            std::thread::yield_now();
        }
    };
    // A link to a heading arrives with the document.
    w.app.act(link(0, 0)).unwrap();
    draw(&mut w.app, 120, 24);
    assert_eq!(w.page(), &Page::File(long.clone()));
    assert!(w.app.waits() && w.top() == 0);
    settle(&mut w.app);
    let height = usize::from(w.app.layout.body.height);
    assert!((w.top()..w.top() + height).contains(&8000), "{}", w.top());
    assert_eq!(w.app.error, None);
    // The find bar never reports the source as if it were the document.
    w.app.current_mut().close_at(1);
    w.app.load().unwrap();
    w.app.open_file(&long, None).unwrap();
    w.app.run_find(Control::Show(1)).unwrap();
    w.app.handle(Event::Paste("needle".into())).unwrap();
    draw(&mut w.app, 120, 24);
    settle(&mut w.app);
    assert_eq!(w.app.find_marks(1).hits.len(), 4000);
    w.app.run_find(Control::Close).unwrap();
    // The list of links opens at once, also beside the source.
    w.app.current_mut().close_at(1);
    w.app.load().unwrap();
    w.app.open_file(&long, None).unwrap();
    w.app.act(Action::Files(FileAction::Read(1))).unwrap();
    draw(&mut w.app, 120, 24);
    key(&mut w.app, Key::Char('L'));
    assert!(w.app.overlay.has(|o| o.waits()));
    key(&mut w.app, Key::Enter);
    settle(&mut w.app);
    key(&mut w.app, Key::Enter);
    assert_eq!(w.page(), &Page::File(w.root.join("code.rs")));
    // A name that is not there is reported when that is known.
    w.app.current_mut().close_at(1);
    w.app.load().unwrap();
    w.app.open_file(&w.root.join("guide.md"), None).unwrap();
    w.app.act(link(0, 1)).unwrap();
    draw(&mut w.app, 120, 24);
    settle(&mut w.app);
    assert_eq!(w.app.error.as_deref(), Some("Not found · #no"));
}

#[test]
fn no_name_on_screen_changes_the_order_of_its_letters() {
    let mut w = Window::new();
    let name = "a\u{202e}gnp.md";
    let path = w.root.join(name);
    fs::write(&path, "[b\u{202e}c](x\u{2067}y.md)\n").unwrap();
    w.app.current_mut().files.refresh();
    w.app.open_file(&path, None).unwrap();
    let screen = |app: &mut App| {
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        terminal
            .draw(|frame| app.layout = ui::draw(frame, app))
            .unwrap();
        let cells = terminal.backend().buffer().content().to_vec();
        let text: String = cells.iter().map(|c| c.symbol()).collect();
        assert!(!text.contains(crate::sessions::reorders), "{text}");
        text
    };
    assert!(screen(&mut w.app).contains("bc"));
    key(&mut w.app, Key::Char('L'));
    assert!(screen(&mut w.app).contains("xy.md"));
    key(&mut w.app, Key::Esc);
    w.app.act(Action::Files(FileAction::Open)).unwrap();
    w.app.handle(Event::Paste("gnp".into())).unwrap();
    let end = Instant::now() + Duration::from_secs(60);
    while !screen(&mut w.app).contains("agnp.md") || w.app.waits() {
        assert!(Instant::now() < end, "timed out");
        w.app.tick();
        std::thread::yield_now();
    }
}
