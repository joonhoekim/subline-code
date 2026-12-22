//! Synchronous, NUL-delimited DevTools protocol over Chrome's private pipes.
use anyhow::{Context, Result, bail, ensure};
use nix::libc;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, PipeReader, PipeWriter, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::process::CommandExt,
    },
    process::{Child, Command},
    time::Instant,
};

pub(super) struct Pipe {
    reader: BufReader<PipeReader>,
    writer: PipeWriter,
    id: u64,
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

fn wait(pipe: &impl AsRawFd, events: libc::c_short, deadline: Instant) -> Result<()> {
    let mut fd = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events,
        revents: 0,
    };
    loop {
        let ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        ensure!(ms > 0, "browser timed out");
        // SAFETY: fd points to one initialized pollfd and the pipe stays open.
        match unsafe { libc::poll(&mut fd, 1, ms as i32) } {
            0 => bail!("browser timed out"),
            -1 => {
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err(err.into());
                }
            }
            _ => return Ok(()),
        }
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
            },
            child,
        ))
    }

    pub(super) fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value> {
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
            wait(&self.writer, libc::POLLOUT, deadline)?;
            match self.writer.write(tail) {
                Ok(0) => bail!("browser disconnected"),
                Ok(n) => tail = &tail[n..],
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }

        // Discard notifications and late replies. Never forward protocol errors,
        // which may contain page data or arguments, to the broker.
        loop {
            let mut response = self.read(deadline)?;
            // Chrome can omit sessionId when the original tab has closed.
            if response["id"] == self.id {
                ensure!(
                    response["sessionId"].as_str() == session && response.get("result").is_some(),
                    "browser rejected {method}"
                );
                return Ok(response["result"].take());
            }
        }
    }

    fn read(&mut self, deadline: Instant) -> Result<Value> {
        let mut bytes = Vec::new();
        loop {
            ensure!(Instant::now() < deadline, "browser timed out");
            if self.reader.buffer().is_empty() {
                wait(self.reader.get_ref(), libc::POLLIN, deadline)?;
            }
            let chunk = self.reader.fill_buf()?;
            ensure!(!chunk.is_empty(), "browser disconnected");
            let end = chunk.iter().position(|&b| b == 0);
            let len = end.unwrap_or(chunk.len());
            ensure!(
                bytes.len() + len <= 32 * 1024 * 1024,
                "browser response too large"
            );
            bytes.extend_from_slice(&chunk[..len]);
            self.reader.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                return serde_json::from_slice(&bytes)
                    .ok()
                    .context("invalid browser response");
            }
        }
    }
}
