//! `slc task workers`: what every worker is at, those that need the lead first.
use super::{
    Options,
    observe::{self, Doing, Seen, age},
    place, plan,
};
use crate::sessions::clean;
use anyhow::Result;
use serde_json::json;
use std::io::{self, Write};
use subline_core::{Assigned, Scope, Store};

/// Something only the lead can move on, and the command that does.
struct Need {
    kind: String,
    text: String,
    command: String,
}

struct Row {
    run: Assigned,
    seen: Seen,
    needs: Vec<Need>,
}

fn needs(run: &Assigned, now: u64) -> Vec<Need> {
    let mut needs = Vec::new();
    let mut need = |kind: &str, text: String, command: String| {
        needs.push(Need {
            kind: kind.into(),
            text,
            command,
        })
    };
    if run.state == "running"
        && let Some((id, body)) = &run.question
    {
        need(
            "question",
            format!("Q{id}  {}", short(body, 200)),
            format!("slc task reply Q{id} 'ANSWER'"),
        );
    }
    if run.state == "running"
        && let Some((id, summary)) = &run.approval
    {
        need(
            "permission",
            format!("P{id}  {}", clean(summary)),
            format!("slc task approvals P{id}"),
        );
    }
    if let Some((kind, reason)) = &run.stall {
        let text = match kind == subline_core::LIMIT {
            true => super::until_reset(reason, run.resets_ms),
            false => clean(reason),
        };
        need(kind, text, advice(run, kind));
    }
    if let Some(since) = run.unread_since_ms.filter(|_| is_open(run)) {
        let ago = now.saturating_sub(since.max(0) as u64);
        if ago >= subline_core::UNREAD_MS as u64 {
            need(
                "unread",
                format!("has not read your instruction for {}", age(ago)),
                format!("slc task show T{}", run.task),
            );
        }
    }
    if run.state == "review" {
        need(
            "review",
            match run.failed {
                true => "reports that it could not finish".into(),
                false => "sent its report".into(),
            },
            format!("slc task show T{}", run.task),
        );
    }
    needs
}

/// The next command that helps with a stall. Session commands belong to slt.
fn advice(run: &Assigned, kind: &str) -> String {
    let Assigned { run: r, task, .. } = run;
    match &run.session {
        _ if run.state == "stopped" => {
            format!(
                "slc task start T{task} --agent NAME, or slc task stop R{r} 'REASON' to leave it"
            )
        }
        Some(session) if kind == subline_core::LIMIT => {
            format!("slc continue on '#{}'", clean(session))
        }
        Some(session) if kind != "ended" => {
            format!("subline-terminal capture '#{}' -n 40", clean(session))
        }
        _ => format!("slc task stop R{r} 'REASON', then slc task start T{task} --agent NAME"),
    }
}

pub(crate) fn short(text: &str, limit: usize) -> String {
    let text = clean(&text.replace('\n', " "));
    if text.chars().count() <= limit {
        return text;
    }
    let mut cut: String = text.chars().take(limit.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

fn rank(row: &Row) -> u8 {
    if !row.needs.is_empty() {
        return 0;
    }
    match row.run.state.as_str() {
        "starting" | "running" if row.seen.doing == Some(Doing::Busy) => 2,
        "starting" | "running" => 1,
        "stopped" => 3,
        _ => 4,
    }
}

pub(crate) fn run(db: &mut Store, options: Options) -> Result<()> {
    // Before the tail, as the list shows what it finds.
    db.raise_unread(observe::now_ms() as i64)?;
    let tail = db.event_tail()?;
    let (rows, scope) = show(db, options)?;
    // Everything up to the start was in the list, and the stalls it found.
    if let Some(lead) = place::own_lead(db)? {
        db.seen_until(lead, tail, &scope)?;
        for row in &rows {
            if let Some((kind, _)) = &row.run.stall {
                let events = db.stall_events(row.run.run, kind)?;
                db.seen(lead, &events)?;
            }
        }
    }
    Ok(())
}

fn show(db: &mut Store, mut options: Options) -> Result<(Vec<Row>, Scope)> {
    let all = options.flag("--all");
    let finished = options.flag("--finished");
    let as_json = options.flag("--json");
    let within = plan::scope(db, &mut options)?;
    options.done()?;
    // Outside a session there is no tree of one's own to show.
    let own = !all && place::in_session();
    let lead = if own { place::own_lead(db)? } else { None };
    let scope = Scope {
        lead,
        ..within.clone()
    };
    let (seen, now) = if own && lead.is_none() {
        (Vec::new(), observe::now_ms())
    } else {
        observe::pass(db, &scope)?
    };
    let mut rows: Vec<_> = seen
        .into_iter()
        .map(|(run, seen)| {
            let needs = needs(&run, now);
            Row { run, seen, needs }
        })
        .collect();
    rows.sort_by_key(|row| (rank(row), row.run.run));
    let count = |test: fn(&Row) -> bool| rows.iter().filter(|r| test(r)).count();
    let attention = count(|r| !r.needs.is_empty());
    let working = count(|r| r.needs.is_empty() && is_open(&r.run));
    let accepted = count(|r| r.run.state == "closed");
    let stopped = count(|r| r.run.state == "stopped" && r.needs.is_empty());
    let hidden = |r: &Row| !finished && r.needs.is_empty() && !is_open(&r.run);
    let mut out = io::stdout().lock();
    if as_json {
        let workers: Vec<_> = rows
            .iter()
            .filter(|r| !hidden(r))
            .map(|r| to_json(r, now))
            .collect();
        writeln!(
            out,
            "{}",
            json!({
                "scope": if own { "own" } else { "all" },
                "need_attention": attention, "working": working,
                "stopped": stopped, "accepted": accepted, "workers": workers,
            })
        )?;
        out.flush()?;
        return Ok((rows, within));
    }
    write!(
        out,
        "{attention} need attention · {working} working · {stopped} stopped · {accepted} accepted"
    )?;
    let more = rows.iter().any(hidden);
    writeln!(
        out,
        "{}",
        if more { "  (--finished lists all)" } else { "" }
    )?;
    for row in rows.iter().filter(|r| !hidden(r)) {
        print(&mut out, row, now)?;
    }
    if own && rows.is_empty() {
        let others = db.assigned(&Scope {
            lead: None,
            ..scope
        })?;
        let open = others.iter().filter(|r| is_open(r)).count();
        writeln!(
            out,
            "This session started none. {open} unfinished elsewhere (--all lists them)."
        )?;
    }
    out.flush()?;
    Ok((rows, within))
}

fn is_open(run: &Assigned) -> bool {
    matches!(run.state.as_str(), "starting" | "running" | "review")
}

fn event_age(run: &Assigned, now: u64) -> Option<u64> {
    let at = run.last_event.as_ref()?.1?;
    Some(now.saturating_sub(at.max(0) as u64))
}

fn print(out: &mut impl Write, row: &Row, now: u64) -> io::Result<()> {
    let Row { run, seen, needs } = row;
    write!(out, "R{}  T{}  {}", run.run, run.task, run.state)?;
    if is_open(run)
        && let (Some(doing), Some(since)) = (seen.doing, seen.since_ms)
    {
        write!(out, "  {} {}", doing.word(), age(now.saturating_sub(since)))?;
        if let Some(work) = &seen.background {
            write!(out, " while this runs: {work}")?;
        }
    }
    if let Some(session) = &run.session {
        write!(out, "  #{} {}", clean(session), seen.life.word())?;
    }
    if let Some(at) = seen.output_ms {
        write!(out, "  output {} ago", age(now.saturating_sub(at)))?;
    }
    if let Some((kind, _)) = &run.last_event {
        write!(out, "  last {kind}")?;
        if let Some(ms) = event_age(run, now) {
            write!(out, " {} ago", age(ms))?;
        }
    }
    if run.unread > 0 {
        write!(out, "  {} unread", run.unread)?;
    }
    if let Some(parent) = run.parent_run {
        write!(out, "  under R{parent}")?;
    }
    writeln!(out, "  {}: {}", short(&run.owner, 20), short(&run.goal, 60))?;
    if let Some((body, at)) = run.progress.as_ref().filter(|_| is_open(run)) {
        writeln!(out, "    progress  {}", plan::said(body, *at))?;
    }
    for need in needs {
        writeln!(out, "    {}  {}", need.kind, need.text)?;
        writeln!(out, "      {}", need.command)?;
    }
    Ok(())
}

fn to_json(row: &Row, now: u64) -> serde_json::Value {
    let Row { run, seen, needs } = row;
    let seconds = |at: Option<u64>| at.map(|at| now.saturating_sub(at) / 1000);
    json!({
        "run": run.run, "task": run.task, "state": run.state,
        "worktree": run.root, "owner": run.owner, "goal": run.goal,
        "parent_run": run.parent_run, "session": run.session,
        "unread": run.unread,
        "outcome": (run.state == "review").then_some(if run.failed { "failed" } else { "done" }),
        "progress": run.progress.as_ref().map(|(text, at)| json!({"text": text, "at_ms": at})),
        "resets_ms": run.resets_ms,
        "process": seen.life.word(),
        "activity": seen.doing.map(Doing::word),
        "activity_seconds": seconds(seen.since_ms),
        "output_seconds": seconds(seen.output_ms),
        "background": seen.background,
        "last_event": run.last_event.as_ref().map(|(kind, _)| json!({
            "kind": kind, "seconds": event_age(run, now).map(|ms| ms / 1000),
        })),
        "needs": needs.iter().map(|n| json!({
            "kind": n.kind, "text": n.text, "command": n.command,
        })).collect::<Vec<_>>(),
    })
}
