//! `slc task tell`: an instruction for a running worker, and its way there.
use super::{
    into,
    observe::{self, Observer},
};
use crate::{
    sessions::clean,
    typing::{self, Interrupted, Typed, Who},
};
use anyhow::Result;
use std::io::Write;
use subline_core::{Assigned, Message, Scope, Store, Worker};

/// The instruction itself stays in the store. The worker reads it with a command.
const LINE: &str = "The lead sent an instruction. Read it with the instructions command.";

/// Point a worker to its instructions, once. The reason when that cannot be now.
pub(super) fn point(
    db: &mut Store,
    observer: &mut Observer,
    run: &Assigned,
) -> Result<std::result::Result<(), &'static str>> {
    let Some(place) = &run.place else {
        return Ok(Err("its session is not known yet"));
    };
    let Some((stream, _)) = observer.daemon(&place.daemon) else {
        return Ok(Err("the session daemon does not answer"));
    };
    let program = run.program.as_deref().unwrap_or_default();
    let mut claimed = None;
    let typed = typing::line(stream, place, Who::Worker(program), LINE, || {
        let since = observe::now_ms() as i64;
        let won = db.claim_line(run.run)?;
        claimed = won.then_some(since);
        Ok(won)
    })?;
    Ok(match typed {
        Typed::Sent => Ok(()),
        Typed::Refused(why) => {
            if let Some(since) = claimed {
                db.unclaim_line(run.run, since)?;
            }
            Err(why.text())
        }
        Typed::Unsent(why) => Err(why.text()),
    })
}

/// Stop the turn a worker is in, so that it reads the instruction now.
fn interrupt(assigned: &Assigned) -> Result<Interrupted> {
    let Some(place) = &assigned.place else {
        return Ok(Interrupted::Refused(typing::Why::Gone));
    };
    let program = assigned.program.as_deref().unwrap_or_default();
    into::interrupt(place, program)
}

/// Record an instruction and point the worker to it, after `stop` ended the turn
/// it is in. Without `stop` it goes on and reads the line after it.
pub(crate) fn run(db: &mut Store, run: i64, text: &str, stop: bool, key: &str) -> Result<()> {
    let id = db.tell(run, text, key)?;
    println!("M{id}");
    let runs = db.assigned(&Scope::default())?;
    let Some(assigned) = runs.iter().find(|r| r.run == run) else {
        return Ok(());
    };
    if assigned.unread == 0 {
        eprintln!("R{run} has read it.");
        return Ok(());
    }
    // A repeated command must not stop the turn that follows the instruction.
    if stop && db.untyped()?.contains(&run) {
        match interrupt(assigned) {
            Ok(Interrupted::Stopped) => eprintln!("The turn of R{run} was stopped."),
            Ok(Interrupted::Resting) => eprintln!("R{run} was not in a turn."),
            Ok(Interrupted::Refused(why)) => eprintln!("R{run} was not stopped: {}.", why.text()),
            Ok(Interrupted::Unproven) => eprintln!(
                "The key to stop was sent, and nothing shows that R{run} stopped. Look at its session."
            ),
            Err(e) => eprintln!("R{run} was not stopped: {}.", clean(&format!("{e:#}"))),
        }
    }
    // A failure to type leaves the instruction where the worker finds it.
    match point(db, &mut Observer::new(), assigned) {
        Ok(Ok(())) => eprintln!("A line in its session points R{run} to it."),
        Ok(Err(why)) => not_typed(run, why),
        Err(e) => not_typed(run, &clean(&format!("{e:#}"))),
    }
    Ok(())
}

fn not_typed(run: i64, why: &str) {
    eprintln!(
        "Nothing was typed: {why}. R{run} sees the instruction with its next slc command. Check with slc task workers."
    );
}

pub(super) fn lines(message: &Message) -> String {
    let mut text = format!("Instruction M{} from the lead\n", message.id);
    for line in message.body.lines() {
        text.push_str(&format!("  {}\n", clean(line)));
    }
    text
}

/// Write what the worker has not read, then record it as read. Returns how many.
pub(crate) fn deliver(db: &mut Store, worker: &Worker<'_>, out: &mut impl Write) -> Result<usize> {
    let unread = db.unread(worker)?;
    if unread.is_empty() {
        return Ok(0);
    }
    for message in &unread {
        out.write_all(lines(message).as_bytes())?;
    }
    out.flush()?;
    db.read(worker, &unread)?;
    Ok(unread.len())
}

/// A hint after any other command of the worker.
pub(crate) fn remind(db: &Store, worker: &Worker<'_>) {
    if let Ok(unread) = db.unread(worker)
        && !unread.is_empty()
    {
        eprintln!(
            "{} unread from the lead. Read with the instructions command now.",
            unread.len()
        );
    }
}
