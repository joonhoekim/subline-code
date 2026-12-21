use std::path::Path;
use subline_core::{Assignment, Store, Worker};

fn work(root: &Path) -> Assignment<'_> {
    Assignment {
        root,
        goal: "check",
        owner: "worker",
        files: "test",
        expected: "log",
    }
}

fn worker(run: i64, token: &str) -> Worker<'_> {
    Worker {
        run,
        token,
        session: "session",
    }
}

fn tree(root: &Path, limit: u32) -> (Store, String) {
    let mut db = Store::open(&root.join("state")).unwrap();
    let t = db.create(work(root), "new").unwrap();
    let run = db
        .claim_with_limit(t, &["agent".into()], Some(limit), "start")
        .unwrap();
    let token = db
        .register(run.id, &run.ticket.unwrap(), "session")
        .unwrap();
    (db, token)
}

#[test]
fn grandchildren_share_the_budget_and_only_the_lead_reviews_reports() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let (mut db, token) = tree(root, 3);
    let a = worker(1, &token);
    let cmd = ["agent".into()];
    assert!(
        db.delegate(&worker(1, "bad"), work(root), &cmd, "bad")
            .is_err()
    );
    assert!(
        db.delegate(&a, work(&root.join("state")), &cmd, "other")
            .is_err()
    );
    let (task, claim) = db.delegate(&a, work(root), &cmd, "child")?;
    let b_token = db.register(claim.id, &claim.ticket.unwrap(), "session")?;
    let b = worker(claim.id, &b_token);
    let (same, replay) = db.delegate(&a, work(root), &cmd, "child")?;
    assert_eq!((same, replay.id, replay.ticket), (task, b.run, None));
    assert!(
        db.delegate(&a, work(root), &["different".into()], "child")
            .is_err()
    );
    let (leaf, claim) = db.delegate(&b, work(root), &cmd, "child")?;
    let c_token = db.register(claim.id, &claim.ticket.unwrap(), "session")?;
    let c = worker(claim.id, &c_token);
    assert_eq!(db.task(leaf)?.parent_run, Some(b.run));
    assert_eq!(db.task(task)?.runs[0].children, [leaf]);
    for caller in [&a, &b, &c] {
        assert_eq!(db.children(caller)?.0, 0);
        assert!(db.delegate(caller, work(root), &cmd, "limit").is_err());
    }
    assert_eq!(db.list(root)?.len(), 3);
    let q = db.ask(&c, "private", "question")?;
    assert_eq!(db.inbox(None)?[0].run, c.run);
    assert!(db.receive(&b, q).is_err());
    db.reply(q, "go", "reply")?;
    db.delivered(&c, q)?;
    db.ack(&c, q, "ack")?;
    db.finish(&c, "leaf report", "log", "done")?;
    assert!(db.children(&b)?.1[0].result.is_none());
    assert!(db.finish(&b, "parent", "log", "done").is_err());
    db.decide(c.run, true, "checked", "review-c")?;
    assert_eq!(db.children(&b)?.1[0].result.as_deref(), Some("leaf report"));
    assert_eq!(db.children(&a)?.1.len(), 1);
    assert!(db.children(&a)?.1[0].result.is_none());
    db.finish(&b, "parent", "log", "done")?;
    db.decide(b.run, true, "checked", "review-b")?;
    db.finish(&a, "complete", "log", "done")?;
    assert!(db.delegate(&a, work(root), &cmd, "late").is_err());
    Ok(())
}

#[test]
fn exit_retires_live_descendants_and_revokes_unused_tickets() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let (mut db, token) = tree(root, 3);
    let a = worker(1, &token);
    let cmd = ["agent".into()];
    let (child, claim) = db.delegate(&a, work(root), &cmd, "child")?;
    let b_token = db.register(claim.id, &claim.ticket.unwrap(), "session")?;
    let b = worker(claim.id, &b_token);
    let (leaf, pending) = db.delegate(&b, work(root), &cmd, "child")?;
    db.ask(&b, "blocked", "q")?;
    assert!(db.exit(a.run, "crashed")?);
    assert!(db.inbox(None)?.is_empty());
    assert!(
        db.register(pending.id, &pending.ticket.unwrap(), "session")
            .is_err()
    );
    assert!(db.children(&b).is_err());
    for id in [child, leaf] {
        assert_eq!(db.task(id)?.state(), "stopped");
        assert!(db.claim(id, &cmd, "restart").is_err());
    }
    let fresh = db.claim_with_limit(1, &cmd, Some(1), "restart")?;
    let token = db.register(fresh.id, &fresh.ticket.unwrap(), "session")?;
    let replacement = worker(fresh.id, &token);
    assert!(db.children(&replacement)?.1.is_empty());
    assert!(db.delegate(&replacement, work(root), &cmd, "no").is_err());
    db.finish(&replacement, "done", "verified", "done")?;
    Ok(())
}

#[test]
fn sibling_workers_cannot_both_spend_the_last_slot() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let (mut db, token) = tree(root, 4);
    let cmd = ["agent".into()];
    let mut siblings = Vec::new();
    for key in ["a", "b"] {
        let (_, claim) = db.delegate(&worker(1, &token), work(root), &cmd, key)?;
        let child_token = db.register(claim.id, &claim.ticket.unwrap(), "session")?;
        siblings.push((claim.id, child_token));
    }
    let gate = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let jobs = siblings
            .iter()
            .map(|(id, token)| {
                scope.spawn(|| {
                    let mut other = Store::open(&root.join("state")).unwrap();
                    gate.wait();
                    other.delegate(&worker(*id, token), work(root), &cmd, "child")
                })
            })
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|v| v.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .find_map(|r| r.as_ref().err())
            .unwrap()
            .to_string()
            .contains("limit reached")
    );
    assert_eq!(db.list(root)?.len(), 4);
    Ok(())
}

#[test]
fn failed_child_can_be_retried_by_the_lead_in_the_same_slot() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let (mut db, token) = tree(root, 2);
    let parent = worker(1, &token);
    let cmd = ["agent".into()];
    let (task, first) = db.delegate(&parent, work(root), &cmd, "child")?;
    assert!(db.reject_launch(first.id, "no service")?);
    assert!(db.finish(&parent, "early", "missing", "finish").is_err());
    assert!(db.claim_with_limit(task, &cmd, Some(20), "retry").is_err());
    let retry = db.claim(task, &cmd, "retry")?;
    let token = db.register(retry.id, &retry.ticket.unwrap(), "session")?;
    let child = worker(retry.id, &token);
    assert_eq!(db.children(&child)?.0, 0);
    assert_eq!(db.children(&parent)?.1[0].run, child.run);
    db.finish(&child, "done", "tested", "finish")?;
    db.decide(parent.run, false, "retire", "stop")?;
    assert_eq!(db.task(task)?.state(), "stopped");
    assert!(db.inbox(None)?.is_empty());
    assert!(db.decide(child.run, true, "late", "accept").is_err());
    Ok(())
}

#[test]
fn default_budget_includes_the_root_and_can_be_raised() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let mut db = Store::open(&root.join("state"))?;
    let task = db.create(work(root), "new")?;
    let cmd = ["agent".into()];
    let run = db.claim(task, &cmd, "start")?;
    let token = db.register(run.id, &run.ticket.unwrap(), "session")?;
    let parent = worker(run.id, &token);
    assert_eq!(db.children(&parent)?.0, 19);
    for i in 1..20 {
        db.delegate(&parent, work(root), &cmd, &format!("part-{i}"))?;
    }
    assert_eq!(db.children(&parent)?.0, 0);
    assert!(db.delegate(&parent, work(root), &cmd, "over").is_err());

    let other = tempfile::tempdir()?;
    let (db, token) = tree(other.path(), 25);
    assert_eq!(db.children(&worker(1, &token))?.0, 24);
    Ok(())
}
