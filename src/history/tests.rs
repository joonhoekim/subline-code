use super::*;
use crate::testing::git as run;
use log::Ref;
use std::fs;

/// Two branches that were merged, a tag, and a file that was renamed.
fn repository() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut time = 1_700_000_000;
    let mut git = |args: &[&str]| {
        time += 60;
        let mut command = std::process::Command::new("git");
        let date = format!("{time} +0000");
        command.current_dir(&root).args(["-c", "user.name=Ann Lee"]);
        command.args([
            "-c",
            "user.email=ann@example.org",
            "-c",
            "commit.gpgsign=false",
        ]);
        command.args(args);
        command
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
        assert!(command.output().unwrap().status.success(), "{args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    let long = (0..30).map(|i| format!("line {i}\n")).collect::<String>();
    fs::write(root.join("old name"), &long).unwrap();
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-qm",
        "Add the first file\n\nWith a body of (two) words.",
    ]);
    git(&["checkout", "-qb", "topic"]);
    git(&["mv", "old name", "new name"]);
    git(&["commit", "-qm", "Rename it"]);
    git(&["checkout", "-q", "main"]);
    fs::write(root.join("other"), "other\n").unwrap();
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-qm",
        "Other 한글 work",
        "--author=Bob Ray <bob@example.org>",
    ]);
    git(&["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"]);
    git(&["tag", "v1"]);
    git(&["checkout", "-qb", "side"]);
    git(&["commit", "-q", "--allow-empty", "-m", "Only on side"]);
    git(&["checkout", "-q", "main"]);
    (temp, root)
}

fn wait(history: &mut History, root: &Path) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        history.poll(root, true);
        if history.result.is_some() && history.due.is_none() {
            return;
        }
        assert!(Instant::now() < end, "{:?}", history.result);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn list(root: &Path, all: bool, text: &str) -> History {
    let mut history = History::new(all);
    history.search(text.into());
    wait(&mut history, root);
    history
}

fn subjects(history: &History) -> Vec<&str> {
    history.commits.iter().map(|c| &*c.subject).collect()
}

#[test]
fn commits_come_with_their_refs_lines_and_message() {
    let (_temp, root) = repository();
    let all = list(&root, true, "");
    assert_eq!(all.result, Some(Ok(false)));
    assert_eq!(subjects(&all)[..2], ["Only on side", "Merge topic"]);
    assert_eq!(all.commits.len(), 5);
    assert_eq!(all.commits[0].refs, [Ref::Branch("side".into())]);
    let refs = [Ref::Head("main".into()), Ref::Tag("v1".into())];
    assert_eq!(all.commits[1].refs, refs);
    let graph = |c: &Commit| c.graph.iter().map(|c| c.0).collect::<String>();
    assert_eq!(graph(&all.commits[1]), "●─╮");
    assert_eq!(list(&root, false, "").commits.len(), 4);

    let first = &all.commits[4];
    assert_eq!((&*first.author, first.time), ("Ann Lee", 1_700_000_180));
    let detail = log::detail(&root, &first.id).unwrap();
    let message = ["Add the first file", "", "With a body of (two) words."];
    assert_eq!(detail.message, message);
    assert_eq!(detail.author, "Ann Lee <ann@example.org>");
    let merge = log::detail(&root, &all.commits[1].id).unwrap();
    assert_eq!(merge.parents.len(), 2);
}

#[test]
fn a_search_finds_messages_authors_paths_and_ids() {
    let (_temp, root) = repository();
    let found = |text: &str| {
        let history = list(&root, true, text);
        assert_eq!(history.result, Some(Ok(false)), "{text}");
        let all = history.commits.iter();
        all.map(|c| c.subject.to_string()).collect::<Vec<_>>()
    };
    // Signs are text, words can be anywhere in the message, in any order.
    assert_eq!(found("(TWO) first"), ["Add the first file"]);
    assert_eq!(found("한글"), ["Other 한글 work"]);
    assert_eq!(found("\"the first\" author:ann"), ["Add the first file"]);
    assert!(found("\"first the\"").is_empty());
    assert_eq!(found("author:\"bob ray\""), ["Other 한글 work"]);
    assert_eq!(found("path:other"), ["Other 한글 work"]);
    // The history of a file goes on under its former name.
    let renamed = log::of_path(Path::new("new name")).unwrap();
    assert_eq!(found(&renamed), ["Rename it", "Add the first file"]);
    assert_eq!(found("path:\"old name\"").len(), 2);
    // An option is only text here.
    assert!(found("--output=x").is_empty());
    assert!(!root.join("x").exists());

    let all = list(&root, true, "");
    let id = &all.commits[3].id;
    assert_eq!(found(&id[..8]), ["Rename it", "Add the first file"]);
    // A word of these letters is a word, also when it could name a commit.
    run(&root, &["branch", "added"]);
    assert!(found("added").is_empty());
    assert!(found("feedbeef").is_empty());
}

#[test]
fn a_moved_branch_brings_a_new_list_with_the_same_commit_selected() {
    let (_temp, root) = repository();
    let mut history = list(&root, true, "");
    history.list.select(2);
    let id = history.commits[2].id.clone();
    let refs = history.refs.unwrap();
    assert_eq!(log::refs(&root), refs);
    run(
        &root,
        &[
            "commit",
            "-q",
            "--no-gpg-sign",
            "--allow-empty",
            "-m",
            "New",
        ],
    );
    assert_ne!(log::refs(&root), refs);
    history.start(&root);
    // The old list stays until the new one is there.
    assert_eq!(history.commits.len(), 5);
    wait(&mut history, &root);
    assert_eq!(history.commits.len(), 6);
    assert_eq!(
        (history.list.index, &history.selected().unwrap().id),
        (3, &id)
    );
}

#[test]
fn a_long_history_is_read_as_far_as_it_is_looked_at() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    run(&root, &["init", "-q", "-b", "main"]);
    let mut stream = String::new();
    for i in 0..5000 {
        let time = 1_700_000_000 + i;
        stream += &format!(
            "commit refs/heads/main\ncommitter A <a> {time} +0000\ndata 3\nc {}\n",
            i % 10
        );
    }
    let mut child = std::process::Command::new("git")
        .current_dir(&root)
        .args(["fast-import", "--quiet"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), stream.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());

    let mut history = History::new(true);
    let end = Instant::now() + Duration::from_secs(20);
    while history.commits.len() < AHEAD {
        history.poll(&root, true);
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    // It waits now, and Git with it.
    std::thread::sleep(Duration::from_millis(100));
    history.poll(&root, true);
    assert!(
        history.commits.len() < 2 * AHEAD,
        "{}",
        history.commits.len()
    );
    assert!(!history.running() && history.result.is_none());
    history.key(&Key::End.into(), 10);
    assert!(history.running());
    while history.running() {
        history.poll(&root, true);
        assert!(Instant::now() < end);
    }
    // Out of sight the program ends, and the list goes on when it is back.
    history.poll(&root, false);
    assert!(history.run.is_none() && history.commits.len() > AHEAD);
    history.list.select(4999);
    wait(&mut history, &root);
    assert_eq!(history.commits.len(), 5000);
}

#[test]
fn a_repository_without_commits_and_a_folder_without_one_say_so() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // Git must not find a repository above the test.
    fs::write(root.join(".git"), "gitdir: /nowhere\n").unwrap();
    assert!(matches!(list(&root, true, "").result, Some(Err(_))));
    fs::remove_file(root.join(".git")).unwrap();
    run(&root, &["init", "-q", "-b", "main"]);
    for all in [true, false] {
        let history = list(&root, all, "");
        assert_eq!(
            (history.result, history.commits.len()),
            (Some(Ok(false)), 0)
        );
    }
}
