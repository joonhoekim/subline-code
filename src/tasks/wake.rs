//! `slc task wake`: a line typed into the lead's session when its workers need it.
//!
//! Nothing in slc runs all the time. While waking is on, a small helper runs for
//! the lead. The commands of its workers start it when it is missing, and it ends
//! by itself once no run is left to watch.
use super::{Options, id, observe, place};
use crate::{
    sessions::clean,
    typing::{self, Typed, Who},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{File, TryLockError},
    io,
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use subline_core::{Scope, Store};

/// It names the command to run and holds nothing a worker wrote.
const LINE: &str = "Workers need attention. Run: slc task inbox";

/// Reports that come together get one line.
const SETTLE_MS: i64 = 2_000;
const SETTLE_AT_MOST_MS: i64 = 10_000;
const TICK: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_secs(5);
/// Without any change for this long, the helper looks this much less often.
const CALM: Duration = Duration::from_secs(600);
const SLOWER: u32 = 6;

pub(crate) fn run(db: &mut Store, dir: &Path, word: &str, mut options: Options) -> Result<()> {
    let take = options.take("--take")?;
    options.done()?;
    ensure!(
        take.is_none() || word == "on",
        "--take belongs to slc task wake on"
    );
    let (place, info) = place::own()
        .context("run this in the lead's own subline-terminal session, with its daemon running")?;
    match word {
        "on" => {
            let program = info
                .program
                .as_deref()
                .filter(|p| !matches!(p.rsplit('/').next(), Some("slc" | "subline-code")));
            let program = program.context(
                "no agent is in front in this session. Let the agent run this command itself",
            )?;
            ensure!(
                observe::hooked(&info),
                "{} does not report what it does, so a permission prompt would look like rest. Set up its slt hook first (subline-terminal hook claude --check)",
                clean(program)
            );
            let taken = take
                .iter()
                .flat_map(|ids| ids.split(','))
                .map(|run| {
                    let run = id(run.trim(), 'R')?;
                    db.task_for_run(run)?;
                    Ok(run)
                })
                .collect::<Result<Vec<_>>>()?;
            let lead = db.lead(&place)?;
            for run in taken {
                db.set_lead(run, lead)?;
            }
            db.set_waking(lead, Some(program), None)?;
            let started = start(db, dir, lead)?;
            print(db, dir, lead, started)
        }
        "off" => {
            if let Some(lead) = db.find_lead(&place)? {
                db.set_waking(lead, None, None)?;
            }
            println!("off");
            Ok(())
        }
        "status" => match db.find_lead(&place)? {
            Some(lead) => print(db, dir, lead, false),
            None => {
                println!("off  This session leads no runs.");
                Ok(())
            }
        },
        _ => bail!("expected on, off or status"),
    }
}

fn print(db: &Store, dir: &Path, lead: i64, started: bool) -> Result<()> {
    let state = db.waking(lead)?;
    let pending = db.pending(lead)?.len();
    let on = state.program.is_some();
    print!(
        "{}  session #{}",
        if on { "on" } else { "off" },
        state.place.session
    );
    if let Some(program) = &state.program {
        print!(" {}", clean(program));
    }
    println!("  {} running  {pending} unread events", state.open_runs);
    if on {
        let helper = if started || lock(dir, lead)?.is_none() {
            "watching"
        } else if state.open_runs == 0 {
            "not running, no worker is at work"
        } else {
            "not running, the next report starts it"
        };
        println!("helper  {helper}");
    }
    if let Some(at) = state.woken_ms {
        let ago = observe::now_ms().saturating_sub(at.max(0) as u64);
        println!("last woken  {} ago", observe::age(ago));
    }
    if let Some(note) = &state.note {
        println!("note  {}", clean(note));
    }
    Ok(())
}

/// The helper of a lead holds this lock. None while it runs.
fn lock(dir: &Path, lead: i64) -> Result<Option<File>> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(dir.join(format!("wake-{lead}.lock")))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

/// The lock for a helper that starts. Others only look at it for an instant, so
/// one that stays taken belongs to a helper.
fn take_over(dir: &Path, lead: i64) -> Result<Option<File>> {
    for _ in 0..20 {
        if let Some(held) = lock(dir, lead)? {
            return Ok(Some(held));
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(None)
}

fn needed(db: &Store, lead: i64) -> Result<bool> {
    let state = db.waking(lead)?;
    Ok(state.program.is_some() && (state.open_runs > 0 || !db.pending(lead)?.is_empty()))
}

/// Make sure someone watches over the lead of this run. Reports are recorded
/// either way, so a failure here must not fail the caller.
pub(crate) fn kick(db: &Store, dir: &Path, run: i64) {
    if let Ok(Some(lead)) = db.lead_to_wake(run) {
        let _ = start(db, dir, lead);
    }
}

/// Whether it started a helper.
fn start(db: &Store, dir: &Path, lead: i64) -> Result<bool> {
    if !needed(db, lead)? || lock(dir, lead)?.is_none() {
        return Ok(false);
    }
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["__wake", &lead.to_string()])
        .env("SUBLINE_CODE_STATE_DIR", std::path::absolute(dir)?)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // A worker may start it. It acts for the lead.
    for name in ["RUN", "TOKEN", "TICKET", "TASK", "BIN", "PARENT"] {
        command.env_remove(format!("SUBLINE_CODE_{name}"));
    }
    detach(&mut command);
    command.spawn()?.wait()?;
    Ok(true)
}

/// Make a helper that outlives the session it is started from.
pub(crate) fn detach(command: &mut Command) {
    // SAFETY: setsid, fork and _exit are async-signal-safe. The helper leaves the
    // session that is about to end, and the process tree of a worker that starts
    // it, which `stop --end` ends and reports on.
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            match nix::libc::fork() {
                -1 => Err(io::Error::last_os_error()),
                0 => Ok(()),
                _ => nix::libc::_exit(0),
            }
        });
    }
}

/// The helper itself.
pub(crate) fn serve(dir: &Path, lead: i64) -> Result<()> {
    let mut db = Store::open(dir)?;
    // A report that came while the helper was ending found the lock taken.
    while needed(&db, lead)? {
        let Some(held) = take_over(dir, lead)? else {
            return Ok(());
        };
        let done = watch(&mut db, lead);
        drop(held);
        done?;
    }
    Ok(())
}

fn watch(db: &mut Store, lead: i64) -> Result<()> {
    let scope = Scope {
        lead: Some(lead),
        ..Scope::default()
    };
    let mut looked: Option<Instant> = None;
    let mut tail = db.event_tail()?;
    let mut changed = Instant::now();
    // The rest in which a line did not go through. Another one would not either.
    let mut deaf = None;
    while needed(db, lead)? {
        let now = db.event_tail()?;
        if now != tail {
            (tail, changed) = (now, Instant::now());
        }
        let slow = if changed.elapsed() >= CALM { SLOWER } else { 1 };
        if looked.is_none_or(|at| at.elapsed() >= LOOK * slow) {
            observe::pass(db, &scope)?;
            looked = Some(Instant::now());
        }
        let state = db.waking(lead)?;
        if crate::ports::Process::runs(&state.place.process) == Some(false) {
            db.set_waking(
                lead,
                None,
                Some("turned off, the session of this lead ended"),
            )?;
            return Ok(());
        }
        if settled(&db.pending(lead)?, observe::now_ms() as i64)
            && let Some(program) = &state.program
        {
            attempt(db, lead, &state.place, program, &mut deaf)?;
        }
        thread::sleep(TICK * slow);
    }
    Ok(())
}

fn settled(pending: &[(i64, i64)], now: i64) -> bool {
    let (Some(first), Some(last)) = (pending.first(), pending.last()) else {
        return false;
    };
    now - last.1 >= SETTLE_MS || now - first.1 >= SETTLE_AT_MOST_MS
}

fn attempt(
    db: &mut Store,
    lead: i64,
    place: &subline_core::Place,
    program: &str,
    deaf: &mut Option<u64>,
) -> Result<()> {
    // A daemon that restarts is back in a moment.
    let Ok(mut stream) = place::connect(&place.daemon) else {
        return db.wake_note(lead, "the session daemon does not answer");
    };
    let Ok(list) = crate::sessions::list(&mut stream) else {
        return Ok(());
    };
    let rest = place::session(&list, place).and_then(|s| Some(s.told.as_ref()?.changed_ms));
    if rest.is_some() && rest == *deaf {
        return Ok(());
    }
    let mut earlier = None;
    let typed = typing::line(&mut stream, place, Who::Lead(program), LINE, || {
        earlier = db.claim_wake(lead)?;
        Ok(earlier.is_some())
    });
    match (typed, earlier) {
        (Ok(Typed::Sent), _) => Ok(()),
        (Ok(Typed::Refused(why)), claimed) => {
            if let Some(seq) = claimed {
                db.unclaim_wake(lead, seq)?;
            }
            db.wake_note(lead, why.text())
        }
        (Ok(Typed::Unsent(why)), claimed) => {
            *deaf = rest;
            if let Some(seq) = claimed {
                db.unclaim_wake(lead, seq)?;
            }
            db.wake_note(lead, why.text())
        }
        // Lost on the way. Whether the line arrived is unknown, so it stays claimed.
        (Err(e), _) => db.wake_note(lead, &clean(&format!("{e:#}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glance_at_the_lock_does_not_turn_a_new_helper_away() {
        let dir = tempfile::tempdir().unwrap();
        let glance = lock(dir.path(), 1).unwrap().unwrap();
        thread::scope(|s| {
            let helper = s.spawn(|| take_over(dir.path(), 1).unwrap().is_some());
            thread::sleep(Duration::from_millis(60));
            drop(glance);
            assert!(helper.join().unwrap());
        });
        let _helper = lock(dir.path(), 1).unwrap().unwrap();
        assert!(
            take_over(dir.path(), 1).unwrap().is_none(),
            "one for each lead"
        );
    }

    #[test]
    fn events_that_come_together_share_a_line_that_is_not_put_off_forever() {
        assert!(!settled(&[], 0));
        assert!(!settled(&[(1, 5_000)], 6_000));
        assert!(settled(&[(1, 5_000)], 7_000));
        assert!(!settled(&[(1, 5_000), (2, 6_500)], 7_000));
        let stream: Vec<_> = (0..12).map(|n| (n, n * 1_000)).collect();
        assert!(settled(&stream, 11_500));
    }
}
