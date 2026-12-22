//! The one way by which other parts of slc type a line into a session.
use super::place;
use crate::typing::{self, Interrupted, Typed, Who};
use anyhow::{Result, bail};
use subline_core::Place;
use subline_terminal_proto::SessionInfo;

/// Type one line and Enter for this agent, only while it rests between two
/// turns and nobody uses its session. `claim` runs last before the first key,
/// and its false leaves the session alone. False when nothing went in, so that
/// another try makes sense.
pub(crate) fn type_line(
    to: &Place,
    program: &str,
    line: &str,
    claim: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    let typed = offer(to, Who::Lead(program), line, claim)?;
    Ok(!matches!(typed, Typed::Refused(_)))
}

/// Stop the turn of a worker's agent with its own key, only while it is in one
/// and asks nothing. What comes back says whether it stopped.
pub(crate) fn interrupt(to: &Place, program: &str) -> Result<Interrupted> {
    typing::interrupt(&mut place::connect(&to.daemon)?, to, program)
}

/// The same for one that tells the user why nothing was sent, and also for a
/// worker, whose session belongs to its supervisor.
pub(crate) fn offer(
    to: &Place,
    who: Who<'_>,
    line: &str,
    claim: impl FnOnce() -> Result<bool>,
) -> Result<Typed> {
    let mut stream = place::connect(&to.daemon)?;
    typing::line(&mut stream, to, who, line, claim)
}

/// Type one line and Enter for the agent of a session on behalf of the user,
/// also while it works. Only with the agent in front, and not while it asks
/// something. The error says why nothing was sent.
pub(crate) fn tell_agent(to: &Place, line: &str) -> Result<()> {
    let mut stream = place::connect(&to.daemon)?;
    match typing::line(&mut stream, to, Who::User, line, || Ok(true))? {
        Typed::Sent => Ok(()),
        Typed::Refused(why) | Typed::Unsent(why) => bail!("{}", why.text()),
    }
}

/// Stop what the agent of a session works on, on behalf of the user, as long as
/// `same` says that it is still that.
pub(crate) fn stop_agent(to: &Place, same: impl Fn(&SessionInfo) -> bool) -> Result<()> {
    let mut stream = place::connect(&to.daemon)?;
    match typing::stop(&mut stream, to, same)? {
        Typed::Sent => Ok(()),
        Typed::Refused(why) | Typed::Unsent(why) => bail!("{}", why.text()),
    }
}
