//! A store that an earlier version wrote, opened by this one.
use std::{collections::BTreeMap, fs, os::unix::fs::PermissionsExt, path::Path};

use rusqlite::Connection;
use subline_core::{InboxKind, Store};

/// The store in `dir` as the earlier version left it.
fn earlier(dir: &Path) {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    let db = Connection::open(dir.join("tasks.sqlite3")).unwrap();
    db.execute_batch(include_str!("fixtures/first-store.sql"))
        .unwrap();
}

#[test]
fn every_task_of_an_earlier_store_is_there_in_its_state() {
    let dir = tempfile::tempdir().unwrap();
    earlier(dir.path());
    let store = Store::open(dir.path()).unwrap();
    let tasks = store.list(Path::new("/project")).unwrap();
    let states: BTreeMap<i64, &str> = tasks.iter().map(|t| (t.id, t.state())).collect();
    let expected = [
        (1, "pending"),
        (2, "running"),
        (3, "waiting"),
        (4, "answered"),
        (5, "review"),
        (6, "closed"),
        (7, "stopped"),
        (8, "stopped"),
        (9, "running"),
        (10, "blocked"),
        (11, "pending"),
        (12, "running"),
        (13, "pending"),
    ];
    assert_eq!(states, BTreeMap::from(expected));
    let of = |id| tasks.iter().find(|t| t.id == id).unwrap();
    assert_eq!(of(12).parent_run, Some(8));
    assert_eq!(of(13).follow_up, Some(5));
    assert_eq!(of(6).runs[0].decision.as_deref(), Some("fine"));
    let mut waits: Vec<_> = store.inbox(None).unwrap();
    waits.sort_by_key(|item| item.task);
    assert!(
        matches!(&waits[..], [question, review]
            if matches!(&question.kind, InboxKind::Question { body, .. } if body == "which colour?")
            && matches!(&review.kind, InboxKind::Review { result, .. } if result == "did it")),
        "{waits:?}"
    );
}

#[test]
fn work_goes_on_in_an_earlier_store() {
    let dir = tempfile::tempdir().unwrap();
    earlier(dir.path());
    let mut store = Store::open(dir.path()).unwrap();
    store.reply(1, "green", "answer").unwrap();
    store.decide(4, true, "good", "accept").unwrap();
    let claim = store.claim(1, &["program".into()], "start").unwrap();
    store
        .register(claim.id, &claim.ticket.unwrap(), "20")
        .unwrap();
    let state = |id| store.task(id).unwrap().state().to_owned();
    assert_eq!(state(3), "answered");
    assert_eq!(state(5), "closed");
    assert_eq!(state(1), "running");
}

/// Workers and leads that run since before the update write with the earlier
/// program, which knows no table or column added since.
#[test]
fn what_the_earlier_program_writes_still_goes_in() {
    let dir = tempfile::tempdir().unwrap();
    earlier(dir.path());
    let store = Store::open(dir.path()).unwrap();
    let old = Connection::open(dir.path().join("tasks.sqlite3")).unwrap();
    old.execute_batch(
        "INSERT INTO questions(run,body) VALUES(1,'and the size?');
         UPDATE runs SET state='review',result='done',evidence='ran it' WHERE id=9;
         INSERT INTO tasks(root,goal,owner,files,expected) VALUES('/project','new','me','src','checks');",
    )
    .unwrap();
    let state = |id| store.task(id).unwrap().state().to_owned();
    assert_eq!(state(2), "waiting");
    assert_eq!(state(12), "review");
    assert_eq!(state(14), "pending");
}
