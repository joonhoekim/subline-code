//! Passive TCP listener discovery. Never resolve names or contact a listener.
use std::{
    collections::{HashMap, HashSet},
    io,
    sync::OnceLock,
};
use subline_terminal_proto::{self as wire, SessionInfo, Stream};

#[cfg(target_os = "linux")]
#[path = "ports/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "ports/macos.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;
    pub fn boot() -> Option<String> {
        None
    }
    pub fn process(_: u32) -> Option<Process> {
        None
    }
    pub fn listeners(_: &[Process]) -> io::Result<HashMap<u32, Vec<u16>>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn name(_: u32) -> Option<String> {
        None
    }
    pub fn children(_: u32) -> io::Result<Vec<u32>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn front(_: u32) -> Option<u32> {
        None
    }
    pub fn arguments(_: u32) -> Option<Vec<String>> {
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Process {
    pid: u32,
    parent: u32,
    start: u64,
}

fn boot() -> Option<&'static str> {
    static BOOT: OnceLock<Option<String>> = OnceLock::new();
    BOOT.get_or_init(platform::boot).as_deref()
}

impl Process {
    pub fn read(pid: u32) -> Option<Self> {
        platform::process(pid)
    }

    pub fn identity(self) -> Option<String> {
        let boot = boot()?;
        Some(format!("{}:{boot}:{}", self.pid, self.start))
    }

    /// Whether the process with this [`Self::identity`] still runs. None when the
    /// system does not say. A reused PID or an earlier boot counts as ended.
    pub fn runs(identity: &str) -> Option<bool> {
        boot()?;
        let pid = identity.split(':').next()?.parse().ok()?;
        Some(Self::read(pid).and_then(Self::identity).as_deref() == Some(identity))
    }

    pub fn pid(self) -> u32 {
        self.pid
    }

    /// The process that started it, None for the first one.
    pub fn parent(self) -> Option<u32> {
        (self.parent != 0).then_some(self.parent)
    }

    /// Whether it still runs, also under another parent.
    pub fn alive(self) -> bool {
        Self::read(self.pid).is_some_and(|p| p.start == self.start)
    }

    /// The leader of the process group in front on the terminal of `pid`.
    pub fn front(pid: u32) -> Option<Self> {
        Self::read(platform::front(pid)?)
    }

    /// What it was started with, its program first.
    pub fn arguments(self) -> Option<Vec<String>> {
        platform::arguments(self.pid).filter(|_| self.alive())
    }

    /// The name the system lists it under.
    pub fn name(self) -> Option<String> {
        platform::name(self.pid)
    }

    pub fn current(self) -> bool {
        Self::read(self.pid) == Some(self)
    }
}

pub(crate) type Roots = HashMap<u64, Process>;

pub(crate) fn roots(socket: &Stream, list: &[SessionInfo]) -> Roots {
    // The local daemon spawns each PTY program directly. A relay or a
    // recycled PID on this host must not grant ownership of a process tree.
    let Some(parent) =
        wire::client::peer_pid(socket).filter(|p| *p != 0 && wire::remote::host().is_none())
    else {
        return Roots::new();
    };
    // Resolve this on the subscriber thread before the first UI projection.
    if boot().is_none() {
        return Roots::new();
    }
    list.iter()
        .filter(|s| s.ended.is_none())
        .filter_map(|s| {
            let process = Process::read(s.pid?)?;
            (process.parent == parent).then_some((s.id.0, process))
        })
        .collect()
}

fn descendants(root: Process) -> io::Result<Vec<Process>> {
    walk(root, platform::children)
}

fn walk(root: Process, children: fn(u32) -> io::Result<Vec<u32>>) -> io::Result<Vec<Process>> {
    let mut tree = vec![root];
    let mut seen = HashSet::from([root.pid]);
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i].pid;
        for pid in children(parent)? {
            if seen.insert(pid)
                && let Some(child) = Process::read(pid)
                && child.parent == parent
            {
                tree.push(child);
            }
        }
        i += 1;
    }
    Ok(tree)
}

/// A process and what it started that is still below it, itself first and each
/// parent before its children.
pub(crate) fn tree(pid: u32) -> Vec<Process> {
    Process::read(pid).map(below).unwrap_or_default()
}

/// Leaves out what ends meanwhile, unlike [`descendants`].
pub(crate) fn below(root: Process) -> Vec<Process> {
    walk(root, |pid| Ok(platform::children(pid).unwrap_or_default())).unwrap_or_default()
}

/// Only publish results for the same live process and parent chain.
/// An absent entry means inspection failed, an empty vector means no listeners.
pub(crate) fn scan(roots: &Roots) -> HashMap<Process, Vec<u16>> {
    let trees: Vec<_> = roots
        .values()
        .copied()
        .filter(|p| p.current())
        .filter_map(|p| descendants(p).ok())
        .collect();
    let processes: Vec<_> = trees.iter().flatten().copied().collect();
    let mut result = HashMap::new();
    if processes.is_empty() {
        return result;
    }
    let Ok(listeners) = platform::listeners(&processes) else {
        return result;
    };
    for tree in trees {
        let mut live = HashSet::new();
        let mut ports = vec![];
        let mut complete = true;
        for &p in &tree {
            if (p == tree[0] || live.contains(&p.parent)) && p.current() {
                live.insert(p.pid);
                if let Some(found) = listeners.get(&p.pid) {
                    ports.extend_from_slice(found);
                } else {
                    complete = false;
                }
            }
        }
        if live.contains(&tree[0].pid) && (complete || !ports.is_empty()) {
            ports.sort_unstable();
            ports.dedup();
            result.insert(tree[0], ports);
        }
    }
    result
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn a_reused_pid_cannot_match_a_previous_process() {
        let process = Process::read(std::process::id()).unwrap();
        let stale = Process {
            start: process.start.wrapping_sub(1),
            ..process
        };
        assert!(process.current());
        assert!(!stale.current());
        assert!(process.identity().is_some());
        assert_eq!(
            process.identity(),
            Process::read(process.pid).unwrap().identity()
        );
        assert_ne!(process.identity(), stale.identity());
        assert_eq!(Process::runs(&process.identity().unwrap()), Some(true));
        assert_eq!(Process::runs(&stale.identity().unwrap()), Some(false));
        assert!(scan(&Roots::from([(7, stale)])).is_empty());
    }
}
