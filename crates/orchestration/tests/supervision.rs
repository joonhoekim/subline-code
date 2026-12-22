use rusqlite::Connection;
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};
use subline_core::{Assignment, Place, Scope, Store, Worker};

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
            root: None,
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
