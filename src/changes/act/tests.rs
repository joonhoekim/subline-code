use super::*;
use crate::{
    changes::{Report, scan},
    testing::git,
};
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    time::{Duration, SystemTime},
};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    trash: Trash,
    bin: PathBuf,
}

/// The program notes its working directory's independence by using absolute
/// paths only, and keeps the files by name.
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let (root, bin) = (base.join("repo"), base.join("bin"));
    fs::create_dir(&root).unwrap();
    fs::create_dir(&bin).unwrap();
    let program = base.join("put");
    fs::write(
        &program,
        "#!/bin/sh\nfor f; do case $f in *stuck*) echo 'not here' >&2; bad=1;; *) mv -- \"$f\" \"$(dirname \"$0\")/bin/\";; esac; done\nexit ${bad:-0}\n",
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let trash = Trash {
        program,
        args: vec![],
    };
    Fixture {
        _temp: temp,
        root,
        trash,
        bin,
    }
}

impl Fixture {
    fn write(&self, name: &str, text: &str) {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn commit(&self) {
        git(&self.root, &["add", "-A"]);
        git(&self.root, &["commit", "-q", "--no-gpg-sign", "-m", "base"]);
    }

    fn report(&self) -> Report {
        let report = scan(&self.root, None);
        assert_eq!(report.error, None);
        report
    }

    /// "Staged M path" for each entry.
    fn state(&self) -> Vec<String> {
        let items = self.report().items;
        let mut lines: Vec<_> = items
            .iter()
            .map(|c| {
                let path = c.key.path.to_string_lossy();
                format!("{} {} {path}", c.key.kind.label(), c.status)
            })
            .collect();
        lines.sort();
        lines
    }

    fn request(&self, verb: Verb, keys: &[(&[u8], Kind)]) -> Request {
        let keys = keys.iter().map(|(path, kind)| Key {
            path: OsStr::from_bytes(path).into(),
            kind: *kind,
        });
        Request::new(verb, self.report().split(&self.root, keys.collect()))
    }

    fn run(&self, verb: Verb, keys: &[(&[u8], Kind)]) -> Result<Vec<String>, Problem> {
        self.request(verb, keys).run(Some(&self.trash))
    }
}

const NEW: Kind = Kind::Changes;
const IN: Kind = Kind::Staged;

#[test]
fn single_paths_are_staged_literally_before_and_after_the_first_commit() {
    let f = fixture();
    let odd: &[u8] = if cfg!(target_os = "macos") {
        "n\n中".as_bytes()
    } else {
        b"n\n\xff"
    };
    f.write("*", "star");
    f.write("-A", "dash");
    f.write("other", "text");
    fs::write(f.root.join(OsStr::from_bytes(odd)), "odd").unwrap();
    f.run(Verb::Stage, &[(b"*", NEW), (b"-A", NEW), (odd, NEW)])
        .unwrap();
    let odd_name = String::from_utf8_lossy(odd);
    let staged = [
        "Changes ?? other".into(),
        "Staged A *".into(),
        "Staged A -A".into(),
        format!("Staged A {odd_name}"),
    ];
    assert_eq!(f.state(), staged);
    f.run(Verb::Unstage, &[(b"*", IN), (odd, IN)]).unwrap();
    assert!(f.state().contains(&"Staged A -A".into()));
    assert_eq!(f.state().iter().filter(|s| s.contains("??")).count(), 3);
    f.commit();
    fs::remove_file(f.root.join("-A")).unwrap();
    f.write("*", "edited");
    f.write("other", "edited");
    f.run(Verb::Stage, &[(b"-A", NEW), (b"*", NEW)]).unwrap();
    assert_eq!(f.state(), ["Changes M other", "Staged D -A", "Staged M *"]);
    // Without a branch, HEAD is still what unstaging goes back to.
    git(&f.root, &["checkout", "-q", "--detach"]);
    f.run(Verb::Unstage, &[(b"-A", IN)]).unwrap();
    assert_eq!(f.state(), ["Changes D -A", "Changes M other", "Staged M *"]);
}

#[test]
fn a_file_replaced_by_a_folder_and_both_halves_of_a_rename_stay_separate() {
    let f = fixture();
    f.write("a", "file");
    f.write("old", "a text to move\n");
    f.commit();
    fs::remove_file(f.root.join("a")).unwrap();
    f.write("a/x", "below");
    fs::rename(f.root.join("old"), f.root.join("new")).unwrap();
    f.run(Verb::Stage, &[(b"a", NEW), (b"old", NEW)]).unwrap();
    assert_eq!(
        f.state(),
        [
            "Changes ?? a/x",
            "Changes ?? new",
            "Staged D a",
            "Staged D old"
        ]
    );
    // Bringing the file back would delete the folder.
    f.run(Verb::Unstage, &[(b"a", IN)]).unwrap();
    let notes = f.run(Verb::Discard, &[(b"a", NEW)]).unwrap();
    assert_eq!(notes, ["Something else is in the place of a"]);
    assert_eq!(fs::read(f.root.join("a/x")).unwrap(), b"below");
}

#[test]
fn a_file_with_staged_and_later_edits_keeps_the_staged_ones_on_discard() {
    let f = fixture();
    f.write("both", "base\n");
    f.write("sub/gone", "gone\n");
    f.commit();
    f.write("both", "staged\n");
    f.run(Verb::Stage, &[(b"both", NEW)]).unwrap();
    f.write("both", "later\n");
    f.write("fresh/deep/file", "new\n");
    f.write("fresh/keep", "keep\n");
    fs::remove_dir_all(f.root.join("sub")).unwrap();
    git(&f.root, &["add", "-N", "fresh/keep"]);
    let keys: [(&[u8], Kind); 4] = [
        (b"both", NEW),
        (b"sub/gone", NEW),
        (b"fresh/deep/file", NEW),
        (b"fresh/keep", NEW),
    ];
    assert_eq!(f.run(Verb::Discard, &keys), Ok(vec![]));
    assert_eq!(fs::read(f.root.join("both")).unwrap(), b"staged\n");
    assert_eq!(fs::read(f.root.join("sub/gone")).unwrap(), b"gone\n");
    assert!(!f.root.join("fresh").exists());
    assert_eq!(f.state(), ["Staged M both"]);
    assert_eq!(fs::read(f.bin.join("both")).unwrap(), b"later\n");
    assert_eq!(fs::read(f.bin.join("file")).unwrap(), b"new\n");
    assert_eq!(fs::read(f.bin.join("keep")).unwrap(), b"keep\n");
}

#[test]
fn a_file_the_trash_refuses_stays_until_the_user_agrees_to_lose_it() {
    let f = fixture();
    f.write("stuck", "base");
    f.commit();
    f.write("stuck", "edited");
    f.write("stuck-new", "new");
    f.write("fine", "new");
    let keys: [(&[u8], Kind); 3] = [(b"stuck", NEW), (b"stuck-new", NEW), (b"fine", NEW)];
    let Err(Problem::Trash { reason, mut left }) = f.run(Verb::Discard, &keys) else {
        panic!("expected files to be left");
    };
    assert!(reason.contains("not here"), "{reason}");
    assert_eq!(left.count(), 2);
    assert_eq!(fs::read(f.root.join("stuck")).unwrap(), b"edited");
    assert_eq!(f.state(), ["Changes ?? stuck-new", "Changes M stuck"]);
    assert!(matches!(left.run(None), Err(Problem::Trash { .. })));
    // An agent goes on with one of them while the question is open.
    left.permanent = Some(SystemTime::now() - Duration::from_secs(3600));
    let notes = left.run(None).unwrap();
    assert_eq!(notes.len(), 2);
    assert!(notes[0].contains("changed after the question"), "{notes:?}");
    assert_eq!(fs::read(f.root.join("stuck")).unwrap(), b"edited");
    left.permanent = Some(SystemTime::now() + Duration::from_secs(1));
    left.run(None).unwrap();
    assert!(f.state().is_empty());
    assert_eq!(fs::read(f.root.join("stuck")).unwrap(), b"base");
}

#[test]
fn a_conflict_with_markers_is_staged_only_when_the_user_is_sure() {
    let f = fixture();
    f.write("file", "base\n");
    f.write("other", "base\n");
    f.commit();
    git(&f.root, &["checkout", "-q", "-b", "side"]);
    f.write("file", "side\n");
    f.write("other", "side\n");
    f.commit();
    git(&f.root, &["checkout", "-q", "main"]);
    f.write("file", "main\n");
    f.commit();
    let merge = repo::command(&f.root).args(["merge", "side"]).output();
    assert!(!merge.unwrap().status.success());
    let key: [(&[u8], Kind); 1] = [(b"file", Kind::Conflicts)];
    let asked = f.run(Verb::Stage, &key);
    assert_eq!(asked, Err(Problem::Markers(vec!["file".into()])));
    assert_eq!(f.state()[0], "Conflicts UU file");
    let mut request = f.request(Verb::Stage, &key);
    request.sure = true;
    request.run(None).unwrap();
    assert_eq!(f.state(), ["Staged M file", "Staged M other"]);
    // The other branch's file would silently leave the merge.
    let taken = f.run(Verb::Unstage, &[(b"other", IN)]);
    assert_eq!(taken, Err(Problem::Merging));
    let mut request = f.request(Verb::Unstage, &[(b"other", IN)]);
    request.sure = true;
    request.run(None).unwrap();
    assert_eq!(f.state(), ["Changes M other", "Staged M file"]);
}

#[test]
fn a_held_lock_is_reported_and_left_alone() {
    let f = fixture();
    f.write("file", "text");
    let lock = f.root.join(".git/index.lock");
    fs::write(&lock, "held").unwrap();
    let busy = f.run(Verb::Stage, &[(b"file", NEW)]);
    let Err(Problem::Busy(text)) = busy else {
        panic!("{busy:?}");
    };
    assert!(text.starts_with("Another Git command"), "{text}");
    assert_eq!(fs::read(&lock).unwrap(), b"held");
    let old = SystemTime::now() - Duration::from_secs(600);
    File::open(&lock).unwrap().set_modified(old).unwrap();
    assert!(repo::busy(&f.root).contains("10 min old"));
    fs::remove_file(&lock).unwrap();
    f.run(Verb::Stage, &[(b"file", NEW)]).unwrap();
    assert_eq!(f.state(), ["Staged A file"]);
}

#[test]
fn submodules_nested_repositories_and_links_are_not_reached_into() {
    let f = fixture();
    f.write("nested/file", "text");
    git(&f.root.join("nested"), &["init", "-q"]);
    let keys: [(&[u8], Kind); 1] = [(b"nested/", NEW)];
    for verb in [Verb::Stage, Verb::Discard] {
        let notes = f.run(verb, &keys).unwrap();
        assert_eq!(notes, ["nested/ is a repository of its own"]);
    }
    let nested = f.root.join("nested");
    git(&nested, &["add", "file"]);
    git(&nested, &["commit", "-q", "--no-gpg-sign", "-m", "one"]);
    // Recorded as a link to a commit, like a submodule.
    f.commit();
    f.write("nested/file", "dirty");
    let keys: [(&[u8], Kind); 1] = [(b"nested", NEW)];
    let notes = f.run(Verb::Stage, &keys).unwrap();
    assert_eq!(notes, ["Commit the changes inside nested first"]);
    let notes = f.run(Verb::Discard, &keys).unwrap();
    assert_eq!(notes, ["nested is a submodule. Discard inside it"]);
    assert_eq!(fs::read(nested.join("file")).unwrap(), b"dirty");
    git(&nested, &["commit", "-aq", "--no-gpg-sign", "-m", "two"]);
    f.run(Verb::Stage, &keys).unwrap();
    assert_eq!(f.state(), ["Staged M nested"]);

    f.write("dir/file", "tracked");
    f.commit();
    fs::remove_dir_all(f.root.join("dir")).unwrap();
    symlink(&f.bin, f.root.join("dir")).unwrap();
    f.run(Verb::Discard, &[(b"dir/file", NEW)]).unwrap();
    assert_eq!(fs::read_dir(&f.bin).unwrap().count(), 0);
}

#[test]
fn an_entry_that_is_gone_is_skipped_and_another_checkout_is_refused() {
    let f = fixture();
    for name in ["one", "two"] {
        git(&f.root, &["init", "-q", name]);
        f.write(&format!("{name}/file"), name);
    }
    let children = [PathBuf::from("one"), "two".into()];
    let report = scan(&f.root, Some(&children));
    let keys: Vec<_> = report.items.iter().map(|c| c.key.clone()).collect();
    let request = Request::new(Verb::Stage, report.split(&f.root, keys));
    assert_eq!(request.parts.len(), 2);
    request.run(None).unwrap();
    request.run(None).unwrap();
    let items = scan(&f.root, Some(&children)).items;
    assert!(items.iter().all(|c| c.key.kind == Kind::Staged));
    fs::rename(f.root.join("one"), f.root.join("gone")).unwrap();
    fs::rename(f.root.join("two"), f.root.join("one")).unwrap();
    let refused = request.run(None);
    assert_eq!(refused, Err(Problem::Other("Git checkout changed".into())));
}

#[test]
fn a_folder_that_became_a_link_is_staged_with_the_rest_of_its_section() {
    let f = fixture();
    f.write("dir/file", "text");
    f.write("other", "text");
    f.commit();
    fs::remove_dir_all(f.root.join("dir")).unwrap();
    symlink(&f.bin, f.root.join("dir")).unwrap();
    f.write("other", "edited");
    let keys: [(&[u8], Kind); 3] = [(b"dir/file", NEW), (b"dir", NEW), (b"other", NEW)];
    assert_eq!(f.run(Verb::Stage, &keys), Ok(vec![]));
    assert_eq!(
        f.state(),
        ["Staged A dir", "Staged D dir/file", "Staged M other"]
    );
}

#[test]
fn a_file_that_came_into_conflict_since_the_list_was_read_is_not_resolved() {
    let f = fixture();
    f.write("file", "base\n");
    f.commit();
    git(&f.root, &["checkout", "-q", "-b", "side"]);
    f.write("file", "side\n");
    f.commit();
    git(&f.root, &["checkout", "-q", "main"]);
    f.write("file", "main\n");
    let request = f.request(Verb::Stage, &[(b"file", NEW)]);
    f.commit();
    let merge = repo::command(&f.root).args(["merge", "side"]).output();
    assert!(!merge.unwrap().status.success());
    assert_eq!(request.run(None).unwrap(), ["file is in conflict now"]);
    assert_eq!(f.state(), ["Conflicts UU file"]);
}

#[test]
fn a_file_written_while_the_old_one_goes_to_the_trash_is_kept() {
    let mut f = fixture();
    f.write("file", "base");
    f.commit();
    f.write("file", "edited");
    // An agent writes the file again before Git brings back the old one.
    let program = f.bin.with_file_name("racing");
    let script = "#!/bin/sh\nmv -- \"$1\" \"$(dirname \"$0\")/bin/\"; echo agent > \"$1\"\n";
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    f.trash.program = program;
    let result = f.run(Verb::Discard, &[(b"file", NEW)]);
    assert!(result.is_err(), "{result:?}");
    assert_eq!(fs::read(f.root.join("file")).unwrap(), b"agent\n");
    assert_eq!(fs::read(f.bin.join("file")).unwrap(), b"edited");
}

#[test]
fn a_rename_is_one_entry_that_is_unstaged_and_discarded_with_both_names() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| crate::testing::git(&root, args);
    let long = (0..20).map(|i| format!("line {i}\n")).collect::<String>();
    git(&["init", "-q", "-b", "main"]);
    fs::write(root.join("old"), &long).unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "--no-gpg-sign", "-m", "first"]);
    fs::remove_file(root.join("old")).unwrap();
    // A folder can take the former name, with a file of its own.
    fs::create_dir(root.join("old")).unwrap();
    fs::write(root.join("old/other"), "other\n").unwrap();
    fs::write(root.join("new"), long.replace("line 7", "LINE 7")).unwrap();
    git(&["add", "-A"]);
    let report = crate::changes::scan(&root, None);
    let renamed = |report: &crate::changes::Report, kind| {
        let mut items = report.items.iter();
        let item = items.find(|c| c.key.kind == kind && c.status == "R");
        item.map(|c| (c.key.clone(), c.from.clone()))
    };
    assert_eq!(report.items.len(), 2);
    let (key, from) = renamed(&report, Kind::Staged).unwrap();
    assert_eq!((&*key.path, from), (Path::new("new"), Some("old".into())));
    assert_eq!(report.diff(&root, &key).unwrap().len(), 8);
    let run = |verb, report: &crate::changes::Report, key| {
        let mut request = Request::new(verb, report.split(&root, vec![key]));
        request.permanent = Some(SystemTime::now());
        request.run(None).unwrap();
        crate::changes::scan(&root, None)
    };
    let report = run(Verb::Unstage, &report, key);
    assert!(
        report
            .items
            .iter()
            .all(|c| c.key.kind == Kind::Changes || &*c.key.path == Path::new("old/other"))
    );

    // Git sees a rename in the working tree once the new name is announced.
    git(&["reset", "-q", "--hard"]);
    fs::remove_dir_all(root.join("old")).ok();
    fs::write(root.join("old"), &long).unwrap();
    fs::rename(root.join("old"), root.join("new")).unwrap();
    git(&["add", "--intent-to-add", "new"]);
    let report = crate::changes::scan(&root, None);
    let (key, from) = renamed(&report, Kind::Changes).unwrap();
    assert_eq!(from, Some("old".into()));
    let report = run(Verb::Discard, &report, key);
    assert_eq!(report.items, []);
    assert_eq!(fs::read_to_string(root.join("old")).unwrap(), long);
    assert!(!root.join("new").exists());
}
