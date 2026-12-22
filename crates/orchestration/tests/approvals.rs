use std::path::Path;
use subline_core::{Assignment, Held, InboxKind, Store};

fn held(request: u64, mark: &str) -> Held {
    Held {
        request,
        mark: mark.into(),
        summary: "Bash: make".into(),
    }
}

fn waiting(db: &Store) -> Vec<i64> {
    let items = db.inbox(None).unwrap();
    let ids = items.into_iter().filter_map(|i| match i.kind {
        InboxKind::Approval(a) => Some(a.id),
        _ => None,
    });
    ids.collect()
}

#[test]
fn a_request_is_told_once_and_another_one_has_to_be_read_again() {
    let temp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&temp.path().join("state")).unwrap();
    let assignment = Assignment {
        root: Path::new("/"),
        goal: "goal",
        owner: "owner",
        files: "files",
        expected: "checks",
    };
    let task = db.create(assignment, "create").unwrap();
    let claim = db.claim(task, &["worker".into()], "run").unwrap();
    let run = claim.id;
    db.hold_approvals(run, &[held(4, "a")]).unwrap();
    assert!(waiting(&db).is_empty(), "it does not run yet");
    db.register(run, &claim.ticket.unwrap(), "session").unwrap();
    for _ in 0..2 {
        db.hold_approvals(run, &[held(4, "a"), held(5, "b")])
            .unwrap();
    }
    assert_eq!(waiting(&db), [1, 2]);
    let events = db.events(0, None).unwrap();
    let told = events.iter().filter_map(|e| e.approval);
    assert_eq!(told.collect::<Vec<_>>(), [1, 2]);
    db.show_approval(1).unwrap();

    // The same number with other contents, as after a restart of the daemon.
    db.hold_approvals(run, &[held(4, "c"), held(5, "b")])
        .unwrap();
    assert_eq!(waiting(&db), [2, 3]);
    assert!(db.approval(1).unwrap().over);
    assert!(!db.approval(3).unwrap().shown);
    // Its hook connected again, so it is the request that was read.
    db.hold_approvals(run, &[held(4, "a")]).unwrap();
    assert_eq!(waiting(&db), [1]);
    assert!(db.approval(1).unwrap().shown);
    db.end_approval(1).unwrap();
    assert!(waiting(&db).is_empty() && db.approval(9).is_err());
}
