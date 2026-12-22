//! The one way by which other parts of slc type a line into a session.
use super::{
    place,
    typing::{self, Typed, Who},
};
use anyhow::Result;
use subline_core::Place;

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
    let mut stream = place::connect(&to.daemon)?;
    let typed = typing::line(&mut stream, to, Who::Lead(program), line, claim)?;
    Ok(!matches!(typed, Typed::Refused(_)))
}
