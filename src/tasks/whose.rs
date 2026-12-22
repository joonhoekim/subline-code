//! Whose a session is. Requests of a worker's session go to its lead, and only
//! those of sessions the user opened come to the user.
use super::place;
use crate::sessions::{agent_program, worker_name};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use subline_core::{Place, Store};
use subline_terminal_proto::{SessionId, SessionInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    User,
    /// Of a run or something it started. None when only the name says so.
    Worker(Option<i64>),
    /// Started by an agent in another session.
    Agent,
}

/// The session with those that started it, itself first.
fn line(list: &[SessionInfo], id: SessionId) -> Vec<&SessionInfo> {
    let by_id: HashMap<_, _> = list.iter().map(|s| (s.id, s)).collect();
    let mut seen = HashSet::new();
    let mut line = vec![];
    let mut next = Some(id);
    while let Some(id) = next.filter(|id| seen.insert(*id)) {
        let Some(s) = by_id.get(&id) else { break };
        line.push(*s);
        next = s.parent;
    }
    line
}

/// `run` finds the run whose supervisor is the program of a session.
fn judge(
    list: &[SessionInfo],
    id: SessionId,
    mut run: impl FnMut(&SessionInfo) -> Result<Option<i64>>,
) -> Result<Whose> {
    let line = line(list, id);
    for s in &line {
        if let Some(run) = run(s)? {
            return Ok(Whose::Worker(Some(run)));
        }
    }
    if line.iter().any(|s| worker_name(&s.name)) {
        return Ok(Whose::Worker(None));
    }
    let agent = line.iter().skip(1).any(|s| agent_program(s).is_some());
    Ok(if agent { Whose::Agent } else { Whose::User })
}

/// `daemon` is where the sessions of `list` run.
pub(crate) fn whose(
    db: Option<&Store>,
    daemon: &[u8],
    list: &[SessionInfo],
    id: SessionId,
) -> Result<Whose> {
    judge(list, id, |s| {
        let Some(db) = db else { return Ok(None) };
        let Some(process) = s.pid.and_then(place::identity) else {
            return Ok(None);
        };
        db.run_at(&Place {
            daemon: daemon.to_owned(),
            session: s.id.0,
            process,
        })
    })
}

/// Whose session this command runs in, None outside a session.
pub(crate) fn here(db: Option<&Store>) -> Result<Option<Whose>> {
    let Some((place, info)) = place::own() else {
        return Ok(None);
    };
    let mut stream = place::connect(&place.daemon)?;
    let list = crate::sessions::list(&mut stream)?;
    whose(db, &place.daemon, &list, info.id).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_below_a_worker_or_another_agent_is_not_the_users() {
        let session = |id, parent: Option<u64>, name: &str, program: &str| SessionInfo {
            parent: parent.map(SessionId),
            program: Some(program.into()),
            ..SessionInfo::named(SessionId(id), name)
        };
        let list = [
            session(1, None, "lead", "claude"),
            session(2, Some(1), "renamed", "slc"),
            session(3, Some(2), "tests", "claude"),
            session(4, Some(1), "helper", "claude"),
            session(5, None, "shell", "bash"),
            session(6, Some(5), "mine", "claude"),
            session(7, Some(9), "slc-worker-R8", "slc"),
            // Two that name each other must not loop.
            session(8, Some(9), "a", "bash"),
            session(9, Some(8), "b", "bash"),
        ];
        let run = |s: &SessionInfo| Ok((s.id.0 == 2).then_some(4));
        let of = |id| judge(&list, SessionId(id), run).unwrap();
        assert_eq!(of(1), Whose::User);
        assert_eq!(of(2), Whose::Worker(Some(4)));
        assert_eq!(of(3), Whose::Worker(Some(4)));
        assert_eq!(of(4), Whose::Agent);
        assert_eq!(of(6), Whose::User);
        assert_eq!(of(7), Whose::Worker(None));
        assert_eq!(of(8), Whose::User);
    }
}
