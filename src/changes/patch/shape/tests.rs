use super::*;
use crate::{changes::patch::Patch, notes::Side};

fn file(text: &str) -> File {
    Patch::parse(text.as_bytes(), usize::MAX).files.remove(0)
}

/// A patch of `a` with one hunk that starts at line `at` of both sides.
fn hunk(at: u32, lines: &[&str]) -> String {
    let count = |mark| lines.iter().filter(|l| !l.starts_with(mark)).count();
    let mut out = format!("@@ -{at},{} +{at},{} @@ fn a\n", count('+'), count('-'));
    lines.iter().for_each(|l| out += &format!("{l}\n"));
    out
}

const HEAD: &str = "diff --git a/a b/a\nindex 1..2 100644\n--- a/a\n+++ b/a\n";

fn shown(file: &File) -> Vec<String> {
    let lines = |h: &Hunk| {
        let lines = file.lines[h.lines.clone()].iter().map(|l| {
            let mark = match l.change {
                Change::Context => ' ',
                Change::Removed => '-',
                Change::Added => '+',
            };
            format!("{mark}{}", l.text)
        });
        lines.collect::<Vec<_>>()
    };
    let hunks = file.hunks.iter();
    hunks
        .flat_map(|h| {
            let (old, new) = (h.old, h.new);
            let head = format!("@{},{} {},{} {}", old.0, old.1, new.0, new.1, h.heading);
            std::iter::once(head).chain(lines(h))
        })
        .collect()
}

/// Forty numbered lines with a change of line 10 and one after line 30.
fn whole() -> String {
    let mut lines = vec![];
    for i in 1..=40 {
        if i == 10 {
            lines.push("-ten".to_owned());
            lines.push("+TEN".into());
        } else {
            lines.push(format!(" {i}"));
        }
        if i == 30 {
            lines.push("+more".into());
        }
    }
    let lines: Vec<_> = lines.iter().map(String::as_str).collect();
    HEAD.to_owned() + &hunk(1, &lines)
}

fn base() -> File {
    let first = hunk(7, &[" 7", " 8", " 9", "-ten", "+TEN", " 11", " 12", " 13"]);
    let second = hunk(28, &[" 28", " 29", " 30", "+more", " 31", " 32", " 33"]);
    file(&(HEAD.to_owned() + &first + &second))
}

#[test]
fn gaps_are_counted_and_open_up_to_the_whole_file() {
    let plain = base();
    assert_eq!((plain.above(0), plain.above(1)), (6, 14));
    // Whether a file goes on below its last hunk takes a longer read.
    assert_eq!(plain.below(), None);

    let mut some = base();
    let lines = Unfolded::Lines(vec![26..28, 34..36]);
    some.shape(Some(file(&whole())), Some(&lines), false);
    assert_eq!(
        (some.above(0), some.above(1), some.below()),
        (6, 12, Some(5))
    );
    assert_eq!(some.hunks[1].old, (26, 10));
    assert_eq!(some.hunks[1].new, (26, 11));
    // The heading was about the line where the hunk began.
    assert_eq!(
        (&*some.hunks[0].heading, &*some.hunks[1].heading),
        ("fn a", "")
    );
    assert_eq!((some.hash, some.added), (plain.hash, plain.added));
    let pairs = |f: &File| f.lines.iter().filter(|l| l.pair.is_some()).count();
    assert_eq!(pairs(&some), 2);

    let mut joined = base();
    let gap = Unfolded::Lines(std::iter::once(14..28).collect());
    joined.shape(Some(file(&whole())), Some(&gap), false);
    assert_eq!((joined.hunks.len(), joined.above(0)), (1, 6));

    let mut all = base();
    all.shape(Some(file(&whole())), Some(&Unfolded::All), false);
    assert_eq!((all.lines.len(), all.hunks.len()), (42, 1));
    assert_eq!((all.above(0), all.below()), (0, Some(0)));
}

#[test]
fn an_end_of_the_file_and_files_shown_whole_have_nothing_below() {
    let last = HEAD.to_owned() + &hunk(1, &["-one", "+ONE", " two", " three"]);
    assert_eq!(file(&last).below(), Some(0));
    let new = File::untracked("new".into(), b"a\nb\n");
    assert_eq!((new.above(0), new.below()), (0, Some(0)));
}

#[test]
fn white_space_changes_become_context_that_remembers_the_old_text() {
    let text = HEAD.to_owned()
        + &hunk(
            1,
            &[
                " fn a() {",
                "-one",
                "-two",
                "-three",
                "+  if b {",
                "+    one",
                "+    TWO",
                "+    three",
                "+  }",
                " }",
            ],
        )
        + &hunk(20, &[" x", "-\ty", "+    y", " z"]);
    let plain = file(&text);
    let mut hidden = plain.clone();
    hidden.shape(None, None, true);
    assert_eq!(
        shown(&hidden),
        [
            "@1,5 1,7 fn a",
            " fn a() {",
            "+  if b {",
            "     one",
            "-two",
            "+    TWO",
            "     three",
            "+  }",
            " }",
        ]
    );
    let one = &hidden.lines[2];
    assert_eq!((one.old, one.new), (Some(2), Some(3)));
    assert_eq!((one.on(Side::Old), one.on(Side::New)), ("one", "    one"));
    assert_eq!(hidden.hidden, 3);
    // Marks and counts are about the real patch.
    assert_eq!((hidden.hash, hidden.added), (plain.hash, plain.added));

    let mut only = file(&(HEAD.to_owned() + &hunk(20, &[" x", "-\ty", "+    y", " z"])));
    only.shape(None, None, true);
    assert_eq!((only.hunks.len(), only.lines.len(), only.hidden), (0, 0, 1));
    assert_eq!(only.below(), Some(0));
}

#[test]
fn a_lost_newline_at_the_end_is_not_white_space_and_long_replacements_align() {
    let text = HEAD.to_owned() + "@@ -1 +1 @@\n-one\n+one\n\\ No newline at end of file\n";
    let mut one = file(&text);
    one.shape(None, None, true);
    assert_eq!((one.hidden, one.lines.len()), (0, 2));

    let old: Vec<_> = (0..3000).collect();
    let mut new = vec![9000];
    new.extend((0..3000).filter(|n| n % 7 != 0));
    new.push(9001);
    let pairs = align(&old, &new);
    assert_eq!(pairs.len(), new.len() - 2);
    assert!(pairs.iter().all(|&(a, b)| old[a] == new[b]));
    assert!(pairs.is_sorted());
}

#[test]
fn a_change_that_the_drawn_text_does_not_tell_is_never_called_white_space() {
    let long = "x".repeat(5000);
    for (old, new) in [
        (&b"caf\xe9"[..], &b"caf\xe8"[..]),
        (format!("{long}1").as_bytes(), format!("{long}2").as_bytes()),
        (b"a b", "a\u{a0}b".as_bytes()),
    ] {
        let head = HEAD.as_bytes();
        let text = [head, b"@@ -1 +1 @@\n-", old, b"\n+", new, b"\n"].concat();
        let mut file = Patch::parse(&text, usize::MAX).files.remove(0);
        file.shape(None, None, true);
        assert_eq!((file.hidden, file.lines.len()), (0, 2));
    }
}
