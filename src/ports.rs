//! Passive TCP listener discovery. Never resolve names or contact a listener.
use crate::sessions;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io::{self, Write},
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
    pub fn children(_: u32) -> io::Result<Vec<u32>> {
        Err(io::ErrorKind::Unsupported.into())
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
    let mut tree = vec![root];
    let mut seen = HashSet::from([root.pid]);
    let mut i = 0;
    while i < tree.len() {
        let parent = tree[i].pid;
        for pid in platform::children(parent)? {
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

const USAGE: &str = "Usage: slc ports [--json] [SESSION]";

pub fn run(args: &[OsString]) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
    let mut json = false;
    let mut target = None;
    for arg in args {
        match arg.to_str().ok_or_else(invalid)? {
            "--help" | "-h" if args.len() == 1 => {
                println!("{USAGE}\nList local listening TCP ports by session name or numeric ID.");
                return Ok(());
            }
            "--json" if !json => json = true,
            value if !value.is_empty() && !value.starts_with('-') && target.is_none() => {
                target = Some(value)
            }
            _ => return Err(invalid()),
        }
    }
    if wire::remote::host().is_some() {
        return Err(io::Error::other(
            "TCP listener discovery unavailable for remote sessions",
        ));
    }
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err(io::Error::other(
            "TCP listener discovery unavailable on this platform",
        ));
    }
    let mut socket = sessions::connect()?;
    let mut list = sessions::list(&mut socket)?;
    list.retain(|s| s.ended.is_none());
    if let Some(value) = target {
        let by_id = match value {
            "." => wire::env::own_session(),
            _ => value
                .strip_prefix('#')
                .unwrap_or(value)
                .parse::<wire::SessionId>()
                .ok(),
        };
        let selected = list
            .iter()
            .find(|s| s.name == value)
            .or_else(|| list.iter().find(|s| Some(s.id) == by_id))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No such live session"))?;
        let id = selected.id;
        list.retain(|s| s.id == id);
    } else {
        // The current shell may report this very command as its foreground program.
        list.retain(|s| !s.name.starts_with("slc-view-"));
    }
    let before = roots(&socket, &list);
    let found = scan(&before);
    if !before.is_empty() {
        let original: HashMap<_, _> = list.iter().map(|s| (s.id, s.pid)).collect();
        list = sessions::list(&mut socket)?;
        list.retain(|s| s.ended.is_none() && original.get(&s.id) == Some(&s.pid));
        if target.is_some() && list.is_empty() {
            return Err(io::Error::other(
                "Session exited or changed during discovery",
            ));
        }
    }
    let mut output = io::stdout().lock();
    let mut rows = Vec::new();
    for s in list {
        let ports = before
            .get(&s.id.0)
            .filter(|p| p.current())
            .and_then(|p| found.get(p));
        if json {
            rows.push(serde_json::json!({"id":s.id.0,"name":s.name,"ports":ports}));
        } else {
            let detail = match ports {
                None => "unavailable".to_owned(),
                Some(p) if p.is_empty() => "none".to_owned(),
                Some(p) => numbers(p),
            };
            writeln!(
                output,
                "{}  {}  TCP {detail}",
                s.id,
                sessions::clean(&s.name)
            )?;
        }
    }
    if json {
        writeln!(output, "{}", serde_json::Value::Array(rows))?;
    }
    Ok(())
}

fn numbers(ports: &[u16]) -> String {
    ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ")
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
        assert!(scan(&Roots::from([(7, stale)])).is_empty());
    }
}
