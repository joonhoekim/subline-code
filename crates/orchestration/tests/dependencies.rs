use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{os::unix::fs::DirBuilderExt, path::Path};
use subline_core::{Assignment, Dependency, Store, Worker};

fn assignment<'a>(root: &'a Path, goal: &'a str) -> Assignment<'a> {
    Assignment {
        root,
        goal,
        owner: "reviewer",
        files: "src",
        expected: "tests",
    }
}

fn start(db: &mut Store, task: i64, key: &str) -> (i64, String) {
    let claim = db.claim(task, &["program".into()], key).unwrap();
    let token = db
        .register(claim.id, &claim.ticket.unwrap(), "session")
        .unwrap();
    (claim.id, token)
}

fn worker(run: i64, token: &str) -> Worker<'_> {
    Worker {
        run,
        token,
        session: "session",
    }
}

fn review(db: &mut Store, task: i64, key: &str) -> i64 {
    let (run, token) = start(db, task, key);
    db.finish(
        &worker(run, &token),
        "source report",
        "source evidence",
        "finish",
    )
    .unwrap()
}

#[test]
fn only_the_last_acceptance_wakes_the_dependent_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let root = other.path().canonicalize().unwrap();
    let mut db = Store::open(&tmp.path().join("state")).unwrap();
    let a = db.create(assignment(tmp.path(), "first"), "a").unwrap();
    let b = db.create(assignment(tmp.path(), "second"), "b").unwrap();
    let c = db
        .create_after(assignment(&root, "both"), &[a, b], None, "c")
        .unwrap();
    let r1 = review(&mut db, a, "r1");
    let r2 = review(&mut db, b, "r2");
    let cursor = db.event_tail().unwrap();
    db.decide(r1, true, "ok", "one").unwrap();
    assert!(db.events(cursor, Some(&root)).unwrap().is_empty());
    db.decide(r2, true, "ok", "two").unwrap();
    db.decide(r2, true, "ok", "two").unwrap();
    let batch = db.events(cursor, Some(&root)).unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(
        (batch[0].kind.as_str(), batch[0].task, batch[0].run),
        ("ready", c, None)
    );
    assert_eq!(db.task(c).unwrap().state(), "pending");
}

#[test]
fn version_one_reader_and_receipt_survive_upgrade_and_old_launches_are_gated() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("state");
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let legacy = Connection::open(dir.join("tasks.sqlite3")).unwrap();
    legacy
        .execute_batch(include_str!("../src/schema.sql"))
        .unwrap();
    legacy.execute(
        "INSERT INTO tasks(root,goal,owner,files,expected) VALUES(?,'first','reviewer','src','tests')",
        [root.to_str().unwrap()],
    ).unwrap();
    let payload = serde_json::json!(["create", root, "first", "reviewer", "src", "tests"]);
    legacy
        .execute(
            "INSERT INTO requests VALUES('lead','original',?,1)",
            [hex::encode(Sha256::digest(payload.to_string()))],
        )
        .unwrap();
    let reader = Store::reader(&dir).unwrap().unwrap();
    let first = reader.list(&root).unwrap().pop().unwrap();
    assert_eq!(first.state(), "pending");
    assert!(first.dependencies.is_empty() && first.follow_up.is_none());
    assert!(!legacy.table_exists(None, "task_dependencies").unwrap());

    let mut db = Store::open(&dir).unwrap();
    assert_eq!(
        db.create(assignment(&root, "first"), "original").unwrap(),
        1
    );
    let next = db
        .create_after(assignment(&root, "next"), &[1], None, "next")
        .unwrap();
    assert_eq!(reader.task(next).unwrap().state(), "blocked");
    assert_eq!(
        legacy
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let launch = "INSERT INTO runs(task,state,ticket) VALUES(?,'starting','ticket')";
    let error = legacy.execute(launch, [next]).unwrap_err();
    assert!(error.to_string().contains("T1 (pending)"), "{error}");
    let run = review(&mut db, 1, "start");
    db.decide(run, true, "accepted", "accept").unwrap();
    Store::open(&dir).unwrap();
    assert_eq!(legacy.execute(launch, [next]).unwrap(), 1);
}

#[test]
fn an_older_acceptance_cannot_release_a_stopped_task() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("state");
    let mut db = Store::open(&dir).unwrap();
    let first = db.create(assignment(root, "first"), "first").unwrap();
    let next = db
        .create_after(assignment(root, "next"), &[first], None, "next")
        .unwrap();
    let accepted = review(&mut db, first, "first run");
    db.decide(accepted, true, "accepted", "accept").unwrap();
    let (child, _) = start(&mut db, next, "start");
    db.decide(child, false, "stop", "stop").unwrap();
    assert_eq!(db.task(next).unwrap().state(), "stopped");

    // Simulate a replaced closed run, which the current API cannot create.
    let legacy = Connection::open(dir.join("tasks.sqlite3")).unwrap();
    legacy
        .execute(
            "INSERT INTO runs(task,state,ticket) VALUES(?,'starting','ticket')",
            [first],
        )
        .unwrap();
    legacy
        .execute(
            "UPDATE tasks SET current_run=last_insert_rowid() WHERE id=?",
            [first],
        )
        .unwrap();
    assert_eq!(db.task(next).unwrap().state(), "blocked");
    assert!(db.claim(next, &["program".into()], "retry").is_err());
    assert!(
        db.create_after(assignment(root, "follow"), &[], Some(accepted), "follow")
            .is_err()
    );
}

#[test]
fn every_current_run_must_be_accepted_even_across_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let other = root.join("other");
    std::fs::create_dir(&other).unwrap();
    let mut db = Store::open(&root.join("state")).unwrap();
    let first = db.create(assignment(root, "first"), "first").unwrap();
    let second = db.create(assignment(&other, "second"), "second").unwrap();
    let create = |db: &mut Store, after: &[i64]| {
        db.create_after(assignment(root, "next"), after, None, "next")
    };
    for bad in [3, 4, -1] {
        assert!(create(&mut db, &[first, bad]).is_err());
    }
    let next = create(&mut db, &[second, first, first]).unwrap();
    assert_eq!(next, 3);
    assert_eq!(create(&mut db, &[first, second]).unwrap(), next);
    assert!(create(&mut db, &[first]).is_err());
    let run = review(&mut db, second, "start second");
    let blocked = |db: &mut Store, expected: &str| {
        assert_eq!(db.task(next).unwrap().state(), "blocked");
        let error = db.claim(next, &["program".into()], "launch").err().unwrap();
        assert!(error.to_string().contains(expected), "{error}");
        assert!(db.task(next).unwrap().runs.is_empty());
    };
    blocked(&mut db, "T1 (pending), T2 (review)");
    db.decide(run, false, "redo", "reject").unwrap();
    let accepted = review(&mut db, first, "start first");
    db.decide(accepted, true, "accepted", "accept first")
        .unwrap();
    blocked(&mut db, "T2 (stopped)");
    let (replacement, token) = start(&mut db, second, "retry second");
    blocked(&mut db, "T2 (running)");
    db.finish(&worker(replacement, &token), "fixed", "tests", "finish")
        .unwrap();
    blocked(&mut db, "T2 (review)");
    db.decide(replacement, true, "accepted", "accept second")
        .unwrap();
    let task = db.task(next).unwrap();
    assert_eq!(task.state(), "pending");
    assert_eq!(
        task.dependencies,
        [first, second].map(|id| Dependency {
            id,
            state: "closed".into()
        })
    );
    let (run, _) = start(&mut db, next, "launch");
    let replay = db.claim(next, &["program".into()], "launch").unwrap();
    assert_eq!(replay.id, run);
    assert!(replay.ticket.is_none());
}

#[test]
fn follow_up_links_one_closed_current_run_without_copying_text_or_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("state");
    let mut db = Store::open(&dir).unwrap();
    let source = db.create(assignment(root, "source goal"), "first").unwrap();
    let old = review(&mut db, source, "first attempt");
    db.decide(old, false, "redo", "reject").unwrap();
    let (run, token) = start(&mut db, source, "second attempt");
    db.finish(
        &worker(run, &token),
        "source report",
        "source evidence",
        "finish",
    )
    .unwrap();
    let follow = |db: &mut Store, root: &Path, run| {
        db.create_after(assignment(root, "next"), &[], Some(run), "next")
    };
    assert!(follow(&mut db, root, run).is_err());
    db.decide(run, true, "source decision", "accept").unwrap();
    assert!(follow(&mut db, root, old).is_err());
    assert!(follow(&mut db, root, 99).is_err());
    assert!(follow(&mut db, &dir, run).is_err());
    assert_eq!(db.task_for_run(old).unwrap().runs[0].id, run);
    let next = follow(&mut db, root, run).unwrap();
    assert_eq!(follow(&mut db, root, run).unwrap(), next);
    assert!(db.create(assignment(root, "next"), "next").is_err());
    let explicit = db
        .create_after(assignment(root, "also"), &[source], Some(run), "also")
        .unwrap();
    assert_eq!(db.task(explicit).unwrap().dependencies.len(), 1);
    let (child, secret) = start(&mut db, next, "launch");
    assert!(db.context(&worker(child, &token)).is_err());
    assert!(db.context(&worker(run, &secret)).is_err());
    let context = db.context(&worker(child, &secret)).unwrap();
    assert_eq!(context.follow_up, Some(run));
    assert_eq!(
        context.dependencies,
        [Dependency {
            id: source,
            state: "closed".into()
        }]
    );
    assert_eq!(context.runs.len(), 1);
    assert_eq!(context.goal, "next");
    assert!(context.runs[0].result.is_none() && context.runs[0].evidence.is_none());
    assert!(context.runs[0].decision.is_none());
}
