//! `slc task stop --end`: end the sessions of a run and of everything below it.
//! Only a session that still runs the recorded process is ended.
use super::{observe::Observer, place};
use crate::{ports, sessions::clean};
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use subline_core::{Assigned, Store};
use subline_terminal_proto::{self as wire, Act, Request, SessionId, SessionInfo};

/// The daemon kills what ignores its hangup after one second.
const WITHIN: Duration = Duration::from_secs(4);

struct Target {
    run: i64,
    session: SessionId,
    daemon: Vec<u8>,
    identity: String,
    /// The processes below it before it was ended.
    tree: Vec<ports::Process>,
    asked: Result<(), String>,
}

/// Sessions listed below `root` that belong to none of the runs.
fn below<'a>(
    list: &'a [SessionInfo],
    root: SessionId,
    runs: &HashSet<SessionId>,
) -> Vec<&'a SessionInfo> {
    let mut found = Vec::new();
    let mut seen = HashSet::from([root]);
    let mut pending = vec![root];
    while let Some(parent) = pending.pop() {
        for s in list.iter().filter(|s| s.parent == Some(parent)) {
            if s.ended.is_none() && !runs.contains(&s.id) && seen.insert(s.id) {
                pending.push(s.id);
                found.push(s);
            }
        }
    }
    found
}

/// Revoke first, so nothing that still runs can report or start more work.
pub(crate) fn stop(
    db: &mut Store,
    dir: &Path,
    run: i64,
    note: &str,
    key: &str,
    end: bool,
) -> Result<()> {
    if let Err(e) = db.decide(run, false, note, key) {
        // It may have been stopped before, with its session left running.
        let task = db.task_for_run(run)?;
        let stopped = |r: &subline_core::Run| r.id == run && r.state == "stopped";
        ensure!(end && task.runs.iter().any(stopped), e);
    }
    println!("R{run}");
    if end {
        return sessions(db, run);
    }
    if let Ok(task) = db.task_for_run(run)
        && let Some(attempt) = task.runs.iter().find(|r| r.id == run)
    {
        eprintln!("{}", super::process_note(dir, attempt));
    }
    eprintln!(
        "Run and unfinished descendants retired. Their sessions go on. End them with slc task stop R{run} 'REASON' --end, or check them before reassigning."
    );
    Ok(())
}

fn sessions(db: &Store, run: i64) -> Result<()> {
    let mut observer = Observer::new();
    let mut targets: Vec<Target> = Vec::new();
    let mut remaining = Vec::new();
    for r in db.tree(run)? {
        match target(&mut observer, &r) {
            Ok(Some(target)) => targets.push(target),
            Ok(None) => println!("R{}  had ended", r.run),
            Err(why) => remaining.push(format!("R{}  {why}", r.run)),
        }
    }
    // Links below a session disappear with it, so read them first.
    let mut others = BTreeMap::new();
    for t in &targets {
        let runs = targets
            .iter()
            .filter(|o| o.daemon == t.daemon)
            .map(|o| o.session)
            .collect();
        if let Some((_, list)) = observer.daemon(&t.daemon) {
            for s in below(list, t.session, &runs) {
                others.entry((t.daemon.clone(), s.id)).or_insert_with(|| {
                    format!(
                        "session #{} {}  opened below R{}",
                        s.id,
                        clean(&s.name),
                        t.run
                    )
                });
            }
        }
    }
    for t in &mut targets {
        t.asked = match observer.daemon(&t.daemon) {
            Some((stream, _)) => wire::write(stream, &Request::numbered(t.session, Act::Kill))
                .map_err(|e| clean(&e.to_string())),
            None => Err("the session daemon does not answer".into()),
        };
    }
    let start = Instant::now();
    let over = |t: &Target| ports::Process::runs(&t.identity) == Some(false);
    while start.elapsed() < WITHIN
        && !targets
            .iter()
            .all(|t| t.asked.is_err() || (over(t) && t.tree.iter().all(|p| !p.alive())))
    {
        thread::sleep(Duration::from_millis(50));
    }
    for t in &targets {
        match &t.asked {
            Ok(()) if over(t) => println!("R{}  ended session #{}", t.run, t.session),
            Ok(()) => remaining.push(format!("R{}  session #{} did not end", t.run, t.session)),
            Err(e) => remaining.push(format!("R{}  session #{}: {e}", t.run, t.session)),
        }
        for p in t.tree.iter().skip(1).filter(|p| p.alive()) {
            let name = p
                .name()
                .map_or_else(String::new, |n| format!(" {}", clean(&n)));
            remaining.push(format!("process {}{name}  started by R{}", p.pid(), t.run));
        }
    }
    remaining.extend(others.into_values());
    if remaining.is_empty() {
        println!("Nothing else of them is known to run.");
    } else {
        println!("May still run and change files:");
        for line in remaining {
            println!("  {line}");
        }
    }
    Ok(())
}

/// None when the run's process is gone, or why its session is left alone.
fn target(observer: &mut Observer, r: &Assigned) -> std::result::Result<Option<Target>, String> {
    let number = r.session.as_deref().map(clean);
    let Some(place) = &r.place else {
        return Err(match number {
            Some(n) => format!("session #{n} is not proven to be its own, check it yourself"),
            None => "never registered, a late launch is refused".into(),
        });
    };
    match ports::Process::runs(&place.process) {
        Some(false) => return Ok(None),
        Some(true) => {}
        None => return Err(format!("session #{} cannot be checked here", place.session)),
    }
    let (_, list) = observer
        .daemon(&place.daemon)
        .ok_or("its session daemon does not answer")?;
    let session = place::session(list, place).ok_or_else(|| {
        format!(
            "its process runs, but session #{} is another's",
            place.session
        )
    })?;
    Ok(Some(Target {
        run: r.run,
        session: session.id,
        daemon: place.daemon.clone(),
        identity: place.process.clone(),
        tree: session.pid.map(ports::tree).unwrap_or_default(),
        asked: Ok(()),
    }))
}
