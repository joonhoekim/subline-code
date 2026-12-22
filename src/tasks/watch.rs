use super::{Options, observe, plan, stall_lines};
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    io::{self, Write},
    thread,
    time::{Duration, Instant},
};
use subline_core::{
    Store,
    events::{ATTENTION, Event},
};

/// Between two looks at the sessions while waiting.
const LOOK: Duration = Duration::from_secs(2);

pub(crate) fn run(db: &mut Store, mut options: Options) -> Result<()> {
    let after = options.take("--after")?;
    let timeout = Duration::from_secs(
        options
            .take("--timeout")?
            .as_deref()
            .unwrap_or("0")
            .parse()
            .context("expected non-negative seconds for --timeout")?,
    );
    let scope = plan::scope(db, &mut options)?;
    let as_json = options.flag("--json");
    let kinds = options.take("--kinds")?;
    let kinds = match (options.flag("--attention"), kinds) {
        (true, Some(_)) => bail!("choose --attention or --kinds"),
        (true, None) => Some(ATTENTION.iter().map(|k| k.to_string()).collect()),
        (false, kinds) => kinds.as_deref().map(plan::kinds).transpose()?,
    };
    options.done()?;

    let mut tail = db.event_tail()?;
    let after = match after.as_deref() {
        None => 0,
        Some("now") => tail,
        Some(value) => value
            .parse()
            .context("expected a non-negative integer or now for --after")?,
    };
    ensure!(
        after >= 0,
        "expected a non-negative integer or now for --after"
    );
    let start = Instant::now();
    let mut scanned = after;
    // A cursor of now comes before this look, so a stall it finds is in the batch.
    observe::pass(db, &scope)?;
    let mut looked = Instant::now();
    tail = db.event_tail()?;
    let events = loop {
        // Sample before filtering. If nothing matches, only skip sequences
        // already visible at that point, never a concurrent commit.
        if tail > scanned {
            let events = db.events_of(scanned, &scope, kinds.as_deref())?;
            if !events.is_empty() {
                break events;
            }
            scanned = tail;
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            break Vec::new();
        }
        thread::sleep(remaining.min(Duration::from_millis(100)));
        if looked.elapsed() >= LOOK {
            observe::pass(db, &scope)?;
            looked = Instant::now();
        }
        tail = db.event_tail()?;
    };

    let cursor = events.last().map_or(after, |e| e.seq);
    print_batch(&events, cursor, as_json)?;
    super::seen(db, &events.iter().map(|e| e.seq).collect::<Vec<_>>())
}

fn print_batch(events: &[Event], cursor: i64, as_json: bool) -> Result<()> {
    let mut out = io::stdout().lock();
    if as_json {
        let events: Vec<_> = events
            .iter()
            .map(|e| {
                let mut event = json!({
                    "seq": e.seq, "kind": e.kind, "task": e.task,
                    "run": e.run, "question": e.question,
                });
                if let Some(message) = e.message {
                    event["message"] = json!(message);
                }
                if let Some(approval) = e.approval {
                    event["approval"] = json!(approval);
                }
                if let Some(notice) = e.notice {
                    event["notice"] = json!(notice);
                }
                if let Some(limit) = e.stall.as_ref().filter(|s| s.limit()) {
                    event["resets_ms"] = json!(limit.resets_ms);
                } else if let Some(stall) = &e.stall {
                    event["stall"] = json!({
                        "kind": stall.kind, "reason": stall.reason,
                        "resets_ms": stall.resets_ms,
                        "untrusted_screen": stall.screen,
                    });
                }
                event
            })
            .collect();
        let result = json!({"cursor": cursor, "timed_out": events.is_empty(), "events": events});
        writeln!(out, "{result}")?;
    } else {
        for event in events {
            write!(out, "{}  {}  T{}", event.seq, event.kind, event.task)?;
            if let Some(run) = event.run {
                write!(out, "  R{run}")?;
            }
            if let Some(question) = event.question {
                write!(out, "  Q{question}")?;
            }
            if let Some(message) = event.message {
                write!(out, "  M{message}")?;
            }
            if let Some(approval) = event.approval {
                write!(out, "  P{approval}")?;
            }
            if let Some(notice) = event.notice {
                write!(out, "  N{notice}")?;
            }
            writeln!(out)?;
            if let Some(stall) = &event.stall {
                write!(out, "{}", stall_lines(stall))?;
            }
        }
        if events.is_empty() {
            writeln!(out, "timeout")?;
        }
        writeln!(out, "cursor {cursor}")?;
    }
    Ok(out.flush()?)
}
