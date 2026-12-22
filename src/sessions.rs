//! A view of the local daemon. All session lifetimes and activity reports belong to slt.
use crate::{ports, service};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subline_terminal_proto::{
    self as wire, Notice, Request, Size, Stream,
    activity::{self, Display, State},
};

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: u64,
    pub identity: Option<String>,
    pub ports: Vec<u16>,
    pub parent: Option<u64>,
    pub name: String,
    pub agent_program: Option<String>,
    pub agents: Vec<wire::Agent>,
    pub title: String,
    pub dir: Option<PathBuf>,
    /// Its text comes from another machine.
    pub away: bool,
    pub activity: Display,
    pub note: String,
    pub depth: usize,
    pub windows: u32,
}

impl Session {
    pub fn label(&self) -> &str {
        if self.title.is_empty() {
            &self.name
        } else {
            &self.title
        }
    }
}

// Older workbenches requested a random name. Keep existing sessions alive
// under their original names and give them a short local label.
pub(crate) fn display_name(s: &wire::SessionInfo) -> String {
    if s.name
        .strip_prefix("shell-")
        .is_some_and(|key| key.len() == 12 && key.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        format!("Shell {}", s.id)
    } else {
        clean(&s.name)
    }
}

// Conversation records survive respawns. A foreground program or a current
// report identifies a live agent even when there is no transcript.
pub(crate) fn agent_program(s: &wire::SessionInfo) -> Option<String> {
    if let Some(program) = s.program.as_deref().and_then(|p| p.rsplit('/').next())
        && activity::agent(program)
    {
        Some(program.to_owned())
    } else if s
        .told
        .is_some_and(|t| t.by == wire::Teller::Hook || !s.agents.is_empty())
    {
        Some("Agent".into())
    } else {
        None
    }
}

fn work_title(s: &wire::SessionInfo) -> String {
    let note = s.status.as_ref().map_or("", |a| a.note.trim());
    let title = s.title.trim();
    // Shell prompts often set a directory as the window title. Only promote
    // a program title when the foreground agent is known.
    let agent_title = s.program.as_deref().is_some_and(|program| {
        activity::agent(program)
            && !title.is_empty()
            && !title.eq_ignore_ascii_case("Claude Code")
            && !title.eq_ignore_ascii_case(program)
    });
    let hook = s.told.is_some_and(|t| t.by == wire::Teller::Hook);
    let text = if agent_title && (note.is_empty() || hook) {
        title
    } else {
        note
    };
    clean(text.lines().next().unwrap_or_default())
        .trim()
        .to_owned()
}

pub fn clean(s: &str) -> String {
    let harmful = |c: &char| c.is_control() || reorders(*c);
    s.chars().filter(|c| !harmful(c)).collect()
}

/// Characters that make a terminal show what follows in another order, so that
/// a name reads as another one. Right-to-left scripts do not need them.
pub fn reorders(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

pub(crate) fn connect() -> io::Result<Stream> {
    hello(crate::daemon::connect_existing()?)
}

pub(crate) fn connect_for_creation() -> io::Result<Stream> {
    hello(crate::daemon::connect_or_start()?)
}

pub(crate) fn hello(mut socket: Stream) -> io::Result<Stream> {
    let timeout = Some(Duration::from_secs(2));
    socket.set_read_timeout(timeout)?;
    socket.set_write_timeout(timeout)?;
    handshake(&mut socket)?;
    Ok(socket)
}

pub(crate) fn act(socket: &mut Stream, id: wire::SessionId, action: wire::Act) -> io::Result<()> {
    wire::write(socket, &Request::numbered(id, action))?;
    wire::write(socket, &Request::List)?;
    while !matches!(receive(socket)?, Notice::Sessions(_)) {}
    Ok(())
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
        Notice::Hello { version, .. } => Err(io::Error::other(other_protocol(version))),
        _ => Err(io::Error::other("Incompatible subline-terminal daemon")),
    }
}

/// The start of what `other_protocol` says.
const OTHER_PROTOCOL: &str = "The session service speaks protocol";

/// Two sentences: what is wrong, then what to do. Sessions survive both ways.
fn other_protocol(theirs: u32) -> String {
    let remedy = if theirs < wire::VERSION {
        "Run subline-terminal daemon restart from the same version as this slc"
    } else {
        "Install the slc of the same version as the service"
    };
    format!(
        "{OTHER_PROTOCOL} {theirs} and this slc {}. {remedy}. Sessions go on",
        wire::VERSION
    )
}

/// The parts of `error` to show in place of the list of sessions, when the
/// service runs and only its version is wrong.
pub fn wrong_version(error: &str) -> Option<Vec<String>> {
    error
        .starts_with(OTHER_PROTOCOL)
        .then(|| error.split(". ").map(str::to_owned).collect())
}

pub(crate) fn receive(socket: &mut impl io::Read) -> io::Result<Notice> {
    match wire::read(socket)? {
        Some(Notice::Error(reason)) => Err(io::Error::other(reason)),
        None => Err(io::Error::other("Disconnected")),
        Some(n) => Ok(n),
    }
}

/// A session to make. Its size follows the window that shows it.
#[derive(Default)]
pub struct Start<'a> {
    /// None leaves the choice to the daemon. A taken name gets a number.
    pub name: Option<String>,
    /// A program and its arguments. Empty starts the user's shell.
    pub command: Vec<String>,
    /// `NAME=value` in addition to this process's own environment.
    pub vars: &'a [Vec<u8>],
}

/// Start a session in `root` and leave it running. Returns its number.
pub fn start(root: &Path, start: Start) -> io::Result<u64> {
    create_session(root, start, connect_for_creation)
}

fn create_session(
    root: &Path,
    start: Start,
    connect: impl FnOnce() -> io::Result<Stream>,
) -> io::Result<u64> {
    // The daemon falls back to HOME when a checkout disappears.
    if !root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Worktree unavailable: {}", root.display()),
        ));
    }
    let mut socket = connect()?;
    let mut vars = wire::env::SessionEnv::default().vars();
    // A service of slc starts sessions too, and its programs are no service.
    vars.retain(|var| {
        let name = var.split(|b| *b == b'=').next().unwrap_or_default();
        !service::VARS.iter().any(|v| v.as_bytes() == name)
    });
    replace_vars(&mut vars, start.vars);
    wire::write(&mut socket, &Request::Environment(vars))?;
    wire::write(
        &mut socket,
        &Request::New {
            name: start.name,
            size: Size {
                cols: 80,
                rows: 24,
                cell_width: 8,
                cell_height: 16,
            },
            cwd: Some(root.to_owned()),
            command: start.command,
        },
    )?;
    let Notice::Attached { name } = receive(&mut socket)? else {
        return Err(io::Error::other("Could not start the session"));
    };
    // Resolve the ID while attached so a rename or exit cannot silently
    // redirect us to another session that took the same name.
    wire::write(&mut socket, &Request::List)?;
    let id = attached_id(&mut socket, name)?;
    wire::write(&mut socket, &Request::Detach)?;
    Ok(id)
}

/// Add `NAME=value` entries in place of any with the same name.
pub(crate) fn replace_vars(vars: &mut Vec<Vec<u8>>, new: &[Vec<u8>]) {
    let name = |var: &[u8]| var.split(|&b| b == b'=').next().map(<[u8]>::to_vec);
    let names: HashSet<_> = new.iter().map(|v| name(v)).collect();
    vars.retain(|v| !names.contains(&name(v)));
    // The last of several with one name counts, as in a shell.
    let mut seen = HashSet::new();
    let last = new.iter().rev().filter(|v| seen.insert(name(v)));
    let mut last: Vec<_> = last.cloned().collect();
    last.reverse();
    vars.extend(last);
}

fn attached_id(socket: &mut impl io::Read, mut name: String) -> io::Result<u64> {
    loop {
        match receive(socket)? {
            Notice::Attached { name: new } => name = new,
            Notice::Exited(_) => return Err(io::Error::other("The session ended at once")),
            Notice::Sessions(list) => {
                return list
                    .into_iter()
                    .find(|s| s.name == name && s.ended.is_none() && s.attached > 0)
                    .map(|s| s.id.0)
                    .ok_or_else(|| io::Error::other("The session is unavailable"));
            }
            _ => {}
        }
    }
}

type Snapshot = Vec<wire::SessionInfo>;

pub(crate) fn list(socket: &mut Stream) -> io::Result<Snapshot> {
    wire::write(socket, &Request::List)?;
    match receive(socket)? {
        Notice::Sessions(list) => Ok(list),
        _ => Err(io::Error::other("Expected a session list")),
    }
}

#[derive(Default)]
struct Inbox {
    workers: Vec<Worker>,
    latest: Option<Result<Snapshot, String>>,
    ended: HashSet<u64>,
    closed: HashSet<u64>,
    roots: ports::Roots,
    listeners: HashMap<ports::Process, Vec<u16>>,
    changed: bool,
}

impl Inbox {
    fn refresh(
        &mut self,
        roots: &ports::Roots,
        mut listeners: HashMap<ports::Process, Vec<u16>>,
        gone: HashSet<ports::Process>,
    ) {
        for (id, root) in roots {
            if self.roots.get(id) != Some(root) {
                continue;
            }
            let ports = listeners.remove(root);
            if gone.contains(root) {
                self.roots.remove(id);
                self.changed = true;
            }
            if self.listeners.get(root) != ports.as_ref() {
                self.changed = true;
                if let Some(ports) = ports {
                    self.listeners.insert(*root, ports);
                } else {
                    self.listeners.remove(root);
                }
            }
        }
    }

    fn publish(
        &mut self,
        mut list: Snapshot,
        own: Option<wire::SessionId>,
        mut roots: ports::Roots,
    ) {
        // The daemon can publish an exit just once, then immediately drop the row.
        list.retain(|s| {
            if s.ended.is_some() {
                self.ended.insert(s.id.0);
                // A signal can be the start of a shutdown.
                let code = s.ended.as_ref().and_then(|e| e.code);
                if code.is_some_and(|code| code < 128) {
                    self.closed.insert(s.id.0);
                }
                return false;
            }
            let visible = Some(s.id) != own && !is_workbench(&s.name, s.program.as_deref());
            if !visible {
                roots.remove(&s.id.0);
            }
            visible
        });
        if self.roots != roots {
            let current: HashSet<_> = roots.values().copied().collect();
            self.listeners.retain(|p, _| current.contains(p));
            self.roots = roots;
        }
        self.latest = Some(Ok(list));
    }
}

pub struct Update {
    pub workers: Vec<Worker>,
    pub rows: Vec<Session>,
    pub ended: HashSet<u64>,
    /// Those of the ended ones whose program ended by itself.
    pub closed: HashSet<u64>,
}

#[derive(Default)]
pub struct Feed {
    inbox: Arc<Mutex<Inbox>>,
    expires: Option<(u64, Snapshot)>,
}
impl Feed {
    pub fn start() -> Self {
        let feed = Self::default();
        let inbox = Arc::downgrade(&feed.inbox);
        thread::spawn(move || {
            let minimum = Duration::from_secs(3);
            let mut delay = minimum;
            loop {
                thread::sleep(delay);
                let Some(inbox) = inbox.upgrade() else { break };
                delay = minimum;
                let roots = inbox.lock().unwrap().roots.clone();
                if !roots.is_empty() {
                    let started = std::time::Instant::now();
                    let listeners = ports::scan(&roots);
                    let gone = roots
                        .values()
                        .filter(|p| !listeners.contains_key(p) && !p.current())
                        .copied()
                        .collect();
                    inbox.lock().unwrap().refresh(&roots, listeners, gone);
                    // Leave expensive trees idle for at least nine scan durations.
                    delay = minimum.max(started.elapsed() * 9);
                }
            }
        });
        let publisher = Self {
            inbox: feed.inbox.clone(),
            expires: None,
        };
        thread::spawn(move || {
            loop {
                if let Err(error) = publisher.subscribe() {
                    {
                        let mut inbox = publisher.inbox.lock().unwrap();
                        inbox.roots.clear();
                        inbox.listeners.clear();
                        inbox.latest = Some(Err(clean(&error.to_string())));
                    }
                    thread::sleep(Duration::from_secs(3));
                }
            }
        });
        feed
    }
    pub fn latest(&mut self) -> Option<Result<Update, String>> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.at(now)
    }

    fn at(&mut self, now: u64) -> Option<Result<Update, String>> {
        let mut inbox = self.inbox.lock().unwrap();
        let list = match inbox.latest.take() {
            Some(Ok(list)) => list,
            Some(Err(e)) => {
                self.expires = None;
                return Some(Err(e));
            }
            None if inbox.changed || self.expires.as_ref()?.0 <= now => self.expires.take()?.1,
            None => return None,
        };
        let ended = std::mem::take(&mut inbox.ended);
        let closed = std::mem::take(&mut inbox.closed);
        let workers = inbox.workers.clone();
        inbox.changed = false;
        let roots = inbox.roots.clone();
        let listeners = inbox.listeners.clone();
        drop(inbox);
        let display = activity::project(&list, Some(now));
        let names: std::collections::HashMap<_, _> =
            list.iter().map(|s| (s.id, display_name(s))).collect();
        let mut deadline = (!roots.is_empty()).then_some(u64::MAX);
        let rows = list
            .iter()
            .map(|s| {
                let activity = display[&s.id];
                if s.status.is_none() && activity.own == Some(State::Working) {
                    let until = s.active_ms.saturating_add(activity::BUSY_MS);
                    deadline = Some(deadline.map_or(until, |d: u64| d.min(until)));
                }
                let note = if activity.source != s.id {
                    format!("← {}", names[&activity.source])
                } else {
                    s.status
                        .as_ref()
                        .map(|a| clean(&a.note))
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| clean(&s.title))
                };
                let root = roots.get(&s.id.0);
                Session {
                    id: s.id.0,
                    identity: root.and_then(|p| p.identity()),
                    ports: root
                        .and_then(|p| listeners.get(p))
                        .cloned()
                        .unwrap_or_default(),
                    parent: s.parent.map(|p| p.0),
                    name: names[&s.id].clone(),
                    agent_program: agent_program(s),
                    agents: s.agents.clone(),
                    title: work_title(s),
                    dir: s.dir.as_ref().or(s.cwd.as_ref()).map(PathBuf::from),
                    away: matches!(s.program.as_deref(), Some("ssh" | "mosh" | "mosh-client")),
                    activity,
                    note,
                    windows: s.attached,
                    depth: 0,
                }
            })
            .collect();
        self.expires = deadline.map(|d| (d, list));
        Some(Ok(Update {
            rows,
            ended,
            closed,
            workers,
        }))
    }
    fn subscribe(&self) -> io::Result<()> {
        let mut socket = connect()?;
        wire::write(&mut socket, &Request::Subscribe)?;
        socket.set_read_timeout(None)?;
        let own = wire::env::own_session();
        // Session IDs are scoped to this daemon connection.
        let mut workers = Workers::default();
        loop {
            let Notice::Sessions(mut list) = receive(&mut socket)? else {
                continue;
            };
            let members = exclude_workers(&mut list, &mut workers);
            let roots = ports::roots(&socket, &list);
            let mut inbox = self.inbox.lock().unwrap();
            inbox.workers = members;
            inbox.publish(list, own, roots);
        }
    }
}

pub(crate) const WORKER_PREFIX: &str = "slc-worker-R";

pub(crate) fn worker_name(name: &str) -> bool {
    // The daemon appends a numeric suffix on a name collision.
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    name.strip_prefix(WORKER_PREFIX)
        .or_else(|| name.strip_prefix("slc-member-R"))
        .is_some_and(|run| {
            run.split_once('-')
                .map_or_else(|| number(run), |(id, suffix)| number(id) && number(suffix))
        })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    pub id: u64,
    pub parent: u64,
    pub name: String,
}

#[derive(Default)]
pub(crate) struct Workers {
    runs: HashSet<wire::SessionId>,
    hidden: HashSet<wire::SessionId>,
}

// Remove whole worker subtrees before projecting activity, history or ports.
// Remember live descendants across renames and the exit of their supervisor.
pub(crate) fn exclude_workers(list: &mut Snapshot, workers: &mut Workers) -> Vec<Worker> {
    workers.runs = list
        .iter()
        .filter(|s| worker_name(&s.name) || workers.runs.contains(&s.id))
        .map(|s| s.id)
        .collect();
    let previous = &mut workers.hidden;
    let mut pending: Vec<_> = list
        .iter()
        .filter(|s| workers.runs.contains(&s.id) || previous.contains(&s.id))
        .map(|s| s.id)
        .collect();
    previous.clear();
    if pending.is_empty() {
        return Vec::new();
    }
    let mut children = HashMap::<_, Vec<_>>::new();
    for s in list.iter() {
        if let Some(parent) = s.parent {
            children.entry(parent).or_default().push(s.id);
        }
    }
    while let Some(id) = pending.pop() {
        if previous.insert(id)
            && let Some(group) = children.remove(&id)
        {
            pending.extend(group);
        }
    }
    // Only the linked run names go to Workspace. Never include their shell
    // children, reports, transcripts or attachment information.
    let mut members = Vec::new();
    list.retain(|s| {
        if workers.runs.contains(&s.id)
            && s.ended.is_none()
            && let Some(parent) = s.parent
        {
            members.push(Worker {
                id: s.id.0,
                parent: parent.0,
                name: display_name(s),
            });
        }
        !previous.contains(&s.id)
    });
    members
}

// A workbench must never offer another workbench as a terminal tab.
pub fn is_workbench(name: &str, program: Option<&str>) -> bool {
    name.starts_with("slc-view-")
        || program.is_some_and(|program| {
            matches!(program.rsplit('/').next(), Some("slc" | "subline-code"))
        })
}

// Open tabs keep their owner across directory changes in this window.
pub fn group(
    roots: &[PathBuf],
    sessions: &[Session],
    tabs: impl Iterator<Item = (u64, usize)>,
) -> Vec<Vec<Session>> {
    let pinned: HashMap<_, _> = tabs.collect();
    let owners: HashMap<_, _> = sessions
        .iter()
        .filter_map(|s| {
            if let Some(&owner) = pinned.get(&s.id) {
                return Some((s.id, owner));
            }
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
        let err = create_session(&dir.path().join("gone"), Start::default(), || {
            panic!("unexpected connection")
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn a_projects_variable_replaces_the_inherited_one() {
        let list = |vars: &[&str]| vars.iter().map(|v| v.as_bytes().to_vec()).collect();
        let mut vars: Vec<Vec<u8>> = list(&["A=1", "AB=2", "C=x=y"]);
        let new: Vec<_> = list(&["A=2", "A=3", "D="]);
        replace_vars(&mut vars, &new);
        let expected: Vec<Vec<u8>> = list(&["AB=2", "C=x=y", "A=3", "D="]);
        assert_eq!(vars, expected);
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
        let error = handshake(&mut peer).unwrap_err().to_string();
        assert!(wrong_version(&error).is_some(), "{error}");
        assert!(matches!(
            wire::read::<Request>(&mut peer).unwrap(),
            Some(Request::Hello {
                version: wire::VERSION
            })
        ));
        assert!(peer.is_empty());
    }

    #[test]
    fn another_version_of_the_service_is_told_with_the_side_to_update() {
        let older = other_protocol(wire::VERSION - 1);
        assert!(older.contains("daemon restart"), "{older}");
        let newer = other_protocol(wire::VERSION + 1);
        assert!(newer.contains("Install the slc"), "{newer}");
        assert_eq!(wrong_version(&older).unwrap().len(), 3);
        assert_eq!(wrong_version("Connection refused (os error 111)"), None);
    }

    fn entry(
        id: u64,
        parent: Option<u64>,
        program: Option<&str>,
        reported: Option<wire::Activity>,
    ) -> wire::SessionInfo {
        wire::SessionInfo {
            parent: parent.map(wire::SessionId),
            program: program.map(str::to_owned),
            status: reported.map(|state| wire::Status {
                state,
                note: "own report".into(),
                since_ms: 100,
            }),
            active_ms: 1000,
            ..wire::SessionInfo::named(wire::SessionId(id), format!("job-{id}"))
        }
    }

    #[test]
    fn creation_follows_rename_and_refuses_a_reused_name_after_exit() {
        let mut original = entry(5, None, None, None);
        original.attached = 1;
        let mut replacement = entry(9, None, None, None);
        replacement.attached = 1;
        replacement.name = "abel".into();
        for exited in [true, false] {
            let mut peer = std::collections::VecDeque::new();
            let change = if exited {
                Notice::Exited(wire::Exit { code: Some(0) })
            } else {
                Notice::Attached {
                    name: original.name.clone(),
                }
            };
            wire::write(&mut peer, &change).unwrap();
            wire::write(
                &mut peer,
                &Notice::Sessions(vec![replacement.clone(), original.clone()]),
            )
            .unwrap();
            let id = attached_id(&mut peer, "abel".into());
            if exited {
                assert!(id.is_err());
            } else {
                assert_eq!(id.unwrap(), 5);
            }
        }
    }

    #[test]
    fn titles_use_the_sessions_own_work_and_ignore_shell_prompts() {
        let mut lead = entry(1, None, None, None);
        lead.name = "shell-012345abcdef".into();
        lead.title = "user@host: ~/src".into();
        assert_eq!(display_name(&lead), "Shell 1");
        assert!(work_title(&lead).is_empty());
        lead.name = "shell-tests".into();
        assert_eq!(display_name(&lead), "shell-tests");
        lead.program = Some("aider".into());
        lead.title = "Review tabs".into();
        assert_eq!(work_title(&lead), "Review tabs");
        lead.status = Some(wire::Status {
            state: wire::Activity::Busy,
            note: "  탭 수정\nsecond line".into(),
            since_ms: 1,
        });
        let mut feed = Feed::default();
        feed.inbox.lock().unwrap().latest = Some(Ok(vec![
            lead,
            entry(2, Some(1), None, Some(wire::Activity::Waiting)),
        ]));
        let rows = feed.at(1000).unwrap().unwrap().rows;
        assert_eq!(rows[0].title, "탭 수정");
        assert_eq!(rows[0].note, "← job-2");
    }

    #[test]
    fn workspace_identifies_foreground_agents_without_a_transcript() {
        let mut feed = Feed::default();
        let agent = entry(1, None, Some("aider"), None);
        let mut shell = entry(2, None, Some("sh"), None);
        shell.agents.push(wire::Agent {
            transcript: Some("old".into()),
            resume: None,
            cwd: None,
            at_ms: 0,
        });
        feed.inbox
            .lock()
            .unwrap()
            .publish(vec![agent, shell], None, ports::Roots::new());
        let rows = feed.at(1000).unwrap().unwrap().rows;
        assert_eq!(rows[0].agent_program.as_deref(), Some("aider"));
        assert!(rows[1].agent_program.is_none());
    }

    #[test]
    fn worker_waits_and_descendants_never_change_the_leads_activity() {
        use wire::Activity::*;
        let lead = entry(1, None, None, Some(Done));
        let mut worker = entry(2, Some(1), Some("codex"), Some(Waiting));
        worker.name = "slc-worker-R12-1".into();
        let mut child = entry(3, Some(2), Some("sh"), Some(Error));
        child.dir = Some("/other".into());
        let mut user = entry(4, None, None, None);
        user.name = "slc-worker-Research".into();
        let mut orphan = entry(5, None, None, Some(Waiting));
        orphan.name = "slc-member-R42".into();
        let mut workers = Workers::default();
        let mut list = vec![child.clone(), lead, worker.clone(), orphan, user];
        let members = exclude_workers(&mut list, &mut workers);
        assert_eq!(
            members,
            [Worker {
                id: 2,
                parent: 1,
                name: "slc-worker-R12-1".into()
            }]
        );
        let mut feed = Feed::default();
        feed.inbox
            .lock()
            .unwrap()
            .publish(list, None, ports::Roots::new());
        let rows = feed.at(1000).unwrap().unwrap().rows;
        assert_eq!(rows.iter().map(|s| s.id).collect::<Vec<_>>(), [1, 4]);
        assert_eq!(rows[0].activity.state, Some(State::Done));
        assert_eq!(rows[0].note, "own report");

        worker.name = "renamed".into();
        let mut list = vec![child.clone(), worker];
        assert_eq!(exclude_workers(&mut list, &mut workers)[0].name, "renamed");
        assert!(list.is_empty());
        child.parent = None;
        let mut list = vec![child];
        exclude_workers(&mut list, &mut workers);
        assert!(list.is_empty());
        exclude_workers(&mut list, &mut workers);
        assert!(workers.hidden.is_empty() && workers.runs.is_empty());
    }

    #[test]
    fn terminal_exit_survives_coalescing_and_filters_do_not_imply_exit() {
        let mut feed = Feed::default();
        let mut old = entry(1, None, None, None);
        old.ended = Some(wire::Exit { code: Some(0) });
        let mut replacement = entry(2, None, None, None);
        replacement.name = old.name.clone();
        let workbench = entry(3, None, Some("slc"), None);
        let mut inbox = feed.inbox.lock().unwrap();
        inbox.publish(vec![old], None, ports::Roots::new());
        inbox.publish(vec![replacement, workbench], None, ports::Roots::new());
        drop(inbox);
        let update = feed.at(1000).unwrap().unwrap();
        assert_eq!(update.ended, [1].into());
        assert_eq!(update.closed, [1].into());
        assert_eq!(update.rows.len(), 1);
        assert_eq!(update.rows[0].id, 2);
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn a_quiet_session_refreshes_and_discards_late_listener_results() {
        let mut feed = Feed::default();
        let root = ports::Process::read(std::process::id()).unwrap();
        let roots = ports::Roots::from([(1, root)]);
        let mut session = entry(1, None, None, None);
        session.pid = Some(std::process::id());
        feed.inbox
            .lock()
            .unwrap()
            .publish(vec![session.clone()], None, roots.clone());
        let row = feed.at(1).unwrap().unwrap().rows.remove(0);
        assert_eq!(row.identity, root.identity());
        assert!(row.ports.is_empty());
        let refresh = |feed: &Feed, ports| {
            feed.inbox.lock().unwrap().refresh(
                &roots,
                HashMap::from([(root, ports)]),
                HashSet::new(),
            );
        };
        refresh(&feed, vec![8080]);
        assert_eq!(feed.at(2).unwrap().unwrap().rows[0].ports, [8080]);
        refresh(&feed, vec![8080]);
        assert!(feed.at(3).is_none());
        refresh(&feed, vec![]);
        assert!(feed.at(4).unwrap().unwrap().rows[0].ports.is_empty());
        session.pid = None;
        feed.inbox
            .lock()
            .unwrap()
            .publish(vec![session], None, ports::Roots::new());
        refresh(&feed, vec![8080]);
        let row = feed.at(5).unwrap().unwrap().rows.remove(0);
        assert_eq!(row.identity, None);
        assert!(row.ports.is_empty());
    }

    #[test]
    fn a_quiet_agent_expires_even_without_another_daemon_update() {
        let mut feed = Feed::default();
        let lead = entry(1, None, None, Some(wire::Activity::Done));
        let agent = entry(2, Some(1), Some("aider"), None);
        feed.inbox.lock().unwrap().latest = Some(Ok(vec![lead, agent]));
        let rows = feed.at(1000).unwrap().unwrap().rows;
        assert_eq!(rows[0].activity.state, Some(State::Working));
        assert_eq!(rows[0].note, "← job-2");
        assert_eq!(rows[0].activity.counted(), None);
        assert_eq!(rows[1].activity.counted(), Some(State::Working));
        assert!(feed.at(3999).is_none());
        let quiet = feed.at(4000).unwrap().unwrap().rows;
        assert_eq!(quiet[0].activity.state, Some(State::Done));
        assert_eq!(quiet[0].note, "own report");
        assert_eq!(quiet[1].activity.state, Some(State::Idle));
        assert!(feed.at(5000).is_none());
    }

    #[test]
    fn waiting_has_one_owner_and_lingers_only_while_its_source_is_live() {
        use wire::Activity::*;
        let mut feed = Feed::default();
        let lead = entry(1, None, None, Some(Done));
        let worker = entry(2, Some(1), None, Some(Busy));
        let question = entry(3, Some(2), None, Some(Waiting));
        let monitor = entry(4, Some(1), Some("make"), None);
        let failed = entry(5, Some(1), None, Some(Error));
        let mut show = |list| {
            feed.inbox.lock().unwrap().latest = Some(Ok(list));
            feed.at(1000).unwrap().unwrap().rows
        };
        let rows = show(vec![
            lead.clone(),
            worker.clone(),
            question,
            monitor.clone(),
            failed.clone(),
        ]);
        assert_eq!(rows[0].note, "← job-3");
        assert_eq!(rows[0].activity.state, Some(State::Waiting));
        assert_eq!(
            rows.iter()
                .filter(|s| s.activity.counted() == Some(State::Waiting))
                .count(),
            1
        );
        assert_eq!(
            show(vec![lead.clone(), failed, worker.clone()])[0]
                .activity
                .state,
            Some(State::Error)
        );
        assert_eq!(
            show(vec![lead.clone(), worker, monitor.clone()])[0]
                .activity
                .state,
            Some(State::Working)
        );
        assert_eq!(
            show(vec![lead.clone(), monitor])[0].activity.state,
            Some(State::Monitoring)
        );
        assert_eq!(
            show(vec![lead, entry(2, Some(1), None, None)])[0]
                .activity
                .state,
            Some(State::Done)
        );
    }

    fn row(id: u64, parent: Option<u64>, dir: &str) -> Session {
        Session {
            id,
            identity: None,
            ports: vec![],
            parent,
            dir: Some(dir.into()),
            name: id.to_string(),
            agent_program: None,
            away: false,
            agents: vec![],
            title: String::new(),
            note: String::new(),
            activity: Display::direct(wire::SessionId(id), None),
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
            std::iter::empty(),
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
