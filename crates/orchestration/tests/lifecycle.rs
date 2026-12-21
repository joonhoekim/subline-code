use std::{
    path::Path,
    sync::{Arc, Barrier},
    thread,
};
use subline_core::{Assignment, InboxItem, InboxKind, Member, Store};

fn new_task(db: &mut Store, root: &Path, key: &str) -> i64 {
    db.create(
        Assignment {
            root,
            goal: "Test focus",
            owner: "reviewer",
            files: "src/ui.rs",
            expected: "failing case",
        },
        key,
    )
    .unwrap()
}
fn run(db: &mut Store, task: i64, key: &str, session: &str) -> (i64, String) {
    let claim = db.claim(task, &["program".into()], key).unwrap();
    let ticket = claim.ticket.unwrap();
    let token = db.register(claim.id, &ticket, session).unwrap();
    assert!(db.register(claim.id, &ticket, session).is_err());
    (claim.id, token)
}

#[test]
fn inbox_groups_open_questions_and_reviews_across_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let other = root.join("second checkout");
    std::fs::create_dir(&other).unwrap();
    let dir = root.join("state");
    let mut db = Store::open(&dir).unwrap();
    let reader = Store::reader(&dir).unwrap().unwrap();
    let review = new_task(&mut db, &root, "first");
    let task = new_task(&mut db, &other, "second");
    let (first, secret) = run(&mut db, review, "start", "1");
    let reviewer = Member {
        run: first,
        session: "1",
        token: &secret,
    };
    for body in ["Name?", "Location?"] {
        let q = db.ask(&reviewer, body, body).unwrap();
        db.reply(q, "answer", body).unwrap();
        db.delivered(&reviewer, q).unwrap();
        db.ack(&reviewer, q, &format!("ack-{q}")).unwrap();
    }
    db.finish(&reviewer, "ready", "checks passed", "finish")
        .unwrap();
    let (second, token) = run(&mut db, task, "another", "2");
    let member = Member {
        run: second,
        session: "2",
        token: &token,
    };
    let questions = ["Scope?", "Tests?"].map(|body| InboxItem {
        task,
        run: second,
        root: other.clone(),
        goal: "Test focus".into(),
        owner: "reviewer".into(),
        kind: InboxKind::Question {
            id: db.ask(&member, body, body).unwrap(),
            body: body.into(),
        },
    });
    let report = InboxItem {
        task: review,
        run: first,
        root: root.clone(),
        goal: "Test focus".into(),
        owner: "reviewer".into(),
        kind: InboxKind::Review {
            result: "ready".into(),
            evidence: "checks passed".into(),
        },
    };
    let all = reader.inbox(None).unwrap();
    assert_eq!(all[..2], questions);
    assert_eq!(all[2..], [report]);
    assert!(reader.inbox(Some(&[])).unwrap().is_empty());
    assert_eq!(
        reader.inbox(Some(std::slice::from_ref(&other))).unwrap(),
        questions
    );
    assert_eq!(
        reader.inbox(Some(&[other.clone(), root, other])).unwrap(),
        all
    );
    db.decide(first, true, "verified", "accept").unwrap();
    assert_eq!(reader.inbox(None).unwrap(), questions);
}

#[test]
fn inbox_keeps_only_unacknowledged_replies_until_reassignment() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("state")).unwrap();
    let task = new_task(&mut db, tmp.path(), "task");
    let (id, token) = run(&mut db, task, "start", "1");
    let member = Member {
        run: id,
        session: "1",
        token: &token,
    };
    let [pending, delivered, confirmed] = ["A?", "B?", "C?"].map(|body| {
        let q = db.ask(&member, body, body).unwrap();
        db.reply(q, "yes", body).unwrap();
        q
    });
    db.delivered(&member, delivered).unwrap();
    db.delivered(&member, confirmed).unwrap();
    db.ack(&member, confirmed, "ack").unwrap();
    assert!(db.inbox(None).unwrap().is_empty());
    db.ask(&member, "Unanswered?", "last").unwrap();
    assert!(db.exit(id, "interrupted").unwrap());
    let replies: Vec<_> = db
        .inbox(None)
        .unwrap()
        .into_iter()
        .map(|item| item.kind)
        .collect();
    assert_eq!(
        replies,
        [(pending, "A?", false), (delivered, "B?", true)].map(|(id, body, delivered)| {
            InboxKind::Undelivered {
                id,
                body: body.into(),
                answer: "yes".into(),
                delivered,
            }
        })
    );
    run(&mut db, task, "replacement", "2");
    assert!(db.inbox(None).unwrap().is_empty());
}

#[test]
fn concurrent_claims_and_interrupted_launch_never_issue_a_second_ticket() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("state");
    let mut db = Store::open(&dir).unwrap();
    let task = new_task(&mut db, &root, "task");
    assert_eq!(new_task(&mut db, &root, "task"), task);
    let gate = Arc::new(Barrier::new(2));
    let threads = ["a", "b"].map(|key| {
        let gate = gate.clone();
        let dir = dir.clone();
        thread::spawn(move || {
            let mut db = Store::open(&dir).unwrap();
            gate.wait();
            db.claim(task, &["program".into()], key)
                .ok()
                .map(|claim| (key, claim))
        })
    });
    let mut claims = threads
        .into_iter()
        .filter_map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(claims.len(), 1);
    let (key, claim) = claims.pop().unwrap();
    drop(db);
    let mut db = Store::open(&dir).unwrap();
    assert!(db.claim(task, &["program".into()], key).is_err());
    assert!(db.claim(task, &["program".into()], "different").is_err());
    assert_eq!(db.task(task).unwrap().state(), "starting");
    db.decide(claim.id, false, "no session", "retire").unwrap();
    assert!(
        db.register(claim.id, claim.ticket.as_deref().unwrap(), "a")
            .is_err()
    );
    run(&mut db, task, "replacement", "b");
    assert!(
        db.claim(task, &["program".into()], "replacement")
            .unwrap()
            .ticket
            .is_none()
    );
    assert!(
        db.claim(task, &["different".into()], "replacement")
            .is_err()
    );
}

#[test]
fn two_members_on_one_checkout_cannot_read_or_ack_each_others_questions() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let dir = root.join("state");
    assert!(Store::reader(&dir).unwrap().is_none());
    assert!(!dir.exists());
    let mut db = Store::open(&dir).unwrap();
    let task = new_task(&mut db, &root, "first");
    let other = new_task(&mut db, &root, "second");
    let (run1, secret) = run(&mut db, task, "start", "1");
    let (run2, other_secret) = run(&mut db, other, "start2", "2");
    let member = Member {
        run: run1,
        token: &secret,
        session: "1",
    };
    let second = Member {
        run: run2,
        token: &other_secret,
        session: "2",
    };
    let wrong = Member {
        run: run1,
        token: &other_secret,
        session: "1",
    };
    assert!(db.context(&wrong).is_err());
    assert!(
        db.context(&Member {
            session: "2",
            ..member
        })
        .is_err()
    );
    let q = db.ask(&member, "which?", "q").unwrap();
    assert_eq!(q, db.ask(&member, "which?", "q").unwrap());
    assert!(db.ask(&member, "different", "q").is_err());
    assert!(db.receive(&second, q).is_err());
    assert!(db.receive(&member, q).unwrap().is_none());
    assert_eq!(db.list(&root).unwrap()[0].id, task);
    drop(db);
    let mut db = Store::open(&dir).unwrap();
    db.reply(q, "A", "answer").unwrap();
    db.reply(q, "A", "answer").unwrap();
    assert!(db.reply(q, "B", "answer").is_err());
    assert!(db.reply(q, "A", "new").is_err());
    assert!(db.ack(&member, q, "ack").is_err());
    assert_eq!(db.receive(&member, q).unwrap().unwrap(), "A");
    db.delivered(&member, q).unwrap();
    assert!(db.ack(&second, q, "ack").is_err());
    assert!(db.finish(&member, "ok", "log", "finish").is_err());
    db.ack(&member, q, "ack").unwrap();
    db.finish(&member, "ok", "log", "finish").unwrap();
    assert!(!db.exit(run1, "late exit").unwrap());
    db.finish(&member, "ok", "log", "finish").unwrap();
    assert!(db.finish(&member, "new", "log", "finish").is_err());
    db.decide(run1, true, "reviewed", "accept").unwrap();
    assert!(db.claim(task, &["program".into()], "new start").is_err());
    drop(db);
    let reader = Store::reader(&dir).unwrap().unwrap();
    let restored = reader.task(task).unwrap();
    assert_eq!(restored.state(), "closed");
    assert_eq!(restored.runs[0].questions.len(), 1);
    assert!(restored.runs[0].questions[0].acknowledged);
    assert_eq!(reader.list(&root).unwrap().len(), 2);
}

#[test]
fn replacement_reads_earlier_decisions_and_rejects_late_reports() {
    let tmp = tempfile::tempdir().unwrap();
    let mut db = Store::open(&tmp.path().join("state")).unwrap();
    let task = new_task(&mut db, tmp.path(), "task");
    let (id, token) = run(&mut db, task, "old", "1");
    let old = Member {
        run: id,
        session: "1",
        token: &token,
    };
    let q = db.ask(&old, "Scope?", "q").unwrap();
    db.reply(q, "UI", "reply").unwrap();
    db.decide(id, false, "handover", "retire").unwrap();
    let (id, token) = run(&mut db, task, "new", "2");
    let next = Member {
        run: id,
        session: "2",
        token: &token,
    };
    assert!(db.finish(&old, "invalid", "log", "done").is_err());
    assert!(db.ack(&next, q, "ack").is_err());
    assert!(db.context(&old).is_err());
    let history = db.context(&next).unwrap();
    assert_eq!(history.runs[1].decision.as_deref(), Some("handover"));
    assert_eq!(history.runs[1].questions[0].answer.as_deref(), Some("UI"));
    assert!(db.exit(id, "no report").unwrap());
    assert_eq!(db.task(task).unwrap().state(), "stopped");
}
