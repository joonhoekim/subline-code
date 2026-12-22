//! The command's end: find the window and ask it.
use super::{Answer, Ask, Caller, Window, receive, same_user, send, server::sockets};
use crate::sessions::clean;
use anyhow::{Result, bail};
use std::{ffi::OsString, io, os::unix::net::UnixStream, path::Path, time::Duration};
use subline_terminal_proto as wire;

/// Longer than the window takes to scan a large repository.
const ANSWER: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Found {
    pub windows: Vec<Window>,
    /// Windows that listen and did not answer, by number.
    pub busy: Vec<u32>,
}

fn ask_at(socket: &Path, ask: &Ask) -> io::Result<Answer> {
    let mut stream = UnixStream::connect(socket)?;
    if !same_user(&stream) {
        return Err(io::Error::other("The window belongs to another user"));
    }
    stream.set_read_timeout(Some(ANSWER))?;
    stream.set_write_timeout(Some(super::STALLED))?;
    send(&mut stream, ask)?;
    receive(&mut stream)
}

/// The session this command runs in.
fn caller() -> Option<Caller> {
    wire::env::own_session().map(|id| Caller {
        id: id.0,
        daemon: wire::paths::local_socket_path().into(),
    })
}

/// Every window of this user's setup.
pub fn windows(path: Option<&Path>) -> io::Result<Found> {
    let ask = Ask::Describe {
        session: caller(),
        path: path.map(Into::into),
    };
    windows_in(&super::directory()?, &ask, super::state()?.into())
}

pub(super) fn windows_in(dir: &Path, ask: &Ask, state: OsString) -> io::Result<Found> {
    let mut found = Found::default();
    for (socket, id) in sockets(dir) {
        match ask_at(&socket, ask) {
            Ok(Answer::Window(window)) if window.state == state => found.windows.push(window),
            Ok(Answer::Window(_)) => {}
            // A socket left behind by a window that was killed.
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => found.busy.push(id),
        }
    }
    Ok(found)
}

pub fn ask(window: u32, ask: &Ask) -> Result<String> {
    let socket = super::directory()?.join(format!("{window}.sock"));
    match ask_at(&socket, ask)? {
        Answer::Shown(text) => Ok(text),
        Answer::Refused(reason) => bail!("{}", clean(&reason)),
        _ => bail!("{}", busy(&[window])),
    }
}

fn busy(ids: &[u32]) -> String {
    let ids: Vec<_> = ids.iter().map(u32::to_string).collect();
    format!(
        "Window {} does not answer. An editor may be open in it",
        ids.join(", ")
    )
}

impl Window {
    pub fn describe(&self) -> String {
        let layout = self.layout.as_deref().unwrap_or("-");
        let session = self.session.map_or("-".into(), |id| format!("#{id}"));
        let worktree = self.worktree.as_deref().unwrap_or("-".as_ref());
        format!(
            "{}  layout {}  session {session}  {}",
            self.id,
            clean(layout),
            clean(&worktree.to_string_lossy())
        )
    }
}

impl Found {
    /// The window that `name` means, or else the one this command belongs to.
    pub fn choose(&self, name: Option<&str>) -> Result<&Window> {
        if let Some(name) = name {
            let id = name.parse().ok();
            let window = (self.windows.iter())
                .find(|w| w.layout.as_deref() == Some(name))
                .or_else(|| self.windows.iter().find(|w| Some(w.id) == id));
            return match window {
                Some(window) => Ok(window),
                None if id.is_some_and(|id| self.busy.contains(&id)) => {
                    bail!("{}", busy(&self.busy))
                }
                None => bail!("No slc window {}. See slc windows", clean(name)),
            };
        }
        let near = self.windows.iter().filter_map(|w| w.near).min();
        let mut candidates: Vec<_> = match near {
            Some(near) => (self.windows.iter())
                .filter(|w| w.near == Some(near))
                .collect(),
            None => self.windows.iter().collect(),
        };
        if candidates.len() > 1 && candidates.iter().any(|w| w.knows) {
            candidates.retain(|w| w.knows);
        }
        match candidates[..] {
            [window] => Ok(window),
            [] if self.busy.is_empty() => {
                bail!("No slc window is open. Start one with slc")
            }
            [] => bail!("{}", busy(&self.busy)),
            _ => {
                let list: Vec<_> = candidates.iter().map(|w| w.describe()).collect();
                bail!(
                    "Several slc windows are open. Choose one with --window\n  {}",
                    list.join("\n  ")
                )
            }
        }
    }
}
