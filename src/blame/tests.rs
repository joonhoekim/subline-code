use super::*;
use crate::testing::git;
use std::{fs, time::Instant};

fn wait(root: &Path, subject: &Subject) -> Blame {
    let mut blame = Blame::at(0);
    let source = read::source(root, subject);
    let (dir, of) = (root.to_owned(), subject.clone());
    blame.run = Some(Stream::start(move |out| {
        read::blame(&dir, &of, source, out)
    }));
    let end = Instant::now() + Duration::from_secs(20);
    while blame.running() {
        blame.poll(true);
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    blame
}

fn subject(path: &str, version: Version) -> Subject {
    Subject {
        dir: PathBuf::new(),
        path: path.into(),
        version,
    }
}

fn found(blame: &Blame) -> Vec<&str> {
    let lines = 0..blame.origins.len();
    lines
        .map(|i| match blame.commit(i) {
            Some(commit) if commit.id.is_empty() => "new",
            Some(commit) => &commit.summary,
            None => "?",
        })
        .collect()
}

#[test]
fn lines_name_their_commit_in_every_version_and_skip_ignored_ones() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let run = |args: &[&str]| git(&root, args);
    let commit = |text: &str, name: &str| {
        fs::write(root.join("한 file"), text).unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "--no-gpg-sign", "-m", name]);
    };
    run(&["init", "-q", "-b", "main"]);
    commit("one\ntwo\nthree\n", "first");
    commit("one\nTWO\nthree\n", "second");
    commit("  one\n  TWO\n  three\n", "format");
    let worktree = subject("한 file", Version::Worktree);
    assert_eq!(found(&wait(&root, &worktree)), ["format"; 3]);

    let format = crate::changes::output(&root, &["rev-parse", "HEAD"]).unwrap();
    fs::write(root.join(".git-blame-ignore-revs"), &format).unwrap();
    fs::write(root.join("한 file"), "  one\n  TWO\nstaged\n  three\n").unwrap();
    run(&["add", "한 file"]);
    fs::write(root.join("한 file"), "  one\n  TWO\nstaged\n  three\nlast").unwrap();
    let blame = wait(&root, &worktree);
    assert!(blame.text.as_ref().unwrap().skips);
    assert_eq!(found(&blame), ["first", "second", "new", "first", "new"]);
    assert_eq!(blame.origins[3].unwrap().1, 3);
    let previous = blame.commit(1).unwrap().previous.clone().unwrap();
    assert_eq!(previous.1, Path::new("한 file"));
    let index = subject("한 file", Version::Index);
    assert_eq!(
        found(&wait(&root, &index)),
        ["first", "second", "new", "first"]
    );
    let before = subject("한 file", Version::Commit(previous.0));
    assert_eq!(found(&wait(&root, &before)), ["first"; 3]);

    fs::write(root.join("untracked"), "a\n").unwrap();
    let new = wait(&root, &subject("untracked", Version::Worktree));
    assert_eq!(new.result, Some(Err("No commit has this file yet".into())));
    assert_eq!(new.text.unwrap().lines.len(), 1);
    fs::write(root.join("binary"), "a\0b").unwrap();
    for name in ["binary", "missing", "../outside"] {
        let result = wait(&root, &subject(name, Version::Worktree)).result;
        assert!(matches!(result, Some(Err(_))), "{name}");
    }
    fs::write(root.join(".git-blame-ignore-revs"), "nonsense\n").unwrap();
    let Some(Err(error)) = wait(&root, &worktree).result else {
        panic!("the list is broken");
    };
    assert!(error.contains(".git-blame-ignore-revs"), "{error}");
}
