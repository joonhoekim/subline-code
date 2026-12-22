use super::*;
use crate::{
    changes::{load::Scope, load::Set, patch::Patch},
    files::TextView,
    notes::{Note, Side},
    ui::Layout,
};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};
use std::time::Duration;

fn document(text: &str) -> Document {
    let patch = Patch::parse(text.as_bytes(), usize::MAX);
    let raw = text.len() as u64;
    let shape = Shape::default();
    Document::new(Loaded { patch, shape, raw })
}

fn view(text: &str, single: bool) -> View {
    let mut view = View::new(single, 0);
    view.refresh(document(text));
    view
}

struct Screen {
    text: TextView,
    book: Arc<Book>,
    size: (u16, u16),
}

impl Screen {
    fn new(width: u16, height: u16) -> Self {
        Self {
            text: TextView::default(),
            book: Default::default(),
            size: (width, height),
        }
    }

    fn buffer(&self, view: &View) -> (Buffer, Layout) {
        let mut terminal = Terminal::new(TestBackend::new(self.size.0, self.size.1)).unwrap();
        let mut layout = Layout::default();
        let scope = Scope {
            dir: PathBuf::new(),
            set: Set::Changes,
        };
        let frame = terminal.draw(|f| {
            let pane = Pane {
                tab: 0,
                scope: Some(&scope),
                text: self.text,
                book: &self.book,
                focus: true,
            };
            view.draw(f, &mut layout, f.area(), pane)
        });
        let buffer = frame.unwrap().buffer.clone();
        (buffer, layout)
    }

    fn lines(&self, view: &View) -> Vec<String> {
        let (buffer, _) = self.buffer(view);
        let rows = buffer.content.chunks(self.size.0.into());
        rows.map(|row| {
            let mut text = String::new();
            let mut skip = 0;
            for cell in row {
                if skip == 0 {
                    text.push_str(cell.symbol());
                }
                skip = cell.symbol().width().max(skip).saturating_sub(1);
            }
            text.trim_end().into()
        })
        .collect()
    }
}

/// A patch of one hunk for each file. A line starts with its mark.
fn patch(files: &[(&str, &[&str])]) -> String {
    let mut out = String::new();
    for (name, lines) in files {
        let count = |mark| lines.iter().filter(|l| !l.starts_with(mark)).count();
        out += &format!(
            "diff --git a/{name} b/{name}\nindex 1..2 100644\n--- a/{name}\n+++ b/{name}\n@@ -1,{} +1,{} @@\n",
            count('+'),
            count('-')
        );
        lines.iter().for_each(|l| out += &format!("{l}\n"));
    }
    out
}

#[test]
fn unified_and_side_by_side_rows_carry_both_numbers_and_mark_changed_words() {
    let text = patch(&[(
        "a.rs",
        &[
            " fn a() {",
            "-    let x = one;",
            "+    let x = two;",
            "+    more();",
            " }",
        ],
    )]);
    let view = view(&text, true);
    let mut screen = Screen::new(100, 8);
    let lines = screen.lines(&view);
    assert!(lines[0].starts_with("┄┄ Lines 1–3 → 1–4"), "{lines:?}");
    assert_eq!(lines[1], " 1  1   fn a() {");
    assert_eq!(lines[2], " 2    -     let x = one;");
    assert_eq!(lines[3], "    2 +     let x = two;");
    assert_eq!(lines[5], " 3  4   }");
    let (buffer, _) = screen.buffer(&view);
    let find = |row: u16, text: &str| {
        let line: String = (0..100).map(|x| buffer[(x, row)].symbol()).collect();
        line.find(text).unwrap() as u16
    };
    let (word, rest) = (find(3, "two"), find(3, "let"));
    assert_ne!(buffer[(word, 3)].bg, buffer[(rest, 3)].bg);
    assert_ne!(buffer[(rest, 3)].bg, buffer[(rest, 1)].bg);
    // The language colours keep the keyword apart from a name.
    assert_ne!(buffer[(rest, 3)].fg, buffer[(rest + 4, 3)].fg);
    screen.text.split = true;
    let lines = screen.lines(&view);
    assert!(lines[2].contains("let x = one;") && lines[2].contains("let x = two;"));
    assert!(lines[2].starts_with(" 2 -"), "{lines:?}");
    assert!(lines[3].contains("│ 3 +     more();"), "{lines:?}");
    // Without the room for it the lines stay below each other.
    screen.size.0 = 60;
    assert_eq!(screen.lines(&view)[2], " 2    -     let x = one;");
}

#[test]
fn wrapped_lines_scroll_by_screen_rows_and_unwrapped_ones_sideways() {
    let long = format!("+{}END", "가나다라 ".repeat(20));
    let text = patch(&[("a.txt", &[" top", &long, " last"])]);
    let view = view(&text, true);
    let mut screen = Screen::new(40, 4);
    assert!(!screen.lines(&view).join("").contains("END"));
    let last = view.max_left();
    assert!(last > 100);
    screen.text.left = last;
    assert!(screen.lines(&view)[2].ends_with("END"));
    screen.text = TextView {
        wrap: true,
        ..Default::default()
    };
    screen.lines(&view);
    assert_eq!(view.max_left(), 0);
    let mut seen = vec![];
    for _ in 0..30 {
        seen.push(screen.lines(&view));
        view.scroll(1);
    }
    let end = seen.last().unwrap();
    assert!(
        end[2].ends_with("END") && end[3].ends_with("last"),
        "{end:?}"
    );
    // Each step moved the text by one row until the end.
    let moved = seen.windows(2).take_while(|w| w[0] != w[1]);
    assert!(moved.clone().count() > 3);
    assert!(moved.clone().all(|w| w[0][1..] == w[1][..3]));
    view.scroll(-100);
    assert_eq!(screen.lines(&view), seen[0]);
}

#[test]
fn a_refresh_keeps_the_text_in_place_and_a_missing_file_leads_to_the_next() {
    let body: Vec<_> = (0..40).map(|i| format!("+line {i}")).collect();
    let body: Vec<_> = body.iter().map(String::as_str).collect();
    let view = |files: &[(&str, &[&str])]| patch(files);
    let mut open = View::new(false, 0);
    open.refresh(document(&view(&[
        ("a", &["+x"]),
        ("b", &body),
        ("c", &["+z"]),
    ])));
    let screen = Screen::new(40, 10);
    screen.lines(&open);
    open.scroll(20);
    let before = screen.lines(&open);
    // Another file and new lines appear above what is being read.
    let mut more = vec!["+new one", "+new two"];
    more.extend(&body);
    open.refresh(document(&view(&[
        ("0", &["+n"; 9]),
        ("a", &["+x"]),
        ("b", &more),
        ("c", &["+z"]),
    ])));
    let after = screen.lines(&open);
    let text = |lines: &[String]| -> Vec<String> {
        lines[1..]
            .iter()
            .map(|l| l.split('+').next_back().unwrap().into())
            .collect()
    };
    assert_eq!(text(&before), text(&after));
    assert!(after[0].contains(" b"), "the header stays: {after:?}");
    open.refresh(document(&view(&[("a", &["+x"]), ("c", &["+z"; 30])])));
    assert!(screen.lines(&open)[0].contains("A c") || screen.lines(&open)[0].contains("M c"));
    open.fail("git failed".into());
    let lines = screen.lines(&open);
    assert!(
        lines[0].contains("git failed") && lines[3].contains('z'),
        "{lines:?}"
    );
    open.fail(crate::changes::load::MISSING.into());
    let lines = screen.lines(&open);
    assert!(lines[0].contains("No remaining changes") && lines[2].is_empty());
}

#[test]
fn files_fold_and_moving_goes_by_file_and_by_change() {
    let text = patch(&[
        ("a", &[" 1", "+2", "+3", " 4", "-5"]),
        ("b", &["+6"]),
        ("c", &["+7"]),
    ]);
    let mut view = view(&text, false);
    let screen = Screen::new(60, 6);
    screen.lines(&view);
    let changes: Vec<_> =
        std::iter::from_fn(|| view.next_change(1).then(|| view.cursor())).collect();
    use Spot::Line;
    assert_eq!(changes, [Line(0, 1), Line(0, 4), Line(1, 0), Line(2, 0)]);
    assert!(view.next_change(-1) && view.cursor() == Line(1, 0));
    assert!(view.next_file(-1) && view.cursor() == Spot::File(1));
    assert!(view.next_file(1) && !view.next_file(1));
    assert_eq!(view.file(), Some(2));
    view.fold_all();
    let lines = screen.lines(&view);
    assert_eq!(lines.iter().filter(|l| l.contains('▸')).count(), 3);
    assert!(lines[3].is_empty());
    view.fold(1, None);
    assert!(
        screen.lines(&view)[3].contains("+ 6"),
        "{:?}",
        screen.lines(&view)
    );
}

#[test]
fn a_selection_stays_in_its_hunk_and_names_one_side() {
    let text = patch(&[("a", &[" 1", "-old", "+new", " 4", " 5"]), ("b", &["+6"])]);
    let view = view(&text, false);
    let mut screen = Screen::new(100, 20);
    screen.lines(&view);
    view.go_to(Spot::Line(0, 2));
    (0..9).for_each(|_| view.step(1, true));
    let place = view.place().unwrap();
    assert_eq!((place.side, place.line), (Side::New, 2));
    assert_eq!(place.code, ["new", "4", "5"]);
    assert_eq!(place.above, ["1"]);
    assert!(view.clear_selection() && !view.clear_selection());
    view.go_to(Spot::Line(0, 1));
    let place = view.place().unwrap();
    assert_eq!(
        (place.side, place.line, place.code),
        (Side::Old, 2, vec!["old".into()])
    );
    // Side by side the arrow keys choose which text it is.
    screen.text.split = true;
    screen.lines(&view);
    view.set_side(Side::New);
    assert_eq!(view.place().unwrap().code, ["new"]);
    view.set_side(Side::Old);
    assert_eq!(view.place().unwrap().code, ["old"]);
}

#[test]
fn notes_stand_below_their_code_and_viewed_files_open_again_when_they_change() {
    let text = patch(&[("a", &[" 1", "+two", " 3"])]);
    let mut view = view(&text, false);
    let note = |id, code: &str| Note {
        id,
        path: "a".into(),
        side: Side::New,
        line: 2,
        code: vec![code.into()],
        above: vec![],
        below: vec![],
        text: "First\n설명".into(),
        created: 0,
        sent: None,
        resolved: false,
        outdated: id == 2,
        repeated: false,
    };
    let mut screen = Screen::new(80, 14);
    screen.book = Arc::new(Book {
        notes: vec![note(1, "two"), note(2, "gone")],
        ..Default::default()
    });
    let lines = screen.lines(&view);
    let row = |text: &str| lines.iter().position(|l| l.contains(text)).unwrap();
    assert!(lines[0].contains("● 2") && lines[0].contains("+1"));
    assert!(row("outdated") < row("Lines"), "{lines:?}");
    assert_eq!(row("+ two") + 1, row("Note · not sent"));
    assert_eq!(
        row("+ two") + 3,
        lines.iter().rposition(|l| l.contains("설명")).unwrap()
    );
    let hash = view.document().unwrap().files()[0].hash;
    view.apply_viewed(|_| Some(hash));
    assert!(screen.lines(&view)[0].contains('▸'));
    view.fold(0, None);
    view.apply_viewed(|_| Some(hash));
    assert!(
        screen.lines(&view)[0].contains('▾'),
        "a reader may look again"
    );
    view.fold(0, None);
    view.apply_viewed(|_| Some(hash + 1));
    assert!(screen.lines(&view)[0].contains('▾'));
}

#[test]
fn a_large_patch_draws_and_scrolls_within_a_frame() {
    let lines: Vec<_> = (0..50_000)
        .map(|i| match i % 5 {
            0 => format!("-    let value_{i} = compute({i}, \"old\");"),
            1 => format!("+    let value_{i} = compute({i}, \"new\");"),
            _ => format!("     call_{i}(value, other); // {}", "지".repeat(i % 60)),
        })
        .collect();
    let refs: Vec<_> = lines.iter().map(String::as_str).collect();
    let view = view(&patch(&[("a.rs", &refs)]), false);
    for wrap in [false, true] {
        let mut screen = Screen::new(120, 40);
        screen.text.wrap = wrap;
        screen.lines(&view);
        // The fastest frame, so that a busy machine does not matter.
        let frame = |i| {
            view.scroll(if i % 10 == 9 { 9000 } else { 3 });
            let start = worked();
            screen.buffer(&view);
            worked() - start
        };
        let best = (0..50).map(frame).min().unwrap();
        assert!(best.as_millis() < 40, "{best:?}");
        view.end(false);
    }
}

#[test]
fn a_saved_row_is_where_reading_starts_and_not_where_it_returns_to() {
    let mut view = View::new(false, 40);
    view.refresh(document(&patch(&[("a", &["+x"; 60])])));
    let screen = Screen::new(60, 6);
    screen.lines(&view);
    assert_eq!(view.top_row(), 40);
    view.end(false);
    screen.lines(&view);
    assert_eq!(view.top_row(), 0);
}

/// The time this thread has run. Unlike the clock it stands still while other
/// programs have the processor.
fn worked() -> Duration {
    let clock = nix::time::ClockId::CLOCK_THREAD_CPUTIME_ID;
    clock.now().unwrap().into()
}

#[test]
fn a_large_patch_that_is_all_new_does_not_hold_the_window() {
    let text = |word: &str| -> Document {
        let lines: Vec<_> = (0..50_000)
            .map(|i| format!("+    {word}_{i}(value_{i});"))
            .collect();
        let refs: Vec<_> = lines.iter().map(String::as_str).collect();
        document(&patch(&[("a.rs", &refs)]))
    };
    let mut view = View::new(false, 0);
    view.refresh(text("old"));
    Screen::new(100, 20).lines(&view);
    // The fastest of a few, so that a busy machine does not matter.
    let best = ["one", "two", "three"].map(|word| {
        view.scroll(25_000);
        let new = text(word);
        let start = worked();
        view.refresh(new);
        worked() - start
    });
    let best = best.iter().min().unwrap();
    assert!(best.as_millis() < 500, "{best:?}");
}
