//! One Git program whose output is read while it runs, on a thread of its own.
//! It goes on only as far as the window wants: a full pipe holds Git back.
//! Dropping the stream ends the program.
use std::{
    io::{self, BufReader, Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};

pub enum Update<T> {
    Some(T),
    /// True when a limit ended it.
    Done(Result<bool, String>),
}

#[derive(Default)]
struct State {
    stopped: bool,
    child: Option<Child>,
    wanted: usize,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    more: Condvar,
}

pub struct Stream<T> {
    updates: Receiver<Update<T>>,
    shared: Arc<Shared>,
}

/// The side of the thread.
pub struct Output<T> {
    send: SyncSender<Update<T>>,
    shared: Arc<Shared>,
}

impl<T: Send + 'static> Stream<T> {
    pub fn start(work: impl FnOnce(&Output<T>) -> Result<bool, String> + Send + 'static) -> Self {
        let (send, updates) = mpsc::sync_channel(16);
        let shared = Arc::new(Shared::default());
        let output = Output {
            send,
            shared: shared.clone(),
        };
        thread::spawn(move || {
            let result = work(&output);
            let _ = output.send.send(Update::Done(result));
        });
        Self { updates, shared }
    }

    pub fn next(&self) -> Option<Update<T>> {
        self.updates.try_recv().ok()
    }

    /// Let the thread go on until it has sent this many entries.
    pub fn want(&self, count: usize) {
        let mut state = self.shared.state.lock().unwrap();
        if count > state.wanted {
            state.wanted = count;
            self.shared.more.notify_all();
        }
    }
}

impl<T> Drop for Stream<T> {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap();
        state.stopped = true;
        if let Some(child) = &mut state.child {
            let _ = child.kill();
        }
        self.shared.more.notify_all();
    }
}

impl<T> Output<T> {
    /// False when nobody reads it any more.
    pub fn send(&self, value: T) -> bool {
        self.send.send(Update::Some(value)).is_ok()
    }

    /// Whether more than `count` entries are wanted at the moment.
    pub fn wanted_now(&self, count: usize) -> bool {
        self.shared.state.lock().unwrap().wanted > count
    }

    /// Wait until more than `count` entries are wanted. False when stopped.
    pub fn wanted(&self, count: usize) -> bool {
        let mut state = self.shared.state.lock().unwrap();
        while state.wanted <= count && !state.stopped {
            state = self.shared.more.wait(state).unwrap();
        }
        !state.stopped
    }

    /// Run a program. `read` returns true when it has enough before the end.
    pub fn run(
        &self,
        command: &mut Command,
        input: Option<Vec<u8>>,
        read: impl FnOnce(&mut BufReader<ChildStdout>) -> io::Result<bool>,
    ) -> Result<bool, String> {
        let text = |e: io::Error| e.to_string();
        let stdin = if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        command
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (stdin, stdout, stderr) = {
            let mut state = self.shared.state.lock().unwrap();
            if state.stopped {
                return Ok(false);
            }
            let mut child = command.spawn().map_err(text)?;
            let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
            state.child = Some(child);
            pipes
        };
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            // Git can write before it has read everything.
            thread::spawn(move || stdin.write_all(&input));
        }
        let mut stderr = stderr.expect("piped");
        let message = thread::spawn(move || {
            let mut kept = vec![];
            let _ = stderr.by_ref().take(4096).read_to_end(&mut kept);
            let _ = io::copy(&mut stderr, &mut io::sink());
            kept
        });
        let mut stdout = BufReader::with_capacity(64 * 1024, stdout.expect("piped"));
        let enough = read(&mut stdout);
        drop(stdout);
        let child = self.shared.state.lock().unwrap().child.take();
        let mut child = child.expect("only this thread takes it");
        if !matches!(enough, Ok(false)) {
            let _ = child.kill();
        }
        let status = child.wait().map_err(text)?;
        let enough = enough.map_err(text)?;
        let message = message.join().unwrap_or_default();
        if enough || status.success() || self.shared.state.lock().unwrap().stopped {
            return Ok(enough);
        }
        let message = String::from_utf8_lossy(&message);
        let line = message.lines().rfind(|l| !l.trim().is_empty());
        let line = line.map(|l| l.strip_prefix("fatal: ").unwrap_or(l));
        Err(line.map_or_else(|| format!("Git failed ({status})"), crate::sessions::clean))
    }
}
