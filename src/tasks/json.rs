//! What the task commands print with `--json`. docs/orchestration.md promises
//! these names: a member can be added, and none changes its name or its type.
use super::{process, process::Status};
use serde_json::{Value, json};
use std::path::Path;
use subline_core::{Cancelled, Child, InboxItem, InboxKind, Message, Objective, Run, Stall, Task};

fn stall(s: &Stall) -> Value {
    json!({
        "kind": s.kind, "reason": s.reason, "raised_ms": s.raised_ms,
        "resets_ms": s.resets_ms, "untrusted_screen": s.screen,
    })
}

fn message(m: &Message) -> Value {
    json!({
        "message": m.id, "text": m.body, "sent_ms": m.sent_ms,
        "typed": m.typed, "read": m.read,
    })
}

/// None until a run reported.
fn outcome(run: &Run) -> Option<&'static str> {
    run.result.as_ref()?;
    Some(if run.outcome.failed { "failed" } else { "done" })
}

fn progress(run: &Run) -> Vec<Value> {
    let lines = run.progress.iter();
    lines
        .map(|p| json!({"text": p.body, "at_ms": p.at_ms}))
        .collect()
}

fn summary(t: &Task) -> Value {
    let run = t.runs.first();
    let after = t.dependencies.iter();
    json!({
        "task": t.id, "state": t.state(), "worktree": t.root, "goal": t.goal,
        "owner": t.owner, "files": t.files, "expected": t.expected,
        "after": after.map(|d| json!({"task": d.id, "state": d.state})).collect::<Vec<_>>(),
        "follow_up": t.follow_up, "parent_run": t.parent_run, "objective": t.objective,
        "run": run.map(|r| r.id),
        "outcome": run.and_then(outcome),
        "progress": run.and_then(|r| progress(r).pop()),
    })
}

pub(crate) fn tasks(tasks: &[Task]) -> Value {
    json!({"tasks": tasks.iter().map(summary).collect::<Vec<_>>()})
}

pub(crate) fn task(t: &Task, dir: &Path) -> Value {
    let mut value = summary(t);
    let cancelled = |c: &Cancelled| json!({"reason": c.reason, "at_ms": c.at_ms});
    value["cancelled"] = json!(t.cancelled.as_ref().map(cancelled));
    value["runs"] = t.runs.iter().map(|r| run(r, dir)).collect();
    value
}

fn run(r: &Run, dir: &Path) -> Value {
    let process = match r.observation_key.as_deref() {
        Some(key) => process::status(dir, key),
        None => Status::Unknown,
    };
    let questions = r.questions.iter().map(|q| {
        json!({
            "question": q.id, "text": q.body, "answer": q.answer,
            "delivered": q.delivered, "acknowledged": q.acknowledged,
        })
    });
    json!({
        "run": r.id, "state": r.state, "session": r.session,
        "process": match process {
            Status::Observing => "supervised",
            Status::Exited => "ended",
            Status::Unknown => "unknown",
        },
        "outcome": outcome(r), "result": r.result, "evidence": r.evidence,
        "changed_files": r.outcome.files, "report_file": r.outcome.file,
        "preview": r.preview, "live_tab": r.tab.is_some(), "decision": r.decision,
        "questions": questions.collect::<Vec<_>>(),
        "instructions": r.messages.iter().map(message).collect::<Vec<_>>(),
        "progress": progress(r),
        "stall": r.stall.as_ref().map(stall),
        "delegated": r.children,
    })
}

pub(crate) fn inbox(items: &[InboxItem]) -> Value {
    json!({"items": items.iter().map(item).collect::<Vec<_>>()})
}

fn item(item: &InboxItem) -> Value {
    let (kind, more) = match &item.kind {
        InboxKind::Question { id, body } => ("question", json!({"question": id, "text": body})),
        InboxKind::Review {
            result,
            evidence,
            preview,
            tab,
            outcome,
        } => (
            "review",
            json!({
                "outcome": if outcome.failed { "failed" } else { "done" },
                "result": result, "evidence": evidence,
                "changed_files": outcome.files, "report_file": outcome.file,
                "preview": preview, "live_tab": tab.is_some(),
            }),
        ),
        InboxKind::Undelivered {
            id,
            body,
            answer,
            delivered,
        } => (
            "undelivered",
            json!({"question": id, "text": body, "answer": answer, "delivered": delivered}),
        ),
        InboxKind::Unread(m) => ("unread", message(m)),
        InboxKind::Approval(a) => (
            "permission",
            json!({"approval": a.id, "text": a.summary, "raised_ms": a.raised_ms}),
        ),
        InboxKind::Notice(n) => (
            "message",
            json!({"notice": n.id, "text": n.body, "sent_ms": n.sent_ms}),
        ),
        InboxKind::Stalled(s) if s.limit() => (
            "limit",
            json!({"resets_ms": s.resets_ms, "raised_ms": s.raised_ms}),
        ),
        InboxKind::Stalled(s) => ("stalled", json!({"stall": stall(s)})),
    };
    let mut value = json!({
        "kind": kind, "task": item.task, "run": item.run, "worktree": item.root,
        "owner": item.owner, "goal": item.goal,
    });
    for (name, more) in more.as_object().into_iter().flatten() {
        value[name] = more.clone();
    }
    value
}

pub(crate) fn objectives(all: &[Objective]) -> Value {
    let rows = all
        .iter()
        .map(|o| json!({"objective": o.id, "title": o.title, "open": o.open(), "tasks": o.tasks}));
    json!({"objectives": rows.collect::<Vec<_>>()})
}

pub(crate) fn children(remaining: u32, children: &[Child]) -> Value {
    let rows = children.iter().map(|c| {
        json!({
            "task": c.task, "run": c.run, "state": c.state, "goal": c.goal,
            "result": c.result, "evidence": c.evidence,
        })
    });
    json!({"remaining": remaining, "children": rows.collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delegated_task_has_the_promised_members() {
        let child = Child {
            task: 2,
            run: 3,
            goal: "part".into(),
            state: "closed".into(),
            result: Some("done".into()),
            evidence: None,
        };
        let promised = json!([{
            "task": 2, "run": 3, "state": "closed", "goal": "part",
            "result": "done", "evidence": null,
        }]);
        assert_eq!(children(1, &[child])["children"], promised);
    }
}
