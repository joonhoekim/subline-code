use super::*;
use crate::theme;
use ratatui::{Terminal, backend::TestBackend};

fn document(text: &str) -> Document {
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    Document::new(Path::new("/work/docs/file.md"), &lines)
}

fn draw(doc: &Document, width: u16, height: u16) -> (Vec<String>, Buffer, Vec<Target>) {
    let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut targets = vec![];
    term.draw(|f| targets = doc.draw(f, f.area(), 0, None, Marks::default(), None))
        .unwrap();
    let buffer = term.backend().buffer().clone();
    let mut rows = vec![];
    for y in 0..height {
        let mut row = String::new();
        let mut x = 0;
        while x < width {
            let symbol = buffer[(x, y)].symbol();
            row += symbol;
            x += symbol.cell_width().max(1);
        }
        rows.push(row.trim_end().to_owned());
    }
    while rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }
    (rows, buffer, targets)
}

fn text(doc: &Document, width: u16) -> Vec<String> {
    draw(doc, width, 60).0
}

#[test]
fn blocks_read_as_their_markup_means() {
    let doc = document(
        "---\ntitle: Plan\n---\n# Title\n\nSome **bold** and\n`code` here.\n\n\
         - one\n- [x] done\n  1. inner\n  2. next\n- [ ] open\n\n\
         > quoted\n> text\n\n> [!WARNING]\n> careful\n\n\
         ```rust\nlet a = 1;\n```\n\n***\nLast[^1]\n\n[^1]: The note",
    );
    assert_eq!(
        text(&doc, 40),
        [
            " yaml",
            " title: Plan",
            "Title",
            "",
            "Some bold and code here.",
            "",
            "• one",
            "☑ done",
            "  1. inner",
            "  2. next",
            "☐ open",
            "",
            "│ quoted text",
            "",
            "│ Warning",
            "│ careful",
            "",
            " rust",
            " let a = 1;",
            "",
            "────────────────────────────────────────",
            "Last[1]",
            "",
            "[1] The note",
        ]
    );
    let (_, buffer, _) = draw(&doc, 40, 30);
    let p = theme::get();
    assert_eq!(buffer[(0, 2)].fg, p.mint);
    assert!(buffer[(5, 4)].modifier.contains(Modifier::BOLD));
    assert!(!buffer[(10, 4)].modifier.contains(Modifier::BOLD));
    assert_eq!(buffer[(14, 4)].fg, p.gold);
    assert_eq!(buffer[(1, 18)].fg, p.blue, "let is coloured as in a file");
    assert_eq!(buffer[(30, 18)].bg, p.side);
}

#[test]
fn every_row_knows_its_lines_and_keys_grow_at_any_width() {
    let source = "# A\n\nfirst line\nsecond line of it\n\n- item\n\n  more\n\n\
                  | a | b |\n|---|---|\n| long cell text | 2 |\n| x | y |\n\n\
                  ~~~\ncode one\n\ncode two\n~~~\n<div>\nraw\n</div>\n\nend";
    let doc = document(source);
    let lines: Vec<_> = source.lines().collect();
    for width in [9, 16, 30, 120] {
        let rows = doc.rows(width);
        let mut covered = vec![false; lines.len()];
        for pair in rows.windows(2) {
            assert!(pair[0].key < pair[1].key, "{width}");
        }
        for row in rows.iter() {
            assert!(row.source.0 <= row.source.1 && row.source.1 < lines.len());
            covered[row.source.0..=row.source.1].fill(true);
            for part in &row.parts {
                let shown = doc.strings[part.text][part.range.clone()].trim();
                let here = lines[row.source.0..=row.source.1].join(" ");
                // The names in a table that became a list come from its head.
                if !matches!(shown, "a" | "b") {
                    assert!(here.contains(shown), "{width}: {shown:?} in {here:?}");
                }
            }
        }
        assert!(covered.iter().all(|c| *c), "{width}: {covered:?}");
    }
}

#[test]
fn tables_fit_the_width_and_become_records_when_they_cannot() {
    let doc = document(
        "| Name | Count | Note |\n|:--|--:|---|\n\
         | 한글 | 7 | a longer note that wraps |\n| b | 12 | |",
    );
    assert_eq!(
        text(&doc, 60),
        [
            "Name │ Count │ Note",
            "─────┼───────┼─────────────────────────",
            "한글 │     7 │ a longer note that wraps",
            "b    │    12 │",
        ]
    );
    assert_eq!(
        text(&doc, 30),
        [
            "Name │ Count │ Note",
            "─────┼───────┼────────────────",
            "한글 │     7 │ a longer note",
            "     │       │ that wraps",
            "b    │    12 │",
        ]
    );
    assert_eq!(
        text(&doc, 16),
        [
            "Name",
            "  한글",
            "Count",
            "  7",
            "Note",
            "  a longer note",
            "  that wraps",
            "────────────────",
            "Name",
            "  b",
            "Count",
            "  12",
            "────────────────",
        ]
    );
}

#[test]
fn links_are_targets_and_anchors_name_headings_and_notes() {
    let doc = document(
        "# One Thing!\n\n## Same\n## Same\n\nsee [a **bold** link](x.md) and \
         ![shot](img/a%20b.png)[^n]\n\n[^n]: note",
    );
    let (rows, buffer, targets) = draw(&doc, 80, 12);
    let row = rows.iter().position(|r| r.starts_with("see")).unwrap();
    assert_eq!(rows[row], "see a bold link and ▧ shot[n]");
    let found: Vec<_> = targets
        .iter()
        .map(|(r, link)| (r.x, r.width, doc.links[*link].target.as_str()))
        .collect();
    assert_eq!(
        found,
        [(4, 11, "x.md"), (20, 6, "img/a%20b.png"), (26, 3, "#fn:n")]
    );
    assert_eq!(buffer[(4, row as u16)].fg, theme::get().blue);
    assert_eq!(doc.links[0].text, "a bold link");
    let picture = doc.links[1].picture.as_ref();
    assert_eq!(
        picture.map(|(_, url)| url.as_str()),
        Some("file:///work/docs/img/a%20b.png")
    );
    for (name, line) in [("one-thing", 0), ("same", 2), ("same-1", 3), ("fn:n", 7)] {
        assert_eq!(doc.anchor(name), Some(line), "{name}");
    }
}

#[test]
fn nothing_in_a_document_reaches_the_terminal_as_a_command() {
    let doc = document(
        "&#27;[2J &#x9b;0m [x&#7;](&#27;y) <b>b</b> <span onclick=a>s</span> one<br>two\n\n\
         <script>\nalert(1)\n</script>\n\n```a&#27;b\n&#27;\n```\n\n\
         ![p](https://example.org/a.png) ![q](data:image/png;base64,AA)",
    );
    for string in doc.strings.iter() {
        assert!(!string.contains(char::is_control), "{string:?}");
    }
    for link in &doc.links {
        assert!(!link.target.contains(char::is_control));
        assert_eq!(link.picture, None, "nothing is fetched");
    }
    let rows = text(&doc, 80);
    assert!(
        rows[0].ends_with("b <span onclick=a>s</span> one"),
        "{rows:?}"
    );
    assert_eq!(rows[1], "two");
    assert!(rows.contains(&"alert(1)".into()));
}

#[test]
fn deep_nesting_and_tiny_panes_leave_room_for_text() {
    let mut source = String::new();
    for depth in 0..60 {
        source += &format!("{}- item{depth}\n", "  ".repeat(depth));
    }
    source += &format!("\n{} deep quote", ">".repeat(200));
    let doc = document(&source);
    for width in [1, 2, 9, 24] {
        let rows = doc.rows(width);
        assert!(rows.iter().all(|r| usize::from(r.left) < width));
        drop(rows);
        draw(&doc, width as u16, 10);
    }
    let rows = text(&doc, 24);
    assert!(
        rows[0].contains("item0") && rows[30].contains("item30"),
        "{rows:?}"
    );
    assert_eq!(document("").rows(10).len(), 1);
}

#[test]
fn a_picture_inside_the_worktree_is_offered_to_the_terminal() {
    let doc = document("![in](a.png) ![out](../../b.png)");
    let mut term = Terminal::new(TestBackend::new(30, 1)).unwrap();
    for (pictures, linked) in [(Some(Path::new("/work")), true), (None, false)] {
        term.draw(|f| {
            doc.draw(f, f.area(), 0, None, Marks::default(), pictures);
        })
        .unwrap();
        let links = |x: u16| {
            let buffer = term.backend().buffer();
            buffer[(x, 0)].symbol().contains("file:///work/docs/a.png")
        };
        assert_eq!((links(0), links(3)), (linked, linked));
        let outside = &term.backend().buffer()[(5, 0)];
        assert!(!outside.symbol().contains("file:"));
    }
}

#[test]
fn a_picture_that_is_a_link_out_of_the_worktree_stays_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path().canonicalize().unwrap();
    let root = outer.join("root");
    std::fs::create_dir(&root).unwrap();
    for name in ["secret.png", "root/in.png"] {
        std::fs::write(outer.join(name), "").unwrap();
    }
    std::os::unix::fs::symlink(outer.join("secret.png"), root.join("out.png")).unwrap();
    let lines = ["![a](in.png) ![b](out.png)".to_owned()];
    let doc = Document::new(&root.join("file.md"), &lines);
    let mut term = Terminal::new(TestBackend::new(30, 1)).unwrap();
    term.draw(|f| {
        doc.draw(f, f.area(), 0, None, Marks::default(), Some(&root));
    })
    .unwrap();
    let linked = |x: u16| term.backend().buffer()[(x, 0)].symbol().contains("file:");
    assert!(linked(0) && !linked(4));
}
