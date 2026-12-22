//! Changing and cancelling tasks, objectives, reports and progress.
use std::path::Path;
use subline_core::{Assignment, Change, InboxKind, Report, Scope, Store, Worker};

fn open(dir: &Path) -> Store {
    Store::open(&dir.join("state")).unwrap()
}

fn create(db: &mut Store, root: &Path, goal: &str, after: &[i64]) -> i64 {
    let a = Assignment {
        root,
        goal,
        owner: "worker",
        files: "all",
        expected: "checks",
    };
    db.create_after(a, after, None, goal).unwrap()
}

/// A run that is at work, with its credential.
fn start(db: &mut Store, task: i64) -> (i64, String) {
    let key = subline_core::random_key().unwrap();
    let claim = db.claim(task, &["x".into()], &key).unwrap();
    let token = db.register(claim.id, &claim.ticket.unwrap(), "3").unwrap();
    (claim.id, token)
}

fn worker(run: &(i64, String)) -> Worker<'_> {
    Worker {
        run: run.0,
        session: "3",
        token: &run.1,
    }
}

fn error<T>(result: anyhow::Result<T>) -> String {
    format!("{:#}", result.err().expect("an error"))
}

fn kinds(db: &Store) -> Vec<String> {
    let events = db.events(0, None).unwrap();
    events.into_iter().map(|e| e.kind).collect()
}

#[test]
fn a_task_changes_only_before_its_first_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let first = create(&mut db, dir.path(), "first", &[]);
    let task = create(&mut db, dir.path(), "second", &[first]);
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let change = Change {
        goal: Some("better"),
        after: Some(&[]),
        root: Some(&other),
        ..Change::default()
    };
    db.update(task, change, "k").unwrap();
    db.update(task, change, "k").unwrap();
    let t = db.task(task).unwrap();
    assert_eq!((t.goal.as_str(), t.owner.as_str()), ("better", "worker"));
    assert_eq!(t.root, other.canonicalize().unwrap());
    assert_eq!(t.state(), "pending");
    assert_eq!(kinds(&db), ["create", "create", "update"]);
    // Only an earlier task can come first, so nothing waits in a circle.
    let later = Change {
        after: Some(&[task]),
        ..Change::default()
    };
    assert!(error(db.update(first, later, "l")).contains("earlier task"));
    start(&mut db, task);
    assert!(error(db.update(task, change, "m")).contains("started as R1"));
}

#[test]
fn a_cancelled_task_leaves_the_work_for_good() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let first = create(&mut db, dir.path(), "first", &[]);
    let second = create(&mut db, dir.path(), "second", &[first]);
    assert!(error(db.cancel(first, "no", "a")).starts_with("T2 would wait"));
    db.cancel(second, "not needed", "b").unwrap();
    assert_eq!(db.task(second).unwrap().state(), "cancelled");
    let run = start(&mut db, first);
    assert!(error(db.cancel(first, "no", "c")).contains("Stop that run first"));
    // It ends without a report, and the lead does not want another attempt.
    db.ended(run.0, "Exited without a report (0)", "").unwrap();
    assert_eq!(db.inbox(None).unwrap().len(), 1);
    db.cancel(first, "no", "d").unwrap();
    assert!(db.inbox(None).unwrap().is_empty());
    assert!(db.assigned(&Scope::default()).unwrap().is_empty());
    assert!(error(db.claim(first, &["x".into()], "e")).contains("cancelled"));
    let a = Assignment {
        root: dir.path(),
        goal: "g",
        owner: "o",
        files: "f",
        expected: "e",
    };
    assert!(error(db.create_after(a, &[first], None, "f")).contains("cancelled"));
}

#[test]
fn a_cancelled_task_never_becomes_ready() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let first = create(&mut db, dir.path(), "first", &[]);
    let dropped = create(&mut db, dir.path(), "dropped", &[first]);
    let kept = create(&mut db, dir.path(), "kept", &[first]);
    db.cancel(dropped, "no", "a").unwrap();
    let run = start(&mut db, first);
    db.finish(&worker(&run), "done", "checked", "b").unwrap();
    db.decide(run.0, true, "good", "c").unwrap();
    let events = db.events(0, None).unwrap();
    let ready = events.iter().filter(|e| e.kind == "ready");
    assert_eq!(ready.map(|e| e.task).collect::<Vec<_>>(), [kept]);
}

#[test]
fn a_client_that_does_not_know_of_cancelling_can_neither_start_nor_await_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let task = create(&mut db, dir.path(), "first", &[]);
    db.cancel(task, "no", "a").unwrap();
    let raw = rusqlite::Connection::open(dir.path().join("state/tasks.sqlite3")).unwrap();
    let start = raw.execute(
        "INSERT INTO runs(task,state,ticket) VALUES(?,'starting','x')",
        [task],
    );
    assert!(start.unwrap_err().to_string().contains("cancelled"));
    let next = create(&mut db, dir.path(), "next", &[]);
    let wait = raw.execute(
        "INSERT INTO task_dependencies(task,predecessor) VALUES(?,?)",
        [next, task],
    );
    assert!(wait.unwrap_err().to_string().contains("cancelled"));
}

#[test]
fn a_parent_can_finish_once_a_stopped_child_is_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let task = create(&mut db, dir.path(), "parent", &[]);
    let run = start(&mut db, task);
    let root = dir.path().canonicalize().unwrap();
    let a = Assignment {
        root: &root,
        goal: "child",
        owner: "o",
        files: "f",
        expected: "e",
    };
    let (child, claim) = db
        .delegate(&worker(&run), a, &["x".into()], "child")
        .unwrap();
    db.decide(claim.id, false, "wrong", "stop").unwrap();
    assert!(error(db.finish(&worker(&run), "r", "e", "f")).contains("delegated"));
    db.cancel(child, "not needed", "cancel").unwrap();
    assert_eq!(db.children(&worker(&run)).unwrap().1[0].state, "cancelled");
    db.finish(&worker(&run), "r", "e", "g").unwrap();
}

#[test]
fn an_objective_covers_what_is_delegated_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let objective = db.new_objective("Release", "o").unwrap();
    let inside = create(&mut db, dir.path(), "inside", &[]);
    let outside = create(&mut db, dir.path(), "outside", &[]);
    let change = Change {
        objective: Some(Some(objective)),
        ..Change::default()
    };
    db.update(inside, change, "in").unwrap();
    let run = start(&mut db, inside);
    let other = start(&mut db, outside);
    let root = dir.path().canonicalize().unwrap();
    let a = Assignment {
        root: &root,
        goal: "child",
        owner: "o",
        files: "f",
        expected: "e",
    };
    let (child, claim) = db
        .delegate(&worker(&run), a, &["x".into()], "child")
        .unwrap();
    assert_eq!(db.task(child).unwrap().objective, Some(objective));
    let scope = Scope {
        objective: Some(objective),
        ..Scope::default()
    };
    db.ask(&worker(&run), "which", "q").unwrap();
    db.ask(&worker(&other), "which", "q").unwrap();
    let tasks = |rows: Vec<i64>| rows.into_iter().collect::<std::collections::BTreeSet<_>>();
    let inbox = db.inbox_in(&scope).unwrap();
    assert_eq!(
        tasks(inbox.iter().map(|i| i.task).collect()),
        [inside].into()
    );
    let runs = db.assigned(&scope).unwrap();
    assert_eq!(
        tasks(runs.iter().map(|r| r.run).collect()),
        [run.0, claim.id].into()
    );
    let asks = db.events_of(0, &scope, Some(&["ask".into()])).unwrap();
    assert_eq!(asks.iter().map(|e| e.task).collect::<Vec<_>>(), [inside]);
    let list = db.objectives().unwrap();
    assert_eq!(list[0].tasks.values().sum::<u32>(), 2);
    assert!(list[0].open());
    assert!(error(db.tasks_of(9)).contains("unknown objective O9"));
}

#[test]
fn a_failed_report_says_so_and_is_not_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let task = create(&mut db, dir.path(), "first", &[]);
    let run = start(&mut db, task);
    let files = ["src/b.rs".to_owned(), "src/a.rs".into(), "src/a.rs".into()];
    let report = Report {
        result: "No access",
        evidence: "The log",
        failed: true,
        files: &files,
        file: Some("/tmp/report.md"),
        ..Report::default()
    };
    db.report(&worker(&run), &report, "f").unwrap();
    db.report(&worker(&run), &report, "f").unwrap();
    let as_done = Report {
        failed: false,
        ..report
    };
    assert!(error(db.report(&worker(&run), &as_done, "f")).contains("different input"));
    let inbox = db.inbox(None).unwrap();
    let InboxKind::Review { outcome, .. } = &inbox[0].kind else {
        panic!("{inbox:?}")
    };
    assert!(outcome.failed);
    assert_eq!(outcome.files, ["src/a.rs", "src/b.rs"]);
    assert_eq!(outcome.file.as_deref(), Some("/tmp/report.md"));
    assert!(db.assigned(&Scope::default()).unwrap()[0].failed);
    assert!(error(db.decide(run.0, true, "ok", "a")).contains("could not finish"));
    db.decide(run.0, false, "again", "b").unwrap();
    start(&mut db, task);
}

#[test]
fn progress_is_kept_without_an_event_and_ends_a_stall() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = open(dir.path());
    let task = create(&mut db, dir.path(), "first", &[]);
    let run = start(&mut db, task);
    db.stall(run.0, "running", "limit", "at a limit", "", Some(7000))
        .unwrap();
    let stalled = &db.assigned(&Scope::default()).unwrap()[0];
    assert_eq!(stalled.resets_ms, Some(7000));
    let before = db.event_tail().unwrap();
    for n in 0..25 {
        db.progress(&worker(&run), &format!("step {n}")).unwrap();
    }
    assert_eq!(db.event_tail().unwrap(), before);
    let now = &db.assigned(&Scope::default()).unwrap()[0];
    assert!(now.stall.is_none());
    assert_eq!(now.progress.as_ref().unwrap().0, "step 24");
    let kept = &db.task(task).unwrap().runs[0].progress;
    assert_eq!((kept.len(), kept[0].body.as_str()), (20, "step 5"));
    assert!(db.progress(&worker(&run), "two\nlines").is_err());
}

#[test]
fn a_database_from_before_these_tables_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let builder = &mut std::fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(builder, 0o700)
        .create(&state)
        .unwrap();
    let old = rusqlite::Connection::open(state.join("tasks.sqlite3")).unwrap();
    for sql in [
        include_str!("../src/schema.sql"),
        include_str!("../src/dependencies.sql"),
        include_str!("../src/delegation.sql"),
        include_str!("../src/supervision.sql"),
        include_str!("../src/events.sql"),
        include_str!("../src/notices.sql"),
        include_str!("../src/approvals.sql"),
        "INSERT INTO tasks(root,goal,owner,files,expected) VALUES('/r','old','o','f','e');
         INSERT INTO runs(task,state,ticket) VALUES(1,'starting','t');
         UPDATE tasks SET current_run=1;
         INSERT INTO run_stalls(run,kind,reason,screen) VALUES(1,'unregistered','r','s');",
    ] {
        old.execute_batch(sql).unwrap();
    }
    let reader = Store::reader(&state).unwrap().unwrap();
    let before = reader.inbox(None).unwrap();
    assert!(matches!(&before[0].kind, InboxKind::Stalled(s) if s.resets_ms.is_none()));
    assert_eq!(reader.list(Path::new("/r")).unwrap()[0].state(), "starting");
    let mut db = Store::open(&state).unwrap();
    assert_eq!(db.inbox(None).unwrap(), before);
    assert_eq!(db.task(1).unwrap().goal, "old");
    // The earlier client goes on beside this one.
    old.execute_batch(
        "UPDATE runs SET state='stopped',ticket=NULL,decision='Exited without a report (0)';",
    )
    .unwrap();
    assert_eq!(db.inbox(None).unwrap().len(), 1);
    db.cancel(1, "no", "k").unwrap();
    assert!(db.inbox(None).unwrap().is_empty());
}
