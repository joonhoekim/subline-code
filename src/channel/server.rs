//! The window's end. Threads read and check what arrives and do the slow part
//! of an order. The event loop only applies it.
use super::{Answer, Ask, STALLED, receive, same_user, send};
use crate::{
    changes::{self, Report},
    projects::{self, Tree},
    state_file::Directory,
};
use std::{
    fs, io,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process,
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

/// Commands served at the same time. Others wait in the socket's queue.
const CONNECTIONS: usize = 8;
const PATIENCE: Duration = Duration::from_secs(3);

/// One question for the event loop. It is dropped unanswered after `until`,
/// when the command has already reported a failure.
pub struct Order {
    pub ask: Ask,
    pub read: Read,
    pub reply: SyncSender<Step>,
    pub until: Instant,
}

/// What a thread read because an earlier step asked for it.
#[derive(Default)]
pub struct Read {
    pub report: Option<(PathBuf, Report)>,
    pub catalog: Option<(Vec<PathBuf>, Vec<Tree>)>,
}

pub enum Step {
    Done(Answer),
    /// Scan the changes of this worktree, then ask again.
    Scan(PathBuf, Option<Vec<PathBuf>>),
    /// Look for new worktrees of these projects, then ask again.
    Discover(Vec<PathBuf>, bool),
}

pub struct Server {
    path: PathBuf,
    orders: Receiver<Order>,
    /// The name given to the window's layout.
    pub layout: Option<String>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Server {
    pub fn start(layout: Option<String>) -> io::Result<Self> {
        Self::start_in(&super::directory()?, process::id(), layout)
    }

    pub(super) fn start_in(dir: &Path, id: u32, layout: Option<String>) -> io::Result<Self> {
        // Another window must not take a socket that is not listening yet for
        // one that was left behind.
        let dir = Directory::private(dir)?.lock()?;
        for (path, _) in sockets(dir.path()) {
            if let Err(e) = UnixStream::connect(&path)
                && e.kind() == io::ErrorKind::ConnectionRefused
            {
                let _ = fs::remove_file(&path);
            }
        }
        let path = dir.path().join(format!("{id}.sock"));
        let listener = UnixListener::bind(&path)?;
        let (send, orders) = mpsc::sync_channel(CONNECTIONS);
        thread::spawn(move || accept(&listener, &send));
        Ok(Self {
            path,
            orders,
            layout,
        })
    }

    pub fn next(&self) -> Option<Order> {
        self.orders.try_iter().find(|o| Instant::now() < o.until)
    }
}

/// The sockets in the folder with the number of the window each belongs to.
pub(super) fn sockets(dir: &Path) -> Vec<(PathBuf, u32)> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found: Vec<_> = entries
        .filter_map(|entry| {
            let name = entry.file_name();
            let id = name.to_str()?.strip_suffix(".sock")?.parse().ok()?;
            Some((entry.path(), id))
        })
        .collect();
    found.sort_by_key(|(_, id)| *id);
    found
}

fn accept(listener: &UnixListener, orders: &SyncSender<Order>) {
    // Each thread holds a copy, also while it unwinds.
    let open = Arc::new(());
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // Out of descriptors, most likely.
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if !same_user(&stream) {
            continue;
        }
        while Arc::strong_count(&open) > CONNECTIONS {
            thread::sleep(Duration::from_millis(10));
        }
        let (open, orders) = (open.clone(), orders.clone());
        thread::spawn(move || {
            let _open = open;
            let _ = serve(stream, &orders);
        });
    }
}

fn serve(mut stream: UnixStream, orders: &SyncSender<Order>) -> io::Result<()> {
    stream.set_read_timeout(Some(STALLED))?;
    stream.set_write_timeout(Some(STALLED))?;
    let answer = match receive::<Ask>(&mut stream) {
        Ok(ask) => carry_out(ask, orders),
        Err(e) => Answer::Refused(e.to_string()),
    };
    send(&mut stream, &answer)
}

fn carry_out(ask: Ask, orders: &SyncSender<Order>) -> Answer {
    let mut read = Read::default();
    // One scan and one discovery at most.
    for _ in 0..3 {
        let (reply, answer) = mpsc::sync_channel(1);
        let order = Order {
            ask: ask.clone(),
            read,
            reply,
            until: Instant::now() + PATIENCE,
        };
        if orders.try_send(order).is_err() {
            return Answer::Busy;
        }
        read = Read::default();
        match answer.recv_timeout(PATIENCE) {
            Ok(Step::Done(answer)) => return answer,
            Ok(Step::Scan(root, children)) => {
                let report = changes::scan(&root, children.as_deref());
                read.report = Some((root, report));
            }
            Ok(Step::Discover(paths, shared)) => {
                let trees = if shared {
                    projects::registered(&paths)
                } else {
                    projects::discover(&paths)
                };
                read.catalog = Some((paths, trees));
            }
            Err(_) => return Answer::Busy,
        }
    }
    Answer::Busy
}
