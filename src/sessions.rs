//! A view of the local daemon. All session lifetimes and activity reports belong to slt.
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use subline_terminal_proto::{self as wire, Activity, Notice, Request, Size, Stream};

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: u64,
    pub parent: Option<u64>,
    pub name: String,
    pub agents: Vec<wire::Agent>,
    pub title: String,
    pub dir: Option<PathBuf>,
    pub activity: Option<Activity>,
    pub note: String,
    pub depth: usize,
    pub windows: u32,
}

pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

pub(crate) fn connect() -> io::Result<Stream> {
    hello(crate::daemon::connect_existing()?)
}

pub(crate) fn connect_for_creation() -> io::Result<Stream> {
    hello(crate::daemon::connect_or_start()?)
}

fn hello(mut socket: Stream) -> io::Result<Stream> {
    let timeout = Some(Duration::from_secs(2));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    handshake(&mut socket)?;
    Ok(socket)
}

fn handshake(socket: &mut (impl io::Read + io::Write)) -> io::Result<()> {
    wire::write(
        socket,
        &Request::Hello {
            version: wire::VERSION,
        },
    )?;
    match receive(socket)? {
        Notice::Hello { version, .. } if version == wire::VERSION => Ok(()),
        _ => Err(io::Error::other("Incompatible subline-terminal daemon")),
    }
}

fn receive(socket: &mut impl io::Read) -> io::Result<Notice> {
    match wire::read(socket)? {
        Some(Notice::Error(reason)) => Err(io::Error::other(reason)),
        None => Err(io::Error::other("Disconnected")),
        Some(n) => Ok(n),
    }
}

pub fn new_shell(root: &Path) -> io::Result<u64> {
    create_shell(root, connect_for_creation)
}

fn create_shell(root: &Path, connect: impl FnOnce() -> io::Result<Stream>) -> io::Result<u64> {
    // The daemon falls back to HOME when a checkout disappears.
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Worktree unavailable: {}", root.display()),
        ));
    }
    let requested = format!(
        "shell-{}",
        &subline_core::random_key().map_err(io::Error::other)?[..12]
    );
    let mut socket = connect()?;
    wire::write(
        &mut socket,
        &Request::Environment(wire::env::SessionEnv::default().vars()),
    )?;
    wire::write(
        &mut socket,
        &Request::New {
            name: Some(requested.clone()),
            size: Size {
                cols: 80,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            },
            cwd: Some(root.to_owned()),
            command: vec![],
        },
    )?;
    let Notice::Attached { name } = receive(&mut socket)? else {
        return Err(io::Error::other("Could not start shell"));
    };
    if name != requested {
        return Err(io::Error::other("Shell name changed. Select it in Agents."));
    }
    wire::write(&mut socket, &Request::Detach)?;
    wire::write(&mut socket, &Request::List)?;
    loop {
        if let Notice::Sessions(list) = receive(&mut socket)? {
            return list
                .into_iter()
                .find(|s| s.name == name && s.ended.is_none())
                .map(|s| s.id.0)
                .ok_or_else(|| io::Error::other("Shell exited"));
        }
    }
}

type Update = Result<Vec<Session>, String>;
#[derive(Clone, Default)]
pub struct Feed(Arc<Mutex<Option<Update>>>);
impl Feed {
    pub fn start() -> Self {
        let feed = Self::default();
        let publisher = feed.clone();
        thread::spawn(move || {
            loop {
                if let Err(error) = publisher.subscribe() {
                    *publisher.0.lock().unwrap() = Some(Err(clean(&error.to_string())));
                    thread::sleep(Duration::from_secs(3));
                }
            }
        });
        feed
    }
    pub fn latest(&self) -> Option<Update> {
        self.0.lock().unwrap().take()
    }
    fn subscribe(&self) -> io::Result<()> {
        let mut socket = connect()?;
        wire::write(&mut socket, &Request::Subscribe)?;
        socket.set_read_timeout(None)?;
        let own = wire::env::own_session();
        loop {
            let Notice::Sessions(list) = receive(&mut socket)? else {
                continue;
            };
            let rows = list
                .into_iter()
                .filter(|s| {
                    s.ended.is_none()
                        && Some(s.id) != own
                        && !is_workbench(&s.name, s.program.as_deref())
                })
                .map(|s| Session {
                    id: s.id.0,
                    parent: s.parent.map(|p| p.0),
                    name: clean(&s.name),
                    agents: s.agents,
                    title: clean(&s.title),
                    dir: s.dir.or(s.cwd).map(PathBuf::from),
                    activity: s.status.as_ref().map(|a| a.state),
                    note: s.status.map(|a| clean(&a.note)).unwrap_or_default(),
                    windows: s.attached,
                    depth: 0,
                })
                .collect();
            *self.0.lock().unwrap() = Some(Ok(rows));
        }
    }
}

// A workbench must never offer another workbench as a terminal tab.
pub fn is_workbench(name: &str, program: Option<&str>) -> bool {
    name.starts_with("slc-view-")
        || !name.starts_with("slc-member-R")
            && program.is_some_and(|program| {
                matches!(program.rsplit('/').next(), Some("slc" | "subline-code"))
            })
}

// Choose the most specific project root. Follow slt parent links only if no root matches.
pub fn group(roots: &[PathBuf], sessions: &[Session]) -> Vec<Vec<Session>> {
    use std::collections::{HashMap, HashSet};
    let owners: HashMap<_, _> = sessions
        .iter()
        .filter_map(|s| {
            let dir = s.dir.as_ref()?;
            roots
                .iter()
                .enumerate()
                .filter(|(_, r)| dir.starts_with(r))
                .max_by_key(|(_, r)| r.components().count())
                .map(|(i, _)| (s.id, i))
        })
        .collect();
    let parents: HashMap<_, _> = sessions.iter().map(|s| (s.id, s.parent)).collect();
    let mut groups = vec![Vec::new(); roots.len()];
    for session in sessions {
        let mut key = session.id;
        for _ in 0..sessions.len() {
            if let Some(i) = owners.get(&key) {
                groups[*i].push(session);
                break;
            }
            let Some(Some(parent)) = parents.get(&key) else {
                break;
            };
            key = *parent;
        }
    }
    groups
        .into_iter()
        .map(|group| {
            let ids: HashSet<_> = group.iter().map(|s| s.id).collect();
            let mut seen = HashSet::new();
            let mut rows = Vec::new();
            let mut stack: Vec<_> = group
                .iter()
                .rev()
                .filter(|s| s.parent.is_none_or(|p| !ids.contains(&p)))
                .map(|s| (*s, 0))
                .collect();
            while let Some((s, depth)) = stack.pop() {
                if seen.insert(s.id) {
                    rows.push(Session { depth, ..s.clone() });
                    stack.extend(
                        group
                            .iter()
                            .rev()
                            .filter(|c| c.parent == Some(s.id))
                            .map(|c| (*c, depth + 1)),
                    );
                }
            }
            rows.extend(group.into_iter().filter(|s| !seen.contains(&s.id)).cloned());
            rows
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_worktree_does_not_connect_or_start_a_shell() {
        let dir = tempfile::tempdir().unwrap();
        let err =
            create_shell(&dir.path().join("gone"), || panic!("unexpected connection")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn incompatible_daemon_receives_only_hello() {
        let mut peer = std::collections::VecDeque::new();
        wire::write(
            &mut peer,
            &Notice::Hello {
                version: wire::VERSION + 1,
                build: String::new(),
            },
        )
        .unwrap();
        assert!(handshake(&mut peer).is_err());
        assert!(matches!(
            wire::read::<Request>(&mut peer).unwrap(),
            Some(Request::Hello {
                version: wire::VERSION
            })
        ));
        assert!(peer.is_empty());
    }

    fn row(id: u64, parent: Option<u64>, dir: &str) -> Session {
        Session {
            id,
            parent,
            dir: Some(dir.into()),
            name: id.to_string(),
            agents: vec![],
            title: String::new(),
            note: String::new(),
            activity: None,
            windows: 0,
            depth: 0,
        }
    }
    #[test]
    fn nested_roots_and_children_outside_project() {
        let g = group(
            &["/dev/a".into(), "/dev/a/lib".into()],
            &[
                row(3, Some(2), "/tmp"),
                row(1, None, "/dev/a"),
                row(2, Some(1), "/dev/a/lib/src"),
                row(4, None, "/dev/ab"),
            ],
        );
        assert_eq!(g[0].len(), 1);
        assert_eq!(
            g[1].iter().map(|r| (r.id, r.depth)).collect::<Vec<_>>(),
            [(2, 0), (3, 1)]
        );
    }
    #[test]
    fn session_metadata_cannot_emit_terminal_controls() {
        assert_eq!(clean("a\x1b[2J\r\nb"), "a[2Jb");
    }
}
