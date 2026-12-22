use rusqlite::Connection;
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};
use subline_core::{Assignment, InboxKind, Place, Scope, Store, Worker};

fn work(root: &Path) -> Assignment<'_> {
    Assignment {
        root,
        goal: "goal",
        owner: "owner",
        files: "files",
        expected: "checks",
    }
}

fn place(session: u64, process: &str) -> Place {
    Place {
        daemon: b"/run/daemon\xff".to_vec(),
        session,
        process: process.into(),
    }
}

/// A registered run and its token.
fn launch(db: &mut Store, root: &Path, key: &str) -> (i64, String) {
    let task = db.create(work(root), key).unwrap();
    let claim = db
        .claim(task, &["agent".into()], &format!("{key} start"))
        .unwrap();
    let token = db.register(claim.id, &claim.ticket.unwrap(), "5").unwrap();
    (claim.id, token)
}

#[test]
fn an_event_log_from_before_times_keeps_its_rows_cursors_and_writers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let old = Connection::open(dir.join("tasks.sqlite3")).unwrap();
    old.execute_batch(include_str!("../src/schema.sql"))
        .unwrap();
    old.execute_batch(include_str!("../src/dependencies.sql"))
        .unwrap();
    old.execute_batch(
        "CREATE TABLE task_events (
           seq INTEGER PRIMARY KEY AUTOINCREMENT,
           kind TEXT NOT NULL CHECK(kind IN ('create','start')),
           task INTEGER NOT NULL REFERENCES tasks(id),
           run INTEGER REFERENCES runs(id),
           question INTEGER REFERENCES questions(id)
         );
         CREATE TRIGGER event_create AFTER INSERT ON tasks BEGIN
           INSERT INTO task_events(kind,task) VALUES('create',NEW.id);
         END;
         INSERT INTO tasks VALUES(7,'/repo','goal','owner','files','checks',NULL);
         INSERT INTO runs(id,task,state) VALUES(3,7,'running');
         UPDATE tasks SET current_run=3;
         INSERT INTO task_events(seq,kind,task,run) VALUES(41,'start',7,3);",
    )
    .unwrap();
    let before = old
        .query_row("SELECT count(*) FROM task_events", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    assert_eq!(before, 2);
    for _ in 0..2 {
        let db = Store::open(&dir).unwrap();
        let events = db.events(0, None).unwrap();
        assert_eq!(
            events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            [1, 41],
            "a saved cursor still points at the same event"
        );
        assert_eq!(db.assigned(&Scope::default()).unwrap()[0].started_ms, None);
    }
    // A worker launched before the upgrade writes through its own connection.
    old.execute("INSERT INTO questions(run,body) VALUES(3,'which')", [])
        .unwrap();
    let db = Store::open(&dir).unwrap();
    let new = db.events(41, None).unwrap();
    assert_eq!((new[0].seq, new[0].kind.as_str()), (42, "ask"));
    let row = &db.assigned(&Scope::default()).unwrap()[0];
    assert!(row.last_event.as_ref().unwrap().1.is_some());
    assert_eq!(row.question, Some((1, "which".into())));
}

#[test]
fn a_store_from_a_newer_format_says_what_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    drop(Store::open(&dir).unwrap());
    let raw = Connection::open(dir.join("tasks.sqlite3")).unwrap();
    raw.pragma_update(None, "user_version", 2).unwrap();
    let error = Store::open(&dir).err().unwrap().to_string();
    assert!(error.contains("format 2") && error.contains("newer slc"));
}

#[test]
fn a_lead_owns_the_whole_tree_and_a_reused_number_is_another_lead() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    let (first, token) = launch(&mut db, root, "one");
    let (second, _) = launch(&mut db, root, "two");
    let lead = db.lead(&place(1, "10:boot:5")).unwrap();
    assert_eq!(db.lead(&place(1, "10:boot:5")).unwrap(), lead);
    let other = db.lead(&place(1, "10:boot:6")).unwrap();
    assert_ne!(lead, other);
    db.set_lead(first, lead).unwrap();
    db.set_lead(second, other).unwrap();
    let parent = Worker {
        run: first,
        session: "5",
        token: &token,
    };
    let (_, child) = db
        .delegate(&parent, work(root), &["agent".into()], "child")
        .unwrap();
    db.runs_in(first, &place(5, "11:boot:7"), "agent").unwrap();
    let runs = |lead| {
        let scope = Scope {
            lead: Some(lead),
            ..Scope::default()
        };
        db.assigned(&scope).unwrap()
    };
    let own = runs(lead);
    assert_eq!(
        own.iter().map(|r| r.run).collect::<Vec<_>>(),
        [first, child.id]
    );
    assert_eq!(own[0].open_children, 1);
    assert_eq!(own[0].place, Some(place(5, "11:boot:7")));
    assert_eq!(own[1].parent_run, Some(first));
    assert_eq!(runs(other).len(), 1);
}

#[test]
fn a_stall_is_raised_once_and_ends_with_work_a_decision_or_a_new_attempt() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    let (run, token) = launch(&mut db, root, "one");
    let worker = Worker {
        run,
        session: "5",
        token: &token,
    };
    let open = |db: &Store| -> Vec<String> {
        let items = db.inbox(None).unwrap().into_iter();
        items
            .filter_map(|i| match i.kind {
                InboxKind::Stalled(s) => Some(s.kind),
                _ => None,
            })
            .collect()
    };
    assert!(
        db.stall(run, "running", "idle", "rests", "screen", None)
            .unwrap()
    );
    assert!(
        !db.stall(run, "running", "idle", "rests on", "", None)
            .unwrap()
    );
    // Another reason replaces it.
    assert!(
        db.stall(run, "running", "waiting", "asks", "", None)
            .unwrap()
    );
    assert_eq!(open(&db), ["waiting"]);
    // An observation from before a transition is out of date.
    assert!(
        !db.stall(run, "starting", "unregistered", "", "", None)
            .unwrap()
    );
    let q = db.ask(&worker, "which", "ask").unwrap();
    assert!(open(&db).is_empty(), "asking is work");
    db.stall(run, "running", "waiting", "asks again", "", None)
        .unwrap();
    db.reply(q, "this", "reply").unwrap();
    assert_eq!(open(&db), ["waiting"], "a reply is not the worker's work");
    let row = &db.assigned(&Scope::default()).unwrap()[0];
    assert_eq!(row.last_event.as_ref().unwrap().0, "ask");
    assert!(db.ended(run, "exit 1", "last words").unwrap());
    assert!(!db.ended(run, "exit 1", "").unwrap());
    assert_eq!(open(&db), ["ended"]);
    let events = db.events(0, None).unwrap();
    let raised: Vec<_> = events.iter().filter_map(|e| e.stall.as_ref()).collect();
    assert_eq!(raised.len(), 4);
    assert_eq!(raised[3].screen, "last words");

    assert!(db.decide(run, true, "fine", "accept").is_err());
    db.decide(run, false, "give up", "stop").unwrap();
    assert!(open(&db).is_empty());
    let decision = db.task_for_run(run).unwrap().runs[0].decision.clone();
    assert_eq!(decision.unwrap(), "exit 1 · give up");
    assert!(db.decide(run, false, "again", "stop again").is_err());

    let task = db.task_for_run(run).unwrap().id;
    let retry = db.claim(task, &["agent".into()], "retry").unwrap();
    db.ended(retry.id, "setup failed", "").unwrap();
    assert_eq!(open(&db), ["ended"]);
    db.claim(task, &["agent".into()], "third").unwrap();
    assert!(open(&db).is_empty());
}

#[test]
fn stopping_a_parent_leaves_no_stall_of_its_children() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    let (run, token) = launch(&mut db, root, "one");
    let parent = Worker {
        run,
        session: "5",
        token: &token,
    };
    let (_, child) = db
        .delegate(&parent, work(root), &["agent".into()], "child")
        .unwrap();
    db.stall(child.id, "starting", "unregistered", "", "", None)
        .unwrap();
    db.decide(run, false, "wrong way", "stop").unwrap();
    assert!(db.inbox(None).unwrap().is_empty());
}

#[test]
fn an_unread_instruction_is_raised_once_and_only_while_the_run_lives() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    let (run, token) = launch(&mut db, root, "one");
    let worker = Worker {
        run,
        session: "5",
        token: &token,
    };
    let unread = |db: &Store| -> usize {
        let items = db.inbox(None).unwrap().into_iter();
        items
            .filter(|i| matches!(i.kind, InboxKind::Unread(_)))
            .count()
    };
    db.tell(run, "first", "m1").unwrap();
    assert!(db.claim_line(run).unwrap());
    assert!(!db.claim_line(run).unwrap(), "one line for each batch");
    db.tell(run, "second", "m2").unwrap();
    assert_eq!(db.untyped().unwrap(), [run]);
    let sent = db.unread(&worker).unwrap()[1].sent_ms;
    db.raise_unread(sent).unwrap();
    assert_eq!(unread(&db), 0);
    for _ in 0..2 {
        db.raise_unread(sent + subline_core::UNREAD_MS).unwrap();
    }
    assert_eq!(unread(&db), 2);
    let events = db.events(0, None).unwrap();
    assert_eq!(events.iter().filter(|e| e.kind == "unread").count(), 2);

    let messages = db.unread(&worker).unwrap();
    db.read(&worker, &messages[..1]).unwrap();
    assert_eq!(unread(&db), 1);
    assert!(
        db.finish(&worker, "done", "checks", "early").is_err(),
        "the second one could change the result"
    );
    db.decide(run, false, "enough", "stop").unwrap();
    assert_eq!(unread(&db), 0);
    assert!(db.untyped().unwrap().is_empty());
    assert!(db.tell(run, "late", "m3").is_err());
}

#[test]
fn only_events_that_still_wait_for_this_lead_wake_it() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut db = Store::open(&root.join("state")).unwrap();
    let (run, token) = launch(&mut db, root, "one");
    let (foreign, _) = launch(&mut db, root, "two");
    let lead = db.lead(&place(1, "10:boot:5")).unwrap();
    let other = db.lead(&place(2, "11:boot:5")).unwrap();
    db.set_lead(run, lead).unwrap();
    db.set_lead(foreign, other).unwrap();
    let worker = Worker {
        run,
        session: "5",
        token: &token,
    };
    assert_eq!(db.lead_to_wake(run).unwrap(), None, "off until asked for");
    db.set_waking(lead, Some("agent"), None).unwrap();
    assert_eq!(db.lead_to_wake(run).unwrap(), Some(lead));
    let count = |db: &Store| db.pending(lead).unwrap().len();
    assert_eq!(count(&db), 0, "a launch is the lead's own act");

    let q = db.ask(&worker, "which", "ask").unwrap();
    db.stall(foreign, "running", "idle", "", "", None).unwrap();
    assert_eq!(count(&db), 1);
    db.reply(q, "this", "reply").unwrap();
    assert_eq!(count(&db), 0, "answered without a wake");

    db.stall(run, "running", "waiting", "", "", None).unwrap();
    let earlier = db.claim_wake(lead).unwrap().unwrap();
    assert_eq!(count(&db), 0);
    assert_eq!(db.claim_wake(lead).unwrap(), None, "one line");
    db.unclaim_wake(lead, earlier).unwrap();
    assert_eq!(count(&db), 1, "the line did not arrive");
    db.end_stall(run).unwrap();
    assert_eq!(count(&db), 0);

    db.stall(run, "running", "idle", "", "", None).unwrap();
    let tail = db.event_tail().unwrap();
    db.seen_until(
        other,
        tail,
        &Scope {
            root: None,
            ..Scope::default()
        },
    )
    .unwrap();
    assert_eq!(count(&db), 1, "another lead read it");
    db.seen_until(
        lead,
        tail,
        &Scope {
            root: Some(root.join("state")),
            ..Scope::default()
        },
    )
    .unwrap();
    assert_eq!(count(&db), 1, "read for another worktree only");
    db.seen_until(
        lead,
        tail,
        &Scope {
            root: None,
            ..Scope::default()
        },
    )
    .unwrap();
    assert_eq!(count(&db), 0);
    db.set_waking(lead, None, None).unwrap();
    assert_eq!(db.lead_to_wake(run).unwrap(), None);
}

#[test]
fn a_wake_that_was_turned_off_in_the_last_moment_covers_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("state")).unwrap();
    let (run, token) = launch(&mut db, tmp.path(), "one");
    let lead = db.lead(&place(1, "10:boot:5")).unwrap();
    db.set_lead(run, lead).unwrap();
    let worker = Worker {
        run,
        session: "5",
        token: &token,
    };
    db.ask(&worker, "which", "ask").unwrap();
    assert_eq!(db.claim_wake(lead).unwrap(), None);
    db.set_waking(lead, Some("agent"), None).unwrap();
    assert_eq!(db.pending(lead).unwrap().len(), 1);
}

#[test]
fn a_lead_hears_of_what_waited_in_a_run_it_takes_over() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("state")).unwrap();
    let (taken, taken_token) = launch(&mut db, tmp.path(), "one");
    let (own, own_token) = launch(&mut db, tmp.path(), "two");
    let ask = |db: &mut Store, run, token: &str| {
        let worker = Worker {
            run,
            session: "5",
            token,
        };
        db.ask(&worker, "which", "ask").unwrap();
    };
    ask(&mut db, taken, &taken_token);
    ask(&mut db, own, &own_token);
    let lead = db.lead(&place(1, "10:boot:5")).unwrap();
    db.set_lead(own, lead).unwrap();
    db.set_waking(lead, Some("agent"), None).unwrap();
    assert!(db.claim_wake(lead).unwrap().is_some());
    // Its question is older than the line this lead got.
    db.set_lead(taken, lead).unwrap();
    assert_eq!(db.pending(lead).unwrap().len(), 1);
    assert!(db.claim_wake(lead).unwrap().is_some());
    assert!(db.pending(lead).unwrap().is_empty());
}

#[test]
fn a_supervisor_from_before_stalls_still_reports_its_end_as_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let mut db = Store::open(&dir).unwrap();
    let (old, _) = launch(&mut db, tmp.path(), "one");
    let (new, _) = launch(&mut db, tmp.path(), "two");
    // This is all an earlier supervisor writes.
    let note = "Exited without a report (exit status: 1)";
    assert!(db.exit(old, note).unwrap());
    assert!(db.ended(new, note, "last words").unwrap());
    let stalls: Vec<_> = db
        .events(0, None)
        .unwrap()
        .into_iter()
        .filter_map(|e| Some((e.run?, e.stall?.screen)))
        .collect();
    assert_eq!(stalls, [(old, String::new()), (new, "last words".into())]);
    assert_eq!(db.inbox(None).unwrap().len(), 2);
}
