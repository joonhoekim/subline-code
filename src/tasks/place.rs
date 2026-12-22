//! Which process a session belongs to. Session numbers start over with a new
//! daemon, so a number is only trusted together with the process behind it.
use crate::ports::Process;
use anyhow::Result;
use std::{
    env,
    ffi::OsStr,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{self, Path, PathBuf},
};
use subline_core::{Place, Scope, Store};
use subline_terminal_proto::{self as wire, SessionInfo, Stream};

pub(crate) fn connect(daemon: &[u8]) -> std::io::Result<Stream> {
    crate::sessions::hello(Stream::connect(Path::new(OsStr::from_bytes(daemon)))?)
}

fn bytes(socket: &Path) -> Result<Vec<u8>> {
    Ok(path::absolute(socket)?.into_os_string().into_vec())
}

/// The daemon this command talks to, as a place names it.
pub(crate) fn local_daemon() -> Result<Vec<u8>> {
    bytes(&wire::paths::local_socket_path())
}

/// A live session of a daemon, with the process it runs now.
pub(crate) fn at(daemon: &[u8], session: &SessionInfo) -> Option<Place> {
    Some(Place {
        daemon: daemon.to_owned(),
        session: session.id.0,
        process: identity(session.pid?)?,
    })
}

/// Tells a process from any other one that had its number.
pub(super) fn identity(pid: u32) -> Option<String> {
    Process::read(pid)?.identity()
}

/// The live session a place names, or None when the process behind it changed.
pub(crate) fn session<'a>(list: &'a [SessionInfo], place: &Place) -> Option<&'a SessionInfo> {
    list.iter().find(|s| {
        s.id.0 == place.session
            && s.ended.is_none()
            && s.pid.is_some_and(|pid| {
                Process::read(pid).and_then(Process::identity).as_deref() == Some(&place.process)
            })
    })
}

/// The agent of the run whose supervisor is there. None once that run reported
/// or was stopped, also while its session goes on.
pub(crate) fn worker_program(state: &Path, place: &Place) -> Result<Option<String>> {
    let Some(db) = Store::reader(state)? else {
        return Ok(None);
    };
    let run = db.assigned(&Scope::default())?.into_iter().find(|run| {
        run.place.as_ref() == Some(place) && matches!(run.state.as_str(), "running" | "starting")
    });
    Ok(run
        .and_then(|run| run.program)
        .filter(|name| subline_terminal_proto::activity::agent(name)))
}

/// The place of the supervisor, which is the program its session started.
pub(super) fn of_supervisor(session: &str) -> Option<Place> {
    Some(Place {
        daemon: bytes(&wire::paths::local_socket_path()).ok()?,
        session: session.parse().ok()?,
        process: Process::read(std::process::id())?.identity()?,
    })
}

/// The session this command runs in, as the daemon lists it.
pub(crate) fn own() -> Option<(Place, SessionInfo)> {
    if wire::remote::host().is_some() {
        return None;
    }
    let id = wire::env::own_session()?;
    let socket: PathBuf = wire::paths::local_socket_path();
    let mut stream = crate::sessions::connect().ok()?;
    let info = crate::sessions::list(&mut stream)
        .ok()?
        .into_iter()
        .find(|s| s.id == id && s.ended.is_none())?;
    let place = Place {
        daemon: bytes(&socket).ok()?,
        session: id.0,
        process: Process::read(info.pid?)?.identity()?,
    };
    Some((place, info))
}

/// The lead of the session this command runs in, if it started any work.
pub(crate) fn own_lead(db: &Store) -> Result<Option<i64>> {
    own().map_or(Ok(None), |(place, _)| db.find_lead(&place))
}

/// Whether this command may decide for a run as its lead. A run started outside
/// a session is led from outside one, and not by any session.
pub(super) fn leads(db: &Store, run: i64) -> Result<bool> {
    let lead = db.lead_of(run)?;
    if !in_session() {
        return Ok(lead.is_none());
    }
    Ok(lead.is_some() && lead == own_lead(db)?)
}

/// Record the session that starts a run as its lead. Without a session the run
/// has no lead and appears in the lists of all runs only.
pub(crate) fn lead(db: &mut Store, run: i64) -> Result<()> {
    if let Some((place, _)) = own() {
        let lead = db.lead(&place)?;
        db.set_lead(run, lead)?;
    }
    Ok(())
}

pub(super) fn in_session() -> bool {
    env::var_os("SUBLINE_TERMINAL_ID").is_some()
}
