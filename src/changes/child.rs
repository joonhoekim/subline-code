//! Run a Git command that can take long: its output arrives while it runs,
//! and stopping it also ends the hooks and helpers it started.
use super::output::Output;
use std::{
    io::{self, Read, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// The command leads a process group, as `repo::command` makes it do.
pub fn run(
    mut command: Command,
    input: Option<String>,
    stop: &AtomicBool,
    output: &Arc<Mutex<Output>>,
) -> io::Result<ExitStatus> {
    let (mut reader, writer) = io::pipe()?;
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    command.stdout(writer.try_clone()?).stderr(writer);
    let mut child = command.spawn()?;
    // The parent's copies of the pipe would keep the reader waiting.
    drop(command);
    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        // Git may read it only after a hook, so a long text has to wait. A
        // failure shows in what Git prints.
        thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
    }
    let (closed, drained) = mpsc::channel::<()>();
    let sink = output.clone();
    thread::spawn(move || {
        let _closed = closed;
        let mut buffer = [0; 8192];
        while let Ok(n @ 1..) = reader.read(&mut buffer) {
            sink.lock().unwrap().push(&buffer[..n]);
        }
    });
    let status = wait(&mut child, stop)?;
    // A program a hook left behind can hold the pipe open for ever.
    let _ = drained.recv_timeout(Duration::from_secs(1));
    Ok(status)
}

/// Stopping asks Git and its hooks to end, then ends what is left of them.
/// Git removes its locks when it is asked.
fn wait(child: &mut Child, stop: &AtomicBool) -> io::Result<ExitStatus> {
    let group = child.id() as nix::libc::pid_t;
    // SAFETY: a signal to the group this child leads. It is not reaped yet, so
    // no other process can have its number.
    let signal = |kind| unsafe { nix::libc::killpg(group, kind) };
    let mut asked: Option<Instant> = None;
    loop {
        let ended = exited(group)?;
        match asked {
            None if stop.load(Ordering::Relaxed) && !ended => {
                signal(nix::libc::SIGTERM);
                asked = Some(Instant::now());
            }
            Some(at) => {
                let grace = Duration::from_millis(if ended { 1000 } else { 5000 });
                if at.elapsed() >= grace {
                    signal(nix::libc::SIGKILL);
                    return child.wait();
                }
            }
            None if ended => return child.wait(),
            None => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the child ended, without reaping it.
fn exited(pid: nix::libc::pid_t) -> io::Result<bool> {
    use nix::libc::{P_PID, WEXITED, WNOHANG, WNOWAIT, siginfo_t, waitid};
    // SAFETY: waitid fills the zeroed structure, which stays zero while the
    // child runs.
    unsafe {
        let mut info: siginfo_t = std::mem::zeroed();
        if waitid(P_PID, pid as _, &mut info, WEXITED | WNOHANG | WNOWAIT) == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.si_pid() != 0)
    }
}
