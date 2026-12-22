use rusqlite::Connection;
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};
use subline_core::{Assignment, Store, Worker, events::Event};

fn create(db: &mut Store, root: &Path) -> i64 {
    db.create(
        Assignment {
            root,
            goal: "private goal",
            owner: "owner",
            files: "scope",
            expected: "checks",
        },
        "create",
    )
    .unwrap()
}

#[test]
fn only_real_transitions_are_replayed_across_restarts() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let mut db = Store::open(&dir).unwrap();
    let task = create(&mut db, tmp.path());
    assert_eq!(create(&mut db, tmp.path()), task);
    let cmd = ["worker".to_owned()];
    let first = db.claim(task, &cmd, "first").unwrap().id;
    assert!(db.exit(first, "failed launch").unwrap());
    assert!(!db.exit(first, "retry").unwrap());
    let claim = db.claim(task, &cmd, "second").unwrap();
    let run = claim.id;
    let ticket = claim.ticket.unwrap();
    let token = db.register(run, &ticket, "session").unwrap();
    assert!(db.register(run, &ticket, "session").is_err());
    assert!(db.claim(task, &cmd, "second").unwrap().ticket.is_none());
    let worker = Worker {
        run,
        token: &token,
        session: "session",
    };
    let q = db.ask(&worker, "private question", "ask").unwrap();
    assert_eq!(db.ask(&worker, "private question", "ask").unwrap(), q);
    for key in ["ack", "ack", "another ack"] {
        db.reply(q, "private answer", "reply").unwrap();
        db.delivered(&worker, q).unwrap();
        db.ack(&worker, q, key).unwrap();
    }
    for _ in 0..2 {
        db.finish(&worker, "result", "evidence", "finish").unwrap();
        db.decide(run, true, "approved", "accept").unwrap();
    }
    drop(db);

    let db = Store::open(&dir).unwrap();
    let events = db.events(0, None).unwrap();
    let kinds = [
        ("create", None, None),
        ("start", Some(first), None),
        ("stopped", Some(first), None),
        ("start", Some(run), None),
        ("register", Some(run), None),
        ("ask", Some(run), Some(q)),
        ("reply", Some(run), Some(q)),
        ("delivery", Some(run), Some(q)),
        ("ack", Some(run), Some(q)),
        ("review", Some(run), None),
        ("accepted", Some(run), None),
    ];
    assert_eq!(events.len(), kinds.len());
    for (event, (kind, run, question)) in events.iter().zip(kinds) {
        assert_eq!(
            (event.task, event.kind.as_str(), event.run, event.question),
            (task, kind, run, question)
        );
    }
    assert!(events.windows(2).all(|pair| pair[0].seq < pair[1].seq));
    assert_eq!(db.events(events[3].seq, None).unwrap(), events[4..]);
    assert_eq!(db.event_tail().unwrap(), events.last().unwrap().seq);
    assert!(
        db.events(db.event_tail().unwrap(), None)
            .unwrap()
            .is_empty()
    );
    assert!(db.events(-1, None).is_err());
}

#[test]
fn old_clients_record_only_commits_after_installation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let mut old = Connection::open(dir.join("tasks.sqlite3")).unwrap();
    old.execute_batch(include_str!("../src/schema.sql"))
        .unwrap();
    old.execute_batch(
        "INSERT INTO tasks VALUES(7,'/repo','goal','owner','files','checks',NULL);
         INSERT INTO runs(id,task,state) VALUES(3,7,'running');
         UPDATE tasks SET current_run=3;",
    )
    .unwrap();
    let db = Store::open(&dir).unwrap();
    assert_eq!(db.event_tail().unwrap(), 0);
    assert_eq!(
        old.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let ask = "INSERT INTO questions(run,body) VALUES(3,'private')";
    let tx = old.transaction().unwrap();
    tx.execute(ask, []).unwrap();
    assert_eq!(
        tx.query_row("SELECT count(*) FROM task_events", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(db.events(0, None).unwrap().is_empty());
    tx.rollback().unwrap();
    assert_eq!(db.event_tail().unwrap(), 0);

    old.execute(ask, []).unwrap();
    let reader = Store::reader(&dir).unwrap().unwrap();
    assert_eq!(
        reader.events(0, None).unwrap(),
        [Event {
            seq: 1,
            kind: "ask".into(),
            task: 7,
            run: Some(3),
            question: Some(1),
            stall: None,
            message: None,
            notice: None,
            approval: None,
        }]
    );
}
