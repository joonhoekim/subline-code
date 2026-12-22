//! End one process or one session that the user chose and confirmed. What runs
//! under the same number by then is left alone.
use crate::{
    ports::{self, Process},
    sessions::{self, clean},
};
use std::{
    io, thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Act, Request, SessionId};

/// The daemon kills what ignores its hangup after one second.
const WITHIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 4 });
const EVERY: Duration = Duration::from_millis(40);

fn text(e: io::Error) -> String {
    clean(&e.to_string())
}

fn gone(ended: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if ended() {
            return true;
        }
        if start.elapsed() >= WITHIN {
            return false;
        }
        thread::sleep(EVERY);
    }
}

/// End session `id` while `root` is its program.
pub fn session(id: u64, name: &str, root: Process) -> Result<String, String> {
    let mut socket = sessions::connect().map_err(text)?;
    let list = sessions::list(&mut socket).map_err(text)?;
    if ports::roots(&socket, &list).get(&id) != Some(&root) {
        return Err(format!("{name} had ended or runs another program now"));
    }
    wire::write(&mut socket, &Request::numbered(SessionId(id), Act::Kill)).map_err(text)?;
    match gone(|| !root.alive()) {
        true => Ok(format!("Ended {name}")),
        false => Err(format!("{name} is still running")),
    }
}

/// Ask a process to end, or take it away with `force`.
pub fn process(process: Process, name: &str, force: bool) -> Result<String, String> {
    let label = format!("{name} ({})", process.pid());
    let signal = if force {
        nix::libc::SIGKILL
    } else {
        nix::libc::SIGTERM
    };
    match kill(process, signal) {
        Ok(true) => {}
        Ok(false) => return Err(format!("{label} had ended")),
        Err(e) => return Err(format!("Cannot end {label} · {}", text(e))),
    }
    match gone(|| !process.alive()) {
        true => Ok(format!("Ended {label}")),
        false => Err(format!("{label} is still running")),
    }
}

/// False when the process is gone.
#[cfg(target_os = "linux")]
fn kill(process: Process, signal: i32) -> io::Result<bool> {
    use nix::libc;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    // Safety: the call takes numbers only and returns a new descriptor.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, process.pid(), 0) };
    if fd < 0 {
        return missing(io::Error::last_os_error());
    }
    // Safety: the descriptor is new and has no other owner.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    // The descriptor stays with the process it was opened for, so the number
    // cannot change hands between this look and the signal.
    if !process.alive() {
        return Ok(false);
    }
    let none = std::ptr::null::<libc::siginfo_t>();
    // Safety: a null siginfo is allowed and means a plain signal.
    let sent =
        unsafe { libc::syscall(libc::SYS_pidfd_send_signal, fd.as_raw_fd(), signal, none, 0) };
    if sent < 0 {
        return missing(io::Error::last_os_error());
    }
    Ok(true)
}

#[cfg(not(target_os = "linux"))]
fn kill(process: Process, signal: i32) -> io::Result<bool> {
    if !process.alive() {
        return Ok(false);
    }
    // Safety: the call takes numbers only.
    if unsafe { nix::libc::kill(process.pid() as i32, signal) } != 0 {
        return missing(io::Error::last_os_error());
    }
    Ok(true)
}

fn missing(e: io::Error) -> io::Result<bool> {
    match e.raw_os_error() {
        Some(nix::libc::ESRCH) => Ok(false),
        _ => Err(e),
    }
}
