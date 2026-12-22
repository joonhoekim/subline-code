//! The command's end: find the window and ask it.
use super::{Answer, Ask, Caller, Window, receive, same_user, send, server::sockets};
use crate::sessions::clean;
use anyhow::{Result, bail};
use std::{ffi::OsString, io, os::unix::net::UnixStream, path::Path, thread, time::Duration};
use subline_terminal_proto as wire;

/// Longer than the window takes to scan a large repository.
const ANSWER: Duration = Duration::from_secs(60);
/// A window describes itself without reading anything. This is longer than it
/// takes one with an editor open to say that it is busy.
const DESCRIPTION: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Found {
    pub windows: Vec<Window>,
    /// Windows that listen and did not answer, by number.
    pub busy: Vec<u32>,
}

fn ask_at(socket: &Path, ask: &Ask, patience: Duration) -> io::Result<Answer> {
    let mut stream = UnixStream::connect(socket)?;
    if !same_user(&stream) {
        return Err(io::Error::other("The window belongs to another user"));
    }
    stream.set_read_timeout(Some(patience))?;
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
    let sockets = sockets(dir);
    // A stopped process accepts and stays silent, so wait for all at once.
    let answers: Vec<_> = thread::scope(|scope| {
        let threads: Vec<_> = (sockets.iter())
            .map(|(socket, _)| scope.spawn(|| ask_at(socket, ask, DESCRIPTION)))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let mut found = Found::default();
    for ((_, id), answer) in sockets.into_iter().zip(answers) {
        match answer {
            Ok(Answer::Window(window)) if window.state == state => found.windows.push(window),
            Ok(Answer::Window(_)) => {}
            // It was killed earlier or is closing now.
            Err(e) if closed(&e) => {}
            _ => found.busy.push(id),
        }
    }
    Ok(found)
}

/// Whether no window is at the other end, or no longer.
fn closed(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        ConnectionRefused | NotFound | UnexpectedEof | ConnectionReset | BrokenPipe
    )
}

pub fn ask(window: u32, ask: &Ask) -> Result<String> {
    ask_in(&super::directory()?, window, ask)
}

pub(super) fn ask_in(dir: &Path, window: u32, ask: &Ask) -> Result<String> {
    let socket = dir.join(format!("{window}.sock"));
    match ask_at(&socket, ask, ANSWER) {
        Ok(Answer::Shown(text)) => Ok(text),
        Ok(Answer::Refused(reason)) => bail!("{}", clean(&reason)),
        Err(e) if closed(&e) => bail!("Window {window} closed before it answered"),
        Err(e)
            if !matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Err(e.into())
        }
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
