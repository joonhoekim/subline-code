//! What the sessions, the workbench and the daemon use of the processor and
//! the memory, and what worktrees use on disk. Nothing is measured while the
//! page is closed, except for the two numbers behind the alert.
pub mod alert;
pub mod disk;
pub mod end;
#[cfg(target_os = "linux")]
#[path = "resources/linux.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "resources/macos.rs"]
mod platform;
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    pub const MEMORY: &str = "memory";
    pub fn usage(_: u32) -> Option<super::Used> {
        None
    }
    pub fn memory() -> Option<super::Space> {
        None
    }
}

use crate::{
    ports::{self, Process},
    sessions,
};
use std::{
    collections::{HashMap, HashSet},
    io, thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, SessionInfo, Stream};

/// What the memory column counts on this system.
pub use platform::MEMORY;

/// Of a disk or of the memory, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    pub free: u64,
    pub total: u64,
}

/// What the system says about one process.
#[derive(Clone, Copy, Debug)]
struct Used {
    /// Processor time since its start.
    time: Duration,
    memory: Option<u64>,
    /// `memory` counts pages shared with other processes in full.
    whole: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub process: Process,
    pub name: String,
    /// Percent of one processor. None until a second look.
    pub cpu: Option<f32>,
    pub memory: Option<u64>,
    pub whole: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    Session {
        id: u64,
        name: String,
        agent: Option<String>,
        /// It belongs to a run of a task, or was opened below one.
        worker: bool,
        /// This program runs in it.
        own: bool,
    },
    Daemon,
    /// The window that measures.
    Window,
}

/// A process tree. A process counts for one owner only.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub owner: Owner,
    /// The first process of the owner first. Empty when it cannot be read.
    pub programs: Vec<Program>,
}

impl Group {
    pub fn cpu(&self) -> Option<f32> {
        total(self.programs.iter().map(|p| p.cpu))
    }

    pub fn memory(&self) -> Option<u64> {
        total(self.programs.iter().map(|p| p.memory))
    }
}

/// What is known of it, or None when nothing is.
fn total<T: std::iter::Sum>(parts: impl Iterator<Item = Option<T>>) -> Option<T> {
    let known: Vec<_> = parts.flatten().collect();
    (!known.is_empty()).then(|| known.into_iter().sum())
}

#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub groups: Vec<Group>,
    pub memory: Option<Space>,
    pub processors: usize,
}

impl Sample {
    /// Some numbers count shared memory in full, as the system gave no better.
    pub fn whole(&self) -> bool {
        let mut programs = self.groups.iter().flat_map(|g| &g.programs);
        programs.any(|p| p.whole)
    }
}

/// How long the processor time is watched for a first number.
const FIRST: Duration = Duration::from_millis(300);
/// An older look says nothing about now.
const STALE: Duration = Duration::from_secs(15);

/// Remembers the processor times of the last look.
#[derive(Default)]
pub struct Meter {
    before: HashMap<Process, Duration>,
    at: Option<Instant>,
}

type Tree = (Owner, Vec<Process>);

impl Meter {
    /// Look at everything. `window` counts this process as the workbench.
    pub fn sample(&mut self, window: bool) -> io::Result<Sample> {
        if wire::remote::host().is_some() {
            return Err(io::Error::other(
                "The sessions run on another machine, which is not measured",
            ));
        }
        if !cfg!(any(target_os = "linux", target_os = "macos")) {
            return Err(io::Error::other("Not measured on this system"));
        }
        // Without a daemon there is still this window to show.
        let mut trees = match sessions::connect() {
            Ok(mut socket) => sessions_of(&mut socket)?,
            Err(e) if !window => return Err(e),
            Err(_) => vec![],
        };
        if window && let Some(own) = Process::read(std::process::id()) {
            trees.push((Owner::Window, ports::below(own)));
        }
        let trees = apart(trees);
        if self.at.is_none_or(|at| at.elapsed() >= STALE) {
            self.before = times(&trees);
            self.at = Some(Instant::now());
            thread::sleep(FIRST);
        }
        Ok(self.measure(trees))
    }

    fn measure(&mut self, trees: Vec<Tree>) -> Sample {
        let now = Instant::now();
        let passed = self.at.map(|at| now.duration_since(at).as_secs_f32());
        let mut times = HashMap::new();
        let groups = trees.into_iter().map(|(owner, tree)| {
            let programs = tree.into_iter().filter_map(|process| {
                let used = platform::usage(process.pid())?;
                // The number may belong to another process by now.
                if !process.alive() {
                    return None;
                }
                times.insert(process, used.time);
                let before = self.before.get(&process);
                let cpu = before.zip(passed).filter(|(_, s)| *s > 0.0);
                Some(Program {
                    process,
                    name: process.name().unwrap_or_default(),
                    cpu: cpu.map(|(b, s)| used.time.saturating_sub(*b).as_secs_f32() / s * 100.0),
                    memory: used.memory,
                    whole: used.whole,
                })
            });
            Group {
                owner,
                programs: programs.collect(),
            }
        });
        let groups = groups.collect();
        self.before = times;
        self.at = Some(now);
        Sample {
            groups,
            memory: platform::memory(),
            processors: thread::available_parallelism().map_or(1, usize::from),
        }
    }
}

fn times(trees: &[Tree]) -> HashMap<Process, Duration> {
    let all = trees.iter().flat_map(|(_, tree)| tree);
    all.filter_map(|p| Some((*p, platform::usage(p.pid())?.time)))
        .collect()
}

fn sessions_of(socket: &mut Stream) -> io::Result<Vec<Tree>> {
    let mut list = sessions::list(socket)?;
    list.retain(|s| s.ended.is_none());
    let roots = ports::roots(socket, &list);
    let mut others = list.clone();
    sessions::exclude_workers(&mut others, &mut Default::default());
    let others: HashSet<_> = others.iter().map(|s| s.id).collect();
    let own = wire::env::own_session();
    let session = |s: &SessionInfo| {
        let owner = Owner::Session {
            id: s.id.0,
            name: sessions::display_name(s),
            agent: sessions::agent_program(s),
            worker: !others.contains(&s.id),
            own: own == Some(s.id),
        };
        let tree = roots.get(&s.id.0).map(|p| ports::below(*p));
        (owner, tree.unwrap_or_default())
    };
    let mut trees: Vec<_> = list.iter().map(session).collect();
    if let Some(daemon) = wire::client::peer_pid(socket).and_then(Process::read) {
        trees.push((Owner::Daemon, vec![daemon]));
    }
    Ok(trees)
}

/// A process below another owner's first process belongs to that owner. The
/// workbench is one program of the session it runs in, or all of it when the
/// session started it. Then the session has no row of its own.
fn apart(mut trees: Vec<Tree>) -> Vec<Tree> {
    let window = trees.iter().find(|(owner, _)| *owner == Owner::Window);
    if let Some(root) = window.and_then(|(_, t)| t.first().copied()) {
        trees.retain(|(owner, t)| *owner == Owner::Window || t.first() != Some(&root));
    }
    let roots: HashSet<_> = trees
        .iter()
        .filter_map(|(_, t)| t.first().copied())
        .collect();
    for (_, tree) in &mut trees {
        let mut taken = HashSet::new();
        let mut first = true;
        // Parents come before their children.
        tree.retain(|p| {
            let other = !std::mem::take(&mut first) && roots.contains(p);
            let out = other || p.parent().is_some_and(|parent| taken.contains(&parent));
            if out {
                taken.insert(p.pid());
            }
            !out
        });
    }
    trees
}

/// In the units a file manager uses, with three digits.
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB"] {
        if value < 999.5 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    match unit {
        "B" => format!("{bytes} B"),
        _ if value < 9.95 => format!("{value:.1} {unit}"),
        _ => format!("{value:.0} {unit}"),
    }
}

#[cfg(test)]
mod tests;
