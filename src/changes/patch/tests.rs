use super::*;
use std::os::unix::ffi::OsStrExt;

fn parse(text: &str) -> Patch {
    Patch::parse(text.as_bytes(), 1000)
}

fn numbers(file: &File) -> Vec<(Option<u32>, Option<u32>)> {
    file.lines.iter().map(|l| (l.old, l.new)).collect()
}

#[test]
fn lines_have_the_numbers_of_both_sides_and_text_that_looks_like_a_header_stays_text() {
    let patch = parse(
        "diff --git a/src/a b.rs b/src/a b.rs\nindex 1..2 100644\n--- a/src/a b.rs\t\n+++ b/src/a b.rs\t\n\
         @@ -3,3 +3,4 @@ fn main() {\n one\n--- old\n+++ new\n+\ttwo\n\n@@ -20 +21,0 @@\n-gone\n\\ No newline at end of file\n\
         diff --git a/next b/next\nold mode 100644\nnew mode 100755\n",
    );
    assert!(!patch.truncated);
    let [file, next] = &patch.files[..] else {
        panic!("{patch:?}")
    };
    assert_eq!(file.path, Path::new("src/a b.rs"));
    assert_eq!(
        patch.text()[..5],
        [" one", "--- old", "+++ new", "+    two", " "]
    );
    assert_eq!(
        numbers(file),
        [
            (Some(3), Some(3)),
            (Some(4), None),
            (None, Some(4)),
            (None, Some(5)),
            (Some(5), Some(6)),
            (Some(20), None)
        ]
    );
    assert_eq!(file.lines[3].code(), "\ttwo");
    assert_eq!(file.lines[1].pair, Some(2));
    assert_eq!(file.lines[2].pair, Some(1));
    assert_eq!(file.lines[3].pair, None);
    assert!(!file.lines[5].newline && file.lines[4].newline);
    assert_eq!(file.hunks[0].heading, "fn main() {");
    assert_eq!((file.added, file.removed), (2, 2));
    assert_eq!(next.path, Path::new("next"));
    assert_eq!(next.modes, Some(("100644".into(), "100755".into())));
    assert!(next.hunks.is_empty());
}

#[test]
fn names_status_and_contents_come_from_every_kind_of_header() {
    let patch = parse(
        "diff --git \"a/\\355\\225\\234 \\\"\\377\\n\" \"b/\\355\\225\\234 \\\"\\377\\n\"\nnew file mode 100644\nindex 0..1\n\
         diff --git a/old name b/new name\nsimilarity index 93%\nrename from old name\nrename to new name\nindex 1..2 100644\n\
         --- a/old name\t\n+++ b/new name\t\n@@ -1 +1 @@\n-a\n+b\n\
         diff --git a/pic b/pic\ndeleted file mode 100644\nindex 1..0\nBinary files a/pic and /dev/null differ\n\
         diff --git a/lib b/lib\nindex 1..2 160000\n--- a/lib\n+++ b/lib\n@@ -1 +1 @@\n-Subproject commit 1\n+Subproject commit 2\n\
         * Unmerged path both\n",
    );
    let found: Vec<_> = patch.files.iter().map(|f| (f.status, f.content)).collect();
    use Content::*;
    use Status::*;
    assert_eq!(
        found,
        [
            (Added, Text),
            (Renamed, Text),
            (Deleted, Binary),
            (Modified, Submodule),
            (Conflicted, Text)
        ]
    );
    let names: Vec<_> = patch.files.iter().map(|f| f.path.as_os_str()).collect();
    assert_eq!(names[0].as_bytes(), b"\xed\x95\x9c \"\xff\n");
    assert_eq!(names[1..], ["new name", "pic", "lib", "both"]);
    assert_eq!(renamed(&patch.files[1]), Some(Path::new("old name")));
    assert_eq!(patch.files[1].similarity, Some(93));
}

#[test]
fn a_conflict_counts_each_parent_and_numbers_ours() {
    let patch = parse(
        "diff --cc dir/a\nindex 1,2..0\n--- a/dir/a\n+++ b/dir/a\n@@@ -1,3 -1,3 +1,7 @@@ x\n  top\n++<<<<<<< ours\n +mine\n\
         ++=======\n+ theirs\n++>>>>>>> theirs\n  end\ndiff --cc b\nindex 1,2..3\nmode 100644,100644..100755\n--- a/b\n+++ b/b\n\
         @@@ -1,2 -1,1 +1,1 @@@\n- first\n -second\n  last\n",
    );
    let [file, other] = &patch.files[..] else {
        panic!("{patch:?}")
    };
    assert_eq!(
        (&*file.path, file.status),
        (Path::new("dir/a"), Status::Conflicted)
    );
    assert_eq!(
        numbers(file)[..5],
        [
            (Some(1), Some(1)),
            (None, Some(2)),
            (Some(2), Some(3)),
            (None, Some(4)),
            (None, Some(5))
        ]
    );
    assert_eq!(file.lines[2].marks.as_deref(), Some(" +"));
    assert_eq!(&*file.lines[6].text, "end");
    let last = other.lines.last().unwrap();
    assert_eq!(
        (&*last.text, last.old, last.new),
        ("last", Some(2), Some(1))
    );
    assert_eq!(other.lines[1].old, None);
}

#[test]
fn output_that_stops_anywhere_is_marked_and_long_or_odd_lines_are_safe() {
    let whole = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n-one\n+two\n three\n";
    for end in 0..whole.len() {
        let patch = parse(&whole[..end]);
        assert!(patch.files.len() <= 1);
        if end > whole.find("-one").unwrap() && end < whole.find("three").unwrap() {
            assert!(patch.truncated, "{end}");
        }
    }
    assert!(Patch::parse(whole.as_bytes(), 1).truncated);
    let odd = format!(
        "diff --git a/a b/a\n@@ -0,0 +1,2 @@\n+\x1b[31m\u{ff}한\r\n+{}\n",
        "한".repeat(9000)
    );
    let patch = parse(&odd);
    assert_eq!(&*patch.files[0].lines[0].text, "�[31mÿ한");
    assert!(patch.files[0].lines[1].text.ends_with('…'));
    assert!(patch.files[0].lines[1].text.len() < 4200);
    for broken in [
        "@@ -a +b @@\n",
        "@@@@\n",
        "@@ @@",
        "@@ -1,9999999999 +1 @@\n",
    ] {
        parse(&format!("diff --git a/a b/a\n{broken}+x\n"));
    }
}

#[test]
fn an_untracked_file_reads_like_an_added_one() {
    let file = File::untracked("a".into(), b"one\n\ntwo");
    let patch = Patch::parse(
        b"diff --git a/a b/a\nnew file mode 100644\n--- /dev/null\n+++ b/a\n@@ -0,0 +1,3 @@\n+one\n+\n+two\n\\ No newline at end of file\n",
        9,
    );
    assert_eq!(patch.files, std::slice::from_ref(&file));
    assert_eq!(
        File::untracked("a".into(), b"a\0b").content,
        Content::Binary
    );
    assert_ne!(file.hash, File::untracked("a".into(), b"one\n\ntwo\n").hash);
    assert!(File::untracked("a".into(), b"").hunks.is_empty());
}

#[test]
fn a_file_that_becomes_a_link_is_one_file() {
    let patch = parse(
        "diff --git a/f b/f\ndeleted file mode 100644\nindex 8e27be7..0000000\n--- a/f\n+++ /dev/null\n\
         @@ -1,2 +0,0 @@\n-text\n-more\ndiff --git a/f b/f\nnew file mode 120000\nindex 0000000..0765a58\n\
         --- /dev/null\n+++ b/f\n@@ -0,0 +1 @@\n+c.rs\n\\ No newline at end of file\n",
    );
    let [file] = &patch.files[..] else {
        panic!("{:?}", patch.files)
    };
    assert_eq!(file.status, Status::Modified);
    assert_eq!(file.modes, Some(("100644".into(), "120000".into())));
    assert_eq!((file.added, file.removed), (1, 2));
    assert_eq!(patch.text(), ["-text", "-more", "+c.rs"]);
    assert_eq!(file.hunks[1].lines, 2..3);
}

#[test]
fn characters_that_reorder_a_line_are_marked_and_the_text_stays_exact() {
    let patch = parse("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-a\n+if x \u{202e}{ y\n");
    let line = &patch.files[0].lines[1];
    assert_eq!(
        (&*line.text, line.code()),
        ("if x �{ y", "if x \u{202e}{ y")
    );
}
