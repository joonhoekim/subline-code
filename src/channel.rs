//! How a command reaches a running window. Each window listens on a private
//! socket. A command asks once per connection and gets one answer, both in a
//! frame of bounded size that names the version of the messages.
pub mod client;
pub mod server;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

const VERSION: u32 = 1;
const LIMIT: usize = 64 * 1024;
/// A peer that stops in the middle of a message gives its place back.
const STALLED: Duration = Duration::from_secs(2);

// `OsString` keeps the bytes of a path that is not UTF-8.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ask {
    /// Who are you, for a command that runs in `session` and is about `path`?
    Describe {
        session: Option<Caller>,
        path: Option<OsString>,
    },
    Show {
        target: Target,
        focus: bool,
    },
}

/// A session number means something only together with its daemon.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Caller {
    pub id: u64,
    pub daemon: OsString,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    File {
        path: OsString,
        /// From one, as it is written after a path.
        place: Option<(u32, Option<u32>)>,
    },
    Diff {
        path: OsString,
    },
    Worktree {
        path: OsString,
    },
    Artifact {
        project: OsString,
        id: i64,
        title: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Answer {
    Window(Window),
    /// What the window did, in words.
    Shown(String),
    Refused(String),
    /// The event loop did not answer. An editor may have the terminal.
    Busy,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// The number of its process.
    pub id: u32,
    pub layout: Option<String>,
    pub worktree: Option<OsString>,
    /// The session the window runs in.
    pub session: Option<u64>,
    /// Windows with another state directory belong to another setup.
    pub state: OsString,
    /// How near the asking session is, zero for the one with the keyboard.
    pub near: Option<u32>,
    /// Whether the path is in a project of the window.
    pub knows: bool,
}

#[derive(Serialize)]
struct Sent<'a, T> {
    version: u32,
    message: &'a T,
}

#[derive(Deserialize)]
struct Received {
    version: u32,
    message: serde_json::Value,
}

fn send(stream: &mut UnixStream, message: &impl Serialize) -> io::Result<()> {
    let version = VERSION;
    let bytes = serde_json::to_vec(&Sent { version, message })?;
    if bytes.len() > LIMIT {
        return Err(io::Error::other("Message too long"));
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}

fn receive<T: DeserializeOwned>(stream: &mut UnixStream) -> io::Result<T> {
    let mut length = [0; 4];
    stream.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > LIMIT {
        return Err(io::Error::other("Message too long"));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes)?;
    let received: Received = serde_json::from_slice(&bytes)?;
    if received.version != VERSION {
        return Err(io::Error::other(
            "The window and the command are different versions of slc. Restart the window",
        ));
    }
    Ok(serde_json::from_value(received.message)?)
}

/// Whether the process at the other end belongs to this user.
fn same_user(stream: &UnixStream) -> bool {
    // SAFETY: geteuid takes no arguments and only reads the process identity.
    let own = unsafe { nix::libc::geteuid() };
    #[cfg(target_os = "linux")]
    let peer = {
        use nix::sys::socket::{getsockopt, sockopt};
        getsockopt(stream, sockopt::PeerCredentials).map(|c| c.uid())
    };
    #[cfg(not(target_os = "linux"))]
    let peer = {
        use std::os::fd::AsRawFd;
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: the descriptor is open and both results outlive the call.
        let result = unsafe { nix::libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        nix::errno::Errno::result(result).map(|_| uid)
    };
    peer == Ok(own)
}

/// The folder of the sockets, `$XDG_RUNTIME_DIR` or the state directory.
fn directory() -> io::Result<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    Ok(match runtime.filter(|dir| dir.is_absolute()) {
        Some(dir) => dir.join("subline-code"),
        None => state()?.join("run"),
    })
}

fn state() -> io::Result<PathBuf> {
    crate::tasks::state_dir().map_err(io::Error::other)
}
