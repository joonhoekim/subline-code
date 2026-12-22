use super::*;
use crate::changes::{
    patch::{Content, Status},
    scan,
};
use crate::testing::git as run;

impl Report {
    /// The lines of one file's patch, for tests of what the list leads to.
    pub(crate) fn diff(&self, root: &Path, key: &Key) -> Result<Vec<String>, String> {
        let loaded = self.load(root, &Target::File(key.clone()), None)?;
        Ok(loaded.unwrap().patch.text())
    }
}

fn all(set: Set) -> Target {
    Target::All(Scope {
        dir: PathBuf::new(),
        set,
    })
}

fn names(root: &Path, set: Set) -> Vec<(String, Status)> {
    let loaded = scan(root, None).load(root, &all(set), None).unwrap();
    let files = loaded.unwrap().patch.files.into_iter();
    files
        .map(|f| (f.path.to_string_lossy().into_owned(), f.status))
        .collect()
}

#[test]
fn a_section_reads_all_its_files_and_a_second_read_stops_at_the_same_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| run(&root, args);
    let commit = |text: &str| run(&root, &["commit", "-q", "--no-gpg-sign", "-am", text]);
    git(&["init", "-q", "-b", "main"]);
    let long = (0..20).map(|i| format!("line {i}\n")).collect::<String>();
    for (name, text) in [("a", "a\n"), ("both", "base\n"), ("old name", &*long)] {
        fs::write(root.join(name), text).unwrap();
    }
    git(&["add", "-A"]);
    commit("first");
    git(&["checkout", "-q", "-b", "topic"]);
    git(&["mv", "old name", "new name"]);
    fs::write(root.join("both"), "ours\n").unwrap();
    commit("second");
    // The settings of a user must not change what is read.
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.external", "false"),
        ("color.ui", "always"),
    ] {
        git(&["config", key, value]);
    }
    let renamed = [
        ("both".into(), Status::Modified),
        ("new name".into(), Status::Renamed),
    ];
    assert_eq!(names(&root, Set::Branch), renamed);
    let found = commits(&root, 9).unwrap();
    assert!(found[0].subject.contains("second") && found.len() == 2);
    assert_eq!(names(&root, Set::Commit(found[0].id.clone())), renamed);
    assert_eq!(names(&root, Set::Commit(found[1].id.clone())).len(), 3);
    assert!(
        scan(&root, None)
            .load(&root, &all(Set::Commit("--output=x".into())), None)
            .is_err()
    );

    fs::write(root.join("a"), "edited\n").unwrap();
    git(&["add", "a"]);
    fs::write(root.join("a"), "again\n").unwrap();
    fs::write(root.join("new\nfile"), "one\n").unwrap();
    std::os::unix::fs::symlink("/etc/hostname", root.join("link")).unwrap();
    assert_eq!(names(&root, Set::Staged), [("a".into(), Status::Modified)]);
    let new = [
        ("link".into(), Status::Added),
        ("new\nfile".into(), Status::Added),
    ];
    assert_eq!(names(&root, Set::Untracked), new);
    assert_eq!(names(&root, Set::Changes)[1..], new);
    let report = scan(&root, None);
    let first = report
        .load(&root, &all(Set::Changes), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        first.patch.text(),
        ["-edited", "+again", "+/etc/hostname", "+one"]
    );
    let again = |old| scan(&root, None).load(&root, &all(Set::Changes), Some(old));
    assert!(again(first.raw).unwrap().is_none());
    fs::write(root.join("new\nfile"), "two\n").unwrap();
    assert!(again(first.raw).unwrap().is_some());

    git(&["reset", "-q", "--hard"]);
    git(&["checkout", "-q", "main"]);
    fs::write(root.join("both"), "theirs\n").unwrap();
    commit("third");
    let merge = std::process::Command::new("git")
        .current_dir(&root)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.org",
            "merge",
            "-q",
            "topic",
        ])
        .output()
        .unwrap();
    assert!(!merge.status.success());
    assert_eq!(
        names(&root, Set::Conflicts),
        [("both".into(), Status::Conflicted)]
    );
    let report = scan(&root, None);
    let patch = report
        .load(&root, &all(Set::Conflicts), None)
        .unwrap()
        .unwrap()
        .patch;
    assert!(patch.text().contains(&"+ours".into()) || patch.text().contains(&"+theirs".into()));
    assert!(names(&root, Set::Changes).iter().all(|(n, _)| n != "both"));
    assert!(names(&root, Set::Staged).iter().all(|(n, _)| n != "both"));
}

#[test]
fn a_checkout_in_a_folder_keeps_its_name_in_every_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for name in ["one", "two"] {
        run(&root, &["init", "-q", name]);
        fs::write(root.join(name).join("bin"), b"a\0b").unwrap();
    }
    let report = scan(&root, Some(&["one".into(), "two".into()]));
    let scope = |dir: &str| {
        Target::All(Scope {
            dir: dir.into(),
            set: Set::Changes,
        })
    };
    let patch = report
        .load(&root, &scope("two"), None)
        .unwrap()
        .unwrap()
        .patch;
    assert_eq!(patch.files.len(), 1);
    assert_eq!(patch.files[0].path, Path::new("two/bin"));
    assert_eq!(patch.files[0].content, Content::Binary);
    assert!(report.load(&root, &scope("tw"), None).is_err());
    assert!(report.load(&root, &scope(""), None).is_err());
}
