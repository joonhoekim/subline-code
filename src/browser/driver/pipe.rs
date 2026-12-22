//! Synchronous, NUL-delimited DevTools protocol over Chrome's private pipes.
//! Events that arrive between replies go to the state, never to the caller.
use super::state::{DialogOpen, State};
use anyhow::{Context, Result, bail, ensure};
use nix::libc;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, PipeReader, PipeWriter, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
        unix::process::CommandExt,
    },
    process::{Child, Command},
    time::{Duration, Instant},
};

const MESSAGE: usize = 32 * 1024 * 1024;

pub(super) struct Pipe {
    reader: BufReader<PipeReader>,
    writer: PipeWriter,
    id: u64,
    /// The start of a message whose end has yet to arrive.
    partial: Vec<u8>,
    oversized: bool,
}

// Keep both sources above Chrome's reserved descriptors, even with closed stdio.
fn child_fd(pipe: impl AsRawFd) -> io::Result<OwnedFd> {
    // SAFETY: fcntl returns a fresh descriptor when successful.
    let fd = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Whether the descriptor became ready before the deadline.
fn ready(pipe: &impl AsRawFd, events: libc::c_short, deadline: Instant) -> Result<bool> {
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events,
        revents: 0,
    };
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        // Round up, so the last fraction of a millisecond does not spin.
        let ms = left.as_micros().div_ceil(1000);
        // SAFETY: fd points to one initialized pollfd and the pipe stays open.
        match unsafe { libc::poll(&mut fd, 1, ms.min(i32::MAX as u128) as i32) } {
            0 => return Ok(false),
            -1 => {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err.into());
                }
            }
            _ => return Ok(true),
        }
    }
}

fn late(session: Option<&str>, method: &str) -> String {
    if session.is_none() {
        return format!("browser timed out in {method}");
    }
    format!(
        "the page did not answer in time ({method}). A script may keep it busy, and it can still act on what it was sent. Go on with slc browser tab new URL, or end the browser with slc browser close"
    )
}

impl AsRawFd for Pipe {
    fn as_raw_fd(&self) -> RawFd {
        self.reader.get_ref().as_raw_fd()
    }
}

impl Pipe {
    pub(super) fn spawn(cmd: &mut Command) -> Result<(Self, Child)> {
        let (input, writer) = io::pipe()?;
        let (reader, output) = io::pipe()?;
        let input = child_fd(input)?;
        let output = child_fd(output)?;
        // Never block on a request larger than the available pipe capacity.
        // SAFETY: only the parent's new write end is changed. The post-fork
        // hook owns both source fds and only uses async-signal-safe operations.
        unsafe {
            if libc::fcntl(writer.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) < 0 {
                return Err(io::Error::last_os_error().into());
            }
            cmd.pre_exec(move || {
                if libc::dup2(input.as_raw_fd(), 3) < 0 || libc::dup2(output.as_raw_fd(), 4) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok((
            Self {
                reader: BufReader::new(reader),
                writer,
                id: 0,
                partial: Vec::new(),
                oversized: false,
            },
            child,
        ))
    }

    fn write(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<()> {
        self.id += 1;
        let mut request = json!({"id": self.id, "method": method, "params": params});
        if let Some(id) = session {
            request["sessionId"] = json!(id);
        }
        let mut bytes = serde_json::to_vec(&request)?;
        ensure!(bytes.len() <= 1024 * 1024, "browser request too large");
        bytes.push(0);
        let mut tail = bytes.as_slice();
        while !tail.is_empty() {
            // A request cut in the middle would garble the next one.
            let limit = if tail.len() == bytes.len() {
                deadline
            } else {
                deadline.max(Instant::now() + Duration::from_secs(5))
            };
            ensure!(
                ready(&self.writer, libc::POLLOUT, limit)?,
                "browser timed out"
            );
            match self.writer.write(tail) {
                Ok(0) => bail!("browser disconnected"),
                Ok(n) => tail = &tail[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Send a request nobody waits for.
    pub(super) fn post(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(1);
        self.write(session, method, params, deadline)
    }

    pub(super) fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
        state: &mut State,
    ) -> Result<Value> {
        self.write(session, method, params, deadline)?;
        let id = self.id;
        // Skip late replies. Never forward protocol errors, which may contain
        // page data or arguments, to the caller.
        loop {
            // An open dialog holds every answer of its page until someone replies.
            if method != "Page.handleJavaScriptDialog"
                && session.is_some_and(|s| state.dialog_in(s))
            {
                return Err(DialogOpen.into());
            }
            let Some(mut message) = self.read(deadline)? else {
                bail!(late(session, method));
            };
            // Chrome can omit sessionId when the original tab has closed.
            if message["id"] == id {
                ensure!(
                    message["sessionId"].as_str() == session && message.get("result").is_some(),
                    "browser rejected {method}"
                );
                return Ok(message["result"].take());
            }
            self.event(message, state)?;
            ensure!(Instant::now() < deadline, late(session, method));
        }
    }

    fn event(&mut self, message: Value, state: &mut State) -> Result<()> {
        if message.get("method").is_some() {
            state.event(message);
            for (session, method, params) in state.outbox.split_off(0) {
                self.post(session.as_deref(), method, params)?;
            }
        }
        Ok(())
    }

    /// Take in the events that have arrived, waiting up to `wait` for the first.
    /// A page that never stops sending cannot hold the caller.
    pub(super) fn pump(&mut self, wait: Duration, state: &mut State) -> Result<()> {
        let mut deadline = Instant::now() + wait;
        let end = deadline + Duration::from_millis(200);
        while let Some(message) = self.read(deadline)? {
            self.event(message, state)?;
            deadline = Instant::now();
            if deadline >= end {
                break;
            }
        }
        Ok(())
    }

    /// One whole message, or None at the deadline. The part read so far stays.
    fn read(&mut self, deadline: Instant) -> Result<Option<Value>> {
        loop {
            if self.reader.buffer().is_empty()
                && !ready(self.reader.get_ref(), libc::POLLIN, deadline)?
            {
                return Ok(None);
            }
            let chunk = self.reader.fill_buf()?;
            ensure!(!chunk.is_empty(), "browser disconnected");
            let end = chunk.iter().position(|&b| b == 0);
            let len = end.unwrap_or(chunk.len());
            self.oversized |= self.partial.len() + len > MESSAGE;
            if self.oversized {
                self.partial = Vec::new();
            } else {
                self.partial.extend_from_slice(&chunk[..len]);
            }
            self.reader.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                let bytes = std::mem::take(&mut self.partial);
                ensure!(
                    !std::mem::take(&mut self.oversized),
                    "browser response too large"
                );
                return serde_json::from_slice(&bytes)
                    .ok()
                    .context("invalid browser response")
                    .map(Some);
            }
        }
    }
}
