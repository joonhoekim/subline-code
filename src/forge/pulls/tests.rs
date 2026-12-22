use super::*;
use crate::testing::git;
use std::fs;
use subline_forge::{Kind, change::State};

fn repo() -> Repo {
    Repo {
        kind: Kind::GitHub,
        host: "github.com".into(),
        path: "o/r".into(),
    }
}

fn node(number: u64, state: &str, head: &str, source: &str) -> serde_json::Value {
    serde_json::json!({
        "number": number, "title": "t", "url": format!("https://github.com/o/r/pull/{number}"),
        "state": state, "isDraft": false, "author": {"login": "a"},
        "headRefName": "topic", "headRefOid": head, "baseRefName": "main",
        "mergeable": "MERGEABLE", "reviewDecision": null,
        "updatedAt": "2026-12-22T09:24:02Z", "maintainerCanModify": false,
        "isCrossRepository": source != "o/r",
        "headRepository": {"nameWithOwner": source},
        "baseRepository": {"nameWithOwner": "o/r"},
        "reviewThreads": {"nodes": []}, "statusCheckRollup": null
    })
}

/// Look up `topic` in `root` where the service answers with `nodes`.
fn found(root: &Path, nodes: &[serde_json::Value], links: &[Link]) -> Option<u64> {
    let fake = tempfile::tempdir().unwrap();
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake/gh");
    let answer = serde_json::json!({"data": {
        "rateLimit": {"remaining": 5000, "resetAt": "2026-12-22T10:00:00Z"},
        "repository": {"nameWithOwner": "New/Name",
                       "w0": {"nodes": nodes}, "w1": {"nodes": nodes}},
        "w0": {"n": node(40, "OPEN", "x", "z/z")}
    }});
    fs::write(
        fake.path().join("gh"),
        format!("cat <<'END'\n{answer}\nEND\n"),
    )
    .unwrap();
    let client = Client {
        repo: repo(),
        explicit: true,
        programs: Programs {
            gh: program,
            env: vec![("FAKE_FORGE".into(), fake.path().into())],
            ..Programs::default()
        },
    };
    let local = Local::read(root).unwrap();
    let trees = [(root.to_owned(), "topic".to_owned())];
    let links = [(root.to_owned(), links.to_vec())];
    let (changes, _) = find(&client, &local, root, &trees, &links).unwrap();
    changes.get(root).map(|c| c.number)
}

#[test]
fn a_branch_gets_its_own_pull_request_and_not_one_that_only_shares_the_name() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q", "-b", "topic"]);
    git(root, &["remote", "add", "origin", "https://github.com/o/r"]);
    let commit = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "a"];
    git(root, &commit);
    let first = local::read(root, &["rev-parse", "HEAD"]).unwrap();
    let unknown = "0123456789012345678901234567890123456789";
    let merged = node(5, "MERGED", &first, "o/r");
    // Another branch came from a fork, which has a branch of this name too.
    let fork = "https://github.com/stranger/r";
    git(root, &["config", "branch.other.remote", fork]);
    assert_eq!(
        found(root, &[node(9, "OPEN", unknown, "stranger/r")], &[]),
        None
    );
    assert_eq!(found(root, std::slice::from_ref(&merged), &[]), Some(5));
    let open = node(6, "OPEN", unknown, "o/r");
    assert_eq!(found(root, &[merged.clone(), open.clone()], &[]), Some(6));
    // New work under an old name does not belong to the merged request.
    git(root, &commit);
    assert_eq!(found(root, &[merged], &[]), None);
    // The remote still has the name from before the repository was renamed.
    let renamed = node(8, "OPEN", unknown, "New/Name");
    assert_eq!(found(root, &[renamed], &[]), Some(8));
    // Its commit was never here. The branch is newer than the merge.
    let mut old = node(3, "MERGED", unknown, "o/r");
    old["updatedAt"] = "2020-01-01T00:00:00Z".into();
    assert_eq!(found(root, std::slice::from_ref(&old), &[]), None);
    old["updatedAt"] = "2999-01-01T00:00:00Z".into();
    assert_eq!(found(root, &[old], &[]), Some(3));
    // This one is from the fork.
    git(root, &["config", "branch.topic.remote", fork]);
    let theirs = node(9, "OPEN", unknown, "stranger/r");
    assert_eq!(found(root, &[theirs], &[]), Some(9));
    git(root, &["config", "--unset", "branch.topic.remote"]);
    let link = Link::parse("https://github.com/z/z/pull/40").unwrap();
    assert_eq!(found(root, &[open], &[link]), Some(40));
}

fn update(answer: Result<Answer, Failure>) -> PullUpdate {
    PullUpdate {
        project: "/p".into(),
        trees: vec![],
        links: vec![],
        saved_only: false,
        wish: 0,
        done: HashSet::new(),
        answer,
    }
}

fn answered(state: State, pending: u32, at: u64) -> PullUpdate {
    let change = Change {
        number: 1,
        title: String::new(),
        url: String::new(),
        repo: "o/r".into(),
        author: String::new(),
        state,
        branch: "topic".into(),
        source: None,
        base: "main".into(),
        head: String::new(),
        checks: subline_forge::change::Checks {
            pending,
            ..Default::default()
        },
        review: Default::default(),
        unresolved: 0,
        conflict: Some(false),
        editable: false,
        updated: 0,
    };
    update(Ok(Answer {
        repo: Some(repo()),
        changes: [("/p".into(), change)].into(),
        checked: Some(at),
        shared: false,
        scarce: None,
    }))
}

#[test]
fn requests_slow_down_while_nothing_changes_and_stop_at_a_limit() {
    let mut pulls = Pulls::default();
    let due = |pulls: &Pulls, watched| pulls.projects[Path::new("/p")].due(watched);
    assert!(pulls.apply(answered(State::Open, 1, 100), 100));
    assert_eq!(due(&pulls, false), 100 + RUNNING);
    assert!(pulls.apply(answered(State::Open, 0, 200), 200));
    assert_eq!(due(&pulls, false), 200 + LEAST);
    let mut now = 200;
    for _ in 0..8 {
        now = due(&pulls, false);
        assert!(!pulls.apply(answered(State::Open, 0, now), now));
    }
    assert_eq!(due(&pulls, false), now + MOST);
    assert_eq!(due(&pulls, true), now + WATCHED);
    let limit = Problem::RateLimit {
        host: "github.com".into(),
        until: Some(now + 5000),
    };
    assert!(pulls.apply(update(Err(Box::new((Some(repo()), limit)))), now + 10));
    assert_eq!(due(&pulls, true), now + 5000);
    assert_eq!(pulls.halted["github.com"], now + 5000);
    let project = &pulls.projects[Path::new("/p")];
    assert_eq!((project.changes.len(), project.checked), (1, Some(now)));
    assert!(pulls.apply(answered(State::Open, 0, now + 5001), now + 5001));
    assert_eq!(pulls.projects[Path::new("/p")].problem, None);
}

#[test]
fn a_link_added_during_a_request_stays_and_is_asked_about_next() {
    let project = Path::new("/p");
    let link = || Link::parse("https://github.com/o/r/pull/9").unwrap();
    let mut pulls = Pulls::default();
    pulls.apply(answered(State::Open, 0, 100), 100);
    // The user links while a request without the link is on its way.
    pulls.links.insert(project.into(), vec![link()]);
    pulls.hurry(project);
    let mut reply = answered(State::Open, 0, 101);
    reply.links = vec![(project.into(), vec![])];
    pulls.apply(reply, 101);
    assert_eq!(pulls.links[project], [link()]);
    let known = &pulls.projects[project];
    assert!(known.due(false) == 0 && known.force);
    let mut reply = answered(State::Open, 0, 102);
    reply.wish = known.wish;
    pulls.apply(reply, 102);
    assert!(pulls.projects[project].due(false) > 102 && !pulls.projects[project].force);
}

#[test]
fn a_second_window_looks_after_the_first_and_stuck_checks_slow_down() {
    let project = Path::new("/p");
    let [mut first, mut second] = [Pulls::default(), Pulls::default()];
    let mut now = 0;
    for _ in 0..8 {
        first.apply(answered(State::Open, 0, now), now);
        let mut reply = answered(State::Open, 0, now);
        if let Ok(answer) = &mut reply.answer {
            answer.shared = true;
        }
        second.apply(reply, now + BEHIND);
        let (one, two) = (&first.projects[project], &second.projects[project]);
        // By then the first has a new answer, which is young enough.
        assert_eq!(two.due(false), one.due(false) + BEHIND);
        assert!(BEHIND < two.patience(false) && BEHIND < two.patience(true));
        now = one.due(false);
    }
    // Checks that nobody starts are not worth a request every half minute.
    let mut pulls = Pulls::default();
    let mut now = 1000;
    for _ in 0..200 {
        pulls.apply(answered(State::Open, 1, now), now);
        now = pulls.projects[project].due(false);
    }
    assert_eq!(pulls.projects[project].idle, MOST);
    pulls.apply(answered(State::Open, 2, now), now);
    assert_eq!(pulls.projects[project].idle, RUNNING);
}

#[test]
fn saved_states_keep_names_that_are_not_text() {
    let path = PathBuf::from(OsString::from_vec(b"/a/\xff".to_vec()));
    let trees = vec![(path.clone(), "topic".to_owned())];
    let PullUpdate { answer, .. } = answered(State::Open, 0, 5);
    let change = answer.unwrap_or_else(|_| unreachable!()).changes;
    let saved = Saved {
        checked: 5,
        repo: None,
        trees: names(&trees),
        changes: change.into_values().map(Some).collect(),
        folder: path.as_os_str().as_bytes().to_vec(),
    };
    let text = serde_json::to_vec(&saved).unwrap();
    let back: Saved = serde_json::from_slice(&text).unwrap();
    assert_eq!(back.trees, names(&trees));
    assert_eq!(back.answer(&trees).changes[&path].number, 1);
}

#[test]
fn a_worktree_is_done_only_when_the_merge_had_all_its_commits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    git(root, &["init", "-q", "-b", "topic"]);
    let commit = ["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "a"];
    git(root, &commit);
    let head = local::read(root, &["rev-parse", "HEAD"]).unwrap();
    let trees = [(root.to_owned(), "topic".to_owned())];
    let is_done = |state, head: &str| {
        let answer = answered(state, 0, 5).answer.unwrap_or_else(|_| panic!());
        let mut change = answer.changes.into_values().next().unwrap();
        change.head = head.to_owned();
        !done(&trees, &[(root.to_owned(), change)].into()).is_empty()
    };
    assert!(is_done(State::Merged, &head));
    assert!(!is_done(State::Open, &head));
    assert!(!is_done(State::Merged, &"0123456789".repeat(4)));
    git(root, &commit);
    assert!(!is_done(State::Merged, &head), "a commit came after it");
}
