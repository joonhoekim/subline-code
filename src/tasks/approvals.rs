//! `slc task approvals`, `approve` and `deny`: the lead decides what its own
//! workers' agents ask permission for.
use super::{
    observe::{Observer, age, now_ms},
    place,
    whose::{Whose, here, whose},
};
use crate::decisions::{body, requests};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::io::{self, Write};
use subline_core::{Approval, Held, Place, Store};
use subline_terminal_proto::{Decision, Pending, Permission};

/// Changes with anything the lead decides on. A daemon does not give a number
/// twice while the sessions live, and a run ends with its session. The time is
/// left out, as a hot restart works it out anew.
fn mark(p: &Pending) -> String {
    let asked = serde_json::to_string(&p.asked).unwrap_or_default();
    subline_core::fingerprint(format!("{}:{asked}", p.id).as_bytes())
}

fn held(p: &Pending) -> Held {
    Held {
        request: p.id,
        mark: mark(p),
        summary: super::short(&requests::summary(&p.asked), 200),
    }
}

/// What the session of a run, or one it started, waits at. None when its
/// daemon does not say.
pub(super) fn look(
    db: &Store,
    observer: &mut Observer,
    run: i64,
    at: &Place,
) -> Option<Vec<Pending>> {
    let (stream, list) = observer.daemon(&at.daemon)?;
    // The list has the numbers, so nothing is asked while nothing waits.
    if list.iter().all(|s| s.permissions.is_empty()) {
        return Some(vec![]);
    }
    let list = list.clone();
    let mut pending = requests::held(stream).ok()?;
    pending.retain(|p| {
        let of = whose(Some(db), &at.daemon, &list, p.asked.session);
        matches!(of, Ok(Whose::Worker(Some(r))) if r == run)
    });
    Some(pending)
}

/// Record them for the lead. True while the run waits at one.
pub(super) fn record(
    db: &mut Store,
    observer: &mut Observer,
    run: i64,
    at: &Place,
) -> Result<bool> {
    let Some(pending) = look(db, observer, run, at) else {
        return Ok(false);
    };
    let held: Vec<_> = pending.iter().map(held).collect();
    db.hold_approvals(run, &held)?;
    Ok(!held.is_empty())
}

/// The request as it is now, and only when this session leads the run.
fn current(db: &Store, a: &Approval) -> Result<(Place, Pending)> {
    ensure!(
        place::leads(db, a.run)?,
        "R{} belongs to another lead. Only the session that leads a run decides for it. See slc task wake on --take",
        a.run
    );
    // A worker can make itself the lead of a run with wake on --take.
    ensure!(
        !matches!(here(Some(db))?, Some(Whose::Worker(_))),
        "this session belongs to a worker. Only its lead decides"
    );
    let over = "the request is over: it was answered on the worker's screen, or its time ran out";
    ensure!(!a.over, "P{}: {over}", a.id);
    let at = db.place_of(a.run)?.context("the run has no session")?;
    let pending = look(db, &mut Observer::new(), a.run, &at)
        .context("the session daemon of the run does not answer")?;
    let now = pending.into_iter().find(|p| p.id == a.request);
    let now = now.with_context(|| format!("P{}: {over}", a.id))?;
    ensure!(
        mark(&now) == a.mark,
        "P{} has changed. Read it again with slc task approvals",
        a.id
    );
    Ok((at, now))
}

/// `slc task approvals [P1]`, after the sessions were looked at.
pub(crate) fn list(db: &mut Store, only: Option<i64>, as_json: bool) -> Result<()> {
    let mut rows = vec![];
    let approvals = match only {
        Some(id) => vec![db.approval(id)?],
        None => db.open_approvals()?,
    };
    for a in approvals {
        if only.is_none() && !place::leads(db, a.run)? {
            continue;
        }
        match current(db, &a) {
            Ok((_, pending)) => rows.push((a, pending)),
            Err(e) if only.is_some() => return Err(e),
            // It ended since the look.
            Err(_) => {}
        }
    }
    let mut out = io::stdout().lock();
    if as_json {
        let rows: Vec<_> = rows.iter().map(|(a, p)| to_json(a, p)).collect();
        writeln!(out, "{}", serde_json::Value::Array(rows))?;
    } else if rows.is_empty() {
        writeln!(out, "No worker of this session waits for a permission.")?;
    } else {
        for (a, p) in &rows {
            write!(out, "{}", shown(a, p, now_ms()))?;
        }
    }
    out.flush()?;
    for (a, _) in rows {
        db.show_approval(a.id)?;
    }
    Ok(())
}

/// All of it, each line marked as the worker's words.
fn shown(a: &Approval, p: &Pending, now: u64) -> String {
    let asked = &p.asked;
    let mut out = format!(
        "P{}  R{}  {} asks to use {}  ({} ago, held for {} more)\n",
        a.id,
        a.run,
        body::visible(&asked.agent),
        body::visible(&asked.tool),
        age(now.saturating_sub(p.since_ms)),
        age(p.until_ms.saturating_sub(now)),
    );
    if asked.questions.is_empty() {
        for line in body::request(asked) {
            out += &format!("  | {line}\n");
        }
        for (i, words) in asked.always.iter().enumerate() {
            out += &format!("  always {}: {}\n", i + 1, body::visible(words));
        }
    }
    for (i, q) in asked.questions.iter().enumerate() {
        let several = if q.several { " (several)" } else { "" };
        out += &format!("  question {}{several}\n", i + 1);
        for line in body::lines(&q.text) {
            out += &format!("  | {line}\n");
        }
        for option in &q.options {
            let detail = body::visible(&option.description.replace('\n', " "));
            out += &format!("  | - {}  {detail}\n", body::visible(&option.label));
        }
    }
    let approve = if asked.questions.is_empty() {
        format!("slc task approve P{}", a.id)
    } else {
        format!("slc task approve P{} --answer 'TEXT'", a.id)
    };
    out + &format!("  {approve}, or slc task deny P{} 'REASON'\n", a.id)
}

fn to_json(a: &Approval, p: &Pending) -> serde_json::Value {
    let asked = &p.asked;
    let input: serde_json::Value =
        serde_json::from_str(&asked.input).unwrap_or_else(|_| json!(asked.input));
    let questions = asked.questions.iter().map(|q| {
        let options = q.options.iter();
        let options: Vec<_> = options
            .map(|o| json!({"label": o.label, "description": o.description}))
            .collect();
        json!({"text": q.text, "options": options, "several": q.several, "other": q.other})
    });
    json!({
        "id": a.id, "run": a.run, "session": asked.session.0, "agent": asked.agent,
        "tool": asked.tool, "untrusted_input": input, "always": asked.always,
        "questions": questions.collect::<Vec<_>>(),
        "since_ms": p.since_ms, "until_ms": p.until_ms,
    })
}

/// What a lead allows with `approve`.
pub(crate) enum Choice {
    Once,
    /// The agent's own lasting choice, counted from one.
    Always(usize),
    /// An answer to each question.
    Answers(Vec<String>),
}

fn decision(asked: &Permission, choice: Choice) -> Result<Decision> {
    let questions = &asked.questions;
    Ok(match choice {
        Choice::Answers(answers) => {
            ensure!(
                !questions.is_empty() && questions.len() == answers.len(),
                "give one --answer for each of its {} questions",
                questions.len()
            );
            // As with subline-terminal answer: a JSON list is several options.
            let several = |text: String| match serde_json::from_str::<Vec<String>>(&text) {
                Ok(list) => list,
                Err(_) => vec![text],
            };
            Decision::Choose(answers.into_iter().map(several).collect())
        }
        _ if !questions.is_empty() => bail!("it asks questions. Answer each with --answer 'TEXT'"),
        Choice::Once => Decision::Allow,
        Choice::Always(n) => {
            ensure!(
                (1..=asked.always.len()).contains(&n),
                "it offers {} lasting choices, see slc task approvals",
                asked.always.len()
            );
            Decision::Always(n as u32 - 1)
        }
    })
}

/// The user can keep answers to agents for themselves.
fn permitted() -> Result<()> {
    let path = subline_terminal_proto::settings::path();
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).context("cannot read the settings of subline-terminal"),
    };
    let settings: toml_edit::DocumentMut = text
        .parse()
        .context("cannot read the settings of subline-terminal")?;
    let answers = settings.get("agents").and_then(|t| t.get("answers"));
    ensure!(
        answers.and_then(|a| a.as_str()) != Some("user"),
        "the user answers these requests themselves (agents.answers in the settings of subline-terminal). Leave it to them"
    );
    Ok(())
}

pub(crate) fn approve(db: &mut Store, id: i64, choice: Choice) -> Result<()> {
    let a = db.approval(id)?;
    let (at, pending) = current(db, &a)?;
    ensure!(
        a.shown,
        "read all of the request first with slc task approvals P{id}"
    );
    let decision = decision(&pending.asked, choice)?;
    answer(db, &a, &at, &pending, decision)
}

pub(crate) fn deny(db: &mut Store, id: i64, reason: &str) -> Result<()> {
    let a = db.approval(id)?;
    let (at, pending) = current(db, &a)?;
    answer(db, &a, &at, &pending, Decision::Deny(reason.into()))
}

fn answer(
    db: &mut Store,
    a: &Approval,
    at: &Place,
    pending: &Pending,
    decision: Decision,
) -> Result<()> {
    permitted()?;
    let mut stream = place::connect(&at.daemon)?;
    // This reads the request once more, right before the answer.
    requests::answer(&mut stream, pending, decision).map_err(anyhow::Error::msg)?;
    db.end_approval(a.id)
}
