use super::*;
use crate::changes::scan;
use crate::testing::git as run;
use std::fs;

fn counted(root: &Path) -> Vec<(String, Kind, Option<Lines>)> {
    let mut report = scan(root, None);
    report.measure(root);
    let items = report.items.into_iter();
    items
        .map(|c| {
            let path = c.key.path.to_string_lossy().into_owned();
            (path, c.key.kind, c.lines)
        })
        .collect()
}

#[test]
fn every_section_counts_its_own_lines_and_edits_are_counted_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| run(&root, args);
    let long = (0..20).map(|i| format!("line {i}\n")).collect::<String>();
    git(&["init", "-q", "-b", "main"]);
    // Without a commit there is no HEAD to compare with.
    fs::write(root.join("old name"), &long).unwrap();
    git(&["add", "-A"]);
    let staged = ("old name".into(), Kind::Staged, Some((20, 0)));
    assert_eq!(counted(&root), [staged]);
    git(&["commit", "-q", "--no-gpg-sign", "-m", "first"]);
    git(&["checkout", "-q", "-b", "topic"]);
    git(&["mv", "old name", "new\nname"]);
    fs::write(root.join("new\nname"), long.replace("line 7\n", "")).unwrap();
    git(&["commit", "-q", "--no-gpg-sign", "-am", "second"]);
    fs::write(root.join("bin"), b"a\0b\n").unwrap();
    fs::write(root.join("text"), "one\ntwo").unwrap();
    let committed = ("new\nname".into(), Kind::Committed, Some((0, 1)));
    let first = [
        ("bin".into(), Kind::Changes, None),
        ("text".into(), Kind::Changes, Some((2, 0))),
        committed.clone(),
    ];
    assert_eq!(counted(&root), first);
    assert_eq!(counted(&root), first);
    fs::write(root.join("text"), "one\ntwo\nthree\n").unwrap();
    assert_eq!(counted(&root)[1].2, Some((3, 0)));
    // The same file has other numbers in the index.
    git(&["add", "text"]);
    fs::write(root.join("text"), "one\n").unwrap();
    let items = counted(&root);
    assert!(items.contains(&("text".into(), Kind::Changes, Some((0, 2)))));
    assert!(items.contains(&("text".into(), Kind::Staged, Some((3, 0)))));
    let mut report = scan(&root, None);
    let mut old = scan(&root, None);
    old.measure(&root);
    assert!(report.take_counts(&old));
    assert_eq!(total(&report.items), (3, 3));
}
