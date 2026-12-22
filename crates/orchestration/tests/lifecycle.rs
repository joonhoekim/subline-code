use std::{
    path::Path,
    sync::{Arc, Barrier},
    thread,
};
use subline_core::{Assignment, InboxItem, InboxKind, Outcome, Store, Worker, validate_preview};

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
    let reviewer = Worker {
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
    let worker = Worker {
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
            id: db.ask(&worker, body, body).unwrap(),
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
            preview: None,
            tab: None,
            outcome: Outcome::default(),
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
    let worker = Worker {
        run: id,
        session: "1",
        token: &token,
    };
    let [pending, delivered, confirmed] = ["A?", "B?", "C?"].map(|body| {
        let q = db.ask(&worker, body, body).unwrap();
        db.reply(q, "yes", body).unwrap();
        q
    });
    db.delivered(&worker, delivered).unwrap();
    db.delivered(&worker, confirmed).unwrap();
    db.ack(&worker, confirmed, "ack").unwrap();
    assert!(db.inbox(None).unwrap().is_empty());
    db.ask(&worker, "Unanswered?", "last").unwrap();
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
fn two_workers_on_one_checkout_cannot_read_or_ack_each_others_questions() {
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
    let worker = Worker {
        run: run1,
        token: &secret,
        session: "1",
    };
    let second = Worker {
        run: run2,
        token: &other_secret,
        session: "2",
    };
    let wrong = Worker {
        run: run1,
        token: &other_secret,
        session: "1",
    };
    assert!(db.context(&wrong).is_err());
    assert!(
        db.context(&Worker {
            session: "2",
            ..worker
        })
        .is_err()
    );
    let q = db.ask(&worker, "which?", "q").unwrap();
    assert_eq!(q, db.ask(&worker, "which?", "q").unwrap());
    assert!(db.ask(&worker, "different", "q").is_err());
    assert!(db.receive(&second, q).is_err());
    assert!(db.receive(&worker, q).unwrap().is_none());
    assert_eq!(db.list(&root).unwrap()[0].id, task);
    drop(db);
    let mut db = Store::open(&dir).unwrap();
    db.reply(q, "A", "answer").unwrap();
    db.reply(q, "A", "answer").unwrap();
    assert!(db.reply(q, "B", "answer").is_err());
    assert!(db.reply(q, "A", "new").is_err());
    assert!(db.ack(&worker, q, "ack").is_err());
    assert_eq!(db.receive(&worker, q).unwrap().unwrap(), "A");
    db.delivered(&worker, q).unwrap();
    assert!(db.ack(&second, q, "ack").is_err());
    assert!(db.finish(&worker, "ok", "log", "finish").is_err());
    db.ack(&worker, q, "ack").unwrap();
    db.finish(&worker, "ok", "log", "finish").unwrap();
    assert!(!db.exit(run1, "late exit").unwrap());
    db.finish(&worker, "ok", "log", "finish").unwrap();
    assert!(db.finish(&worker, "new", "log", "finish").is_err());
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
    let old = Worker {
        run: id,
        session: "1",
        token: &token,
    };
    let q = db.ask(&old, "Scope?", "q").unwrap();
    db.reply(q, "UI", "reply").unwrap();
    db.decide(id, false, "handover", "retire").unwrap();
    let (id, token) = run(&mut db, task, "new", "2");
    let next = Worker {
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

#[test]
fn browser_origins_are_canonical_and_local_only_is_opt_in() {
    use subline_core::{browser_origin, tab_origin};
    assert_eq!(
        tab_origin("HTTPS://Preview.Example:443/page?q=1").unwrap(),
        "https://preview.example"
    );
    assert_eq!(
        tab_origin("https://bücher.example/경로").unwrap(),
        "https://xn--bcher-kva.example"
    );
    for url in [
        "https://localhost:3000/",
        "http://127.0.0.1",
        "http://[::1]",
    ] {
        browser_origin(url, true).unwrap();
    }
    for url in [
        "http://localhost.example",
        "https://preview.example:8443",
        "http://127.0.0.10",
    ] {
        assert_eq!(browser_origin(url, false).unwrap(), url);
        assert!(browser_origin(url, true).is_err());
    }
    for url in [
        "file:///test",
        "https://user@example.org",
        "https://@example.org",
        "https://bad..host/",
        "http://host:65536",
    ] {
        assert!(tab_origin(url).is_err());
        assert!(validate_preview(url).is_err());
    }
}

#[test]
fn previews_accept_web_hosts_and_require_valid_links() {
    for url in [
        "http://localhost.",
        "http://localhost.example",
        "http://127.0.0.10",
        "http://[::ffff:127.0.0.1]",
        "https://example.org:5443/path?q=text#item",
        "http://localhost",
        "https://[::1]:65535/a%20b?x=1&y=2#top",
        "http://127.0.0.1:1?view=full",
        "https://localhost#section",
        "http://localhost:8080/@name/a:b?next=/home",
    ] {
        validate_preview(url).unwrap();
    }
    for url in [
        "",
        "localhost:8000",
        "file://localhost/",
        "http:///localhost",
        "http://user:pass@localhost",
        "http://localhost:80@example.org/",
        "http://localhost%2f.example",
        "http://localhost\\@example.org/",
        "http://127.1/",
        "http://2130706433",
        "http://::1",
        "http://[::1]:",
        "http://[::1]:80:90",
        "http://localhost:+80",
        "http://localhost:0",
        "http://localhost:65536",
        "http://localhost/a b",
        "http://localhost/\n",
        "http://localhost/\x7f",
        "http://localhost/é",
        "http://localhost/\\path",
        "http://localhost/%0x",
        "http://localhost/?a=%",
        "http://localhost/#a#b",
    ] {
        assert!(validate_preview(url).is_err(), "{url:?}");
    }
    let prefix = "http://localhost/";
    let limit = format!("{prefix}{}", "a".repeat(2048 - prefix.len()));
    validate_preview(&limit).unwrap();
    assert!(validate_preview(&(limit + "a")).is_err());
}

#[test]
fn a_live_tab_cannot_replay_as_a_link_or_as_another_tab() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("state");
    let mut db = Store::open(&dir)?;
    let task = new_task(&mut db, tmp.path(), "task");
    let (id, token) = run(&mut db, task, "start", "1");
    let worker = Worker {
        run: id,
        session: "1",
        token: &token,
    };
    let url = "https://Preview.Example:443/form?items[]=sensitive#private";
    let instance = subline_core::random_key()?;
    let finish =
        |db: &mut Store, tab| db.finish_with_tab(&worker, "ready", "passed", url, tab, "done");
    assert!(finish(&mut db, "invalid").is_err());
    let q = db.ask(&worker, "Which view?", "ask")?;
    assert!(finish(&mut db, &instance).is_err());
    assert_eq!(db.task(task)?.runs[0].tab, None);
    db.reply(q, "left", "answer")?;
    db.delivered(&worker, q)?;
    db.ack(&worker, q, "ack")?;
    assert_eq!(finish(&mut db, &instance)?, id);
    drop(db);
    let mut db = Store::open(&dir)?;
    assert_eq!(finish(&mut db, &instance)?, id);
    assert!(finish(&mut db, &subline_core::random_key()?).is_err());
    assert!(
        db.finish_with_preview(&worker, "ready", "passed", Some(url), "done")
            .is_err()
    );
    let legacy = rusqlite::Connection::open(dir.join("tasks.sqlite3"))?;
    assert_eq!(
        legacy.query_row("SELECT count(*) FROM run_previews", [], |r| r
            .get::<_, i64>(0))?,
        0
    );
    assert!(matches!(&db.inbox(None)?[0].kind, InboxKind::Review {
        tab: Some(tab), preview: Some(link), ..
    } if *tab == instance && link == "https://preview.example"));
    db.decide(id, false, "revise", "decision")?;
    run(&mut db, task, "retry", "2");
    let history = db.task(task)?.runs;
    assert_eq!(history[0].tab, None);
    assert_eq!(history[1].tab.as_ref(), Some(&instance));
    Ok(())
}

#[test]
fn preview_is_bound_to_the_report_and_its_receipt_across_restarts() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("state");
    let mut db = Store::open(&dir)?;
    let task = new_task(&mut db, tmp.path(), "task");
    let (id, token) = run(&mut db, task, "start", "1");
    let worker = Worker {
        run: id,
        session: "1",
        token: &token,
    };
    let finish =
        |db: &mut Store, url| db.finish_with_preview(&worker, "ready", "passed", Some(url), "done");
    let url = "https://preview.example:4000/test?view=1#ok";
    assert!(finish(&mut db, "https://user@example.org").is_err());
    let sql = rusqlite::Connection::open(dir.join("tasks.sqlite3"))?;
    sql.execute_batch(
        "CREATE TRIGGER reject_preview BEFORE INSERT ON run_previews
         BEGIN SELECT RAISE(ABORT,'failed to save'); END;",
    )?;
    assert!(finish(&mut db, url).is_err());
    assert_eq!(db.task(task)?.state(), "running");
    sql.execute_batch("DROP TRIGGER reject_preview")?;
    assert_eq!(finish(&mut db, url)?, id);
    drop(sql);
    drop(db);

    let mut db = Store::open(&dir)?;
    assert_eq!(finish(&mut db, url)?, id);
    assert!(finish(&mut db, "http://localhost").is_err());
    assert!(db.finish(&worker, "ready", "passed", "done").is_err());
    let reader = Store::reader(&dir)?.unwrap();
    assert_eq!(
        reader.inbox(None)?[0].kind,
        InboxKind::Review {
            result: "ready".into(),
            evidence: "passed".into(),
            preview: Some(url.into()),
            tab: None,
            outcome: Outcome::default(),
        }
    );

    db.decide(id, false, "retry", "reject")?;
    let (next, token) = run(&mut db, task, "retry", "2");
    let replacement = Worker {
        run: next,
        session: "2",
        token: &token,
    };
    db.finish(&replacement, "ready", "passed", "done")?;
    let history = reader.task(task)?;
    assert_eq!(history.runs[1].preview.as_deref(), Some(url));
    assert_eq!(history.runs[0].preview, None);
    let inbox = reader.inbox(None)?;
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].run, next);
    assert!(matches!(
        inbox[0].kind,
        InboxKind::Review { preview: None, .. }
    ));
    Ok(())
}

#[test]
fn legacy_reviews_and_finish_receipts_survive_the_preview_upgrade() -> anyhow::Result<()> {
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::DirBuilderExt;

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("state");
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let legacy = rusqlite::Connection::open(dir.join("tasks.sqlite3"))?;
    legacy.execute_batch(include_str!("../src/schema.sql"))?;
    legacy.execute(
        "INSERT INTO tasks VALUES(1,'/checkout','test','owner','src','tests',NULL)",
        [],
    )?;
    legacy.execute(
        "INSERT INTO runs VALUES(1,1,'review',NULL,'1',?,'ready','passed',NULL)",
        [hex::encode(Sha256::digest("token"))],
    )?;
    legacy.execute("UPDATE tasks SET current_run=1", [])?;
    legacy.execute(
        "INSERT INTO requests VALUES('run:1','done',?,1)",
        [hex::encode(Sha256::digest(
            r#"["finish","ready","passed"]"#,
        ))],
    )?;
    let reader = Store::reader(&dir)?.unwrap();
    assert_eq!(reader.task(1)?.runs[0].preview, None);
    let inbox = reader.inbox(None)?;
    assert!(matches!(
        inbox[0].kind,
        InboxKind::Review { preview: None, .. }
    ));
    assert!(!legacy.table_exists(None, "run_previews")?);

    let mut db = Store::open(&dir)?;
    let worker = Worker {
        run: 1,
        session: "1",
        token: "token",
    };
    assert_eq!(db.finish(&worker, "ready", "passed", "done")?, 1);
    assert_eq!(reader.inbox(None)?, inbox);
    assert_eq!(
        legacy.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
        1
    );
    Ok(())
}

#[test]
fn a_command_waits_for_a_writer_that_a_view_does_not() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let mut db = Store::open(&dir).unwrap();
    let id = new_task(&mut db, &dir, "new");
    drop(db);
    let writer = rusqlite::Connection::open(dir.join("tasks.sqlite3")).unwrap();
    writer
        .execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN IMMEDIATE; COMMIT; BEGIN EXCLUSIVE")
        .unwrap();
    let view = || Store::reader(&dir).unwrap().unwrap().task(id);
    assert!(view().is_err());
    thread::scope(|scope| {
        let command = scope.spawn(|| {
            let db = Store::patient_reader(&dir).unwrap().unwrap();
            db.task(id).map(|t| t.id)
        });
        // The view gives up at least once while the command waits.
        assert!(view().is_err());
        drop(writer);
        assert_eq!(command.join().unwrap().unwrap(), id);
    });
}

#[test]
fn marking_instructions_as_read_waits_for_another_command_that_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("state");
    let mut db = Store::open(&dir).unwrap();
    let task = new_task(&mut db, tmp.path(), "told");
    let (id, token) = run(&mut db, task, "start", "1");
    db.tell(id, "Check small windows", "tell").unwrap();
    let writer = rusqlite::Connection::open(dir.join("tasks.sqlite3")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let worker = Worker {
        run: id,
        session: "1",
        token: &token,
    };
    thread::scope(|s| {
        let read = s.spawn(|| {
            let messages = db.unread(&worker)?;
            db.read(&worker, &messages)?;
            db.unread(&worker)
        });
        thread::sleep(std::time::Duration::from_millis(300));
        writer.execute_batch("COMMIT").unwrap();
        assert_eq!(read.join().unwrap().unwrap(), []);
    });
}
