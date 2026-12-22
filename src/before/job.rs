//! Note what is open, and find out what was.
use super::{
    Before, Entry, Key, SCREENS, Spot,
    store::{Contents, Seen, change, screens},
};
use crate::tasks::observe::now;
use crate::{
    App,
    background::{Job, Pace},
    layout_store::Place,
    ports, sessions,
    settings::Preferences,
};
use std::{
    collections::HashSet,
    io,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Act, Notice, Request, SessionId, Stream};

/// How often the screens are looked at, and how much of each is kept.
const SCREEN_EVERY: Duration = Duration::from_secs(15);
const SCREEN_ROWS: u16 = 200;
const SCREEN_BYTES: usize = 64 * 1024;
const SCREEN_COUNT: usize = 60;

pub struct NoteJob {
    state: PathBuf,
    /// Their daemon is filled in once it is known.
    here: Vec<Entry>,
    closed: HashSet<u64>,
    places: Vec<(PathBuf, Place)>,
    screens: bool,
}

pub type Reply = io::Result<Before>;

/// The socket's file tells one daemon from the next. A session number and a
/// path do not.
pub(super) fn daemon(socket: &Path) -> io::Result<String> {
    let meta = socket.metadata()?;
    if !meta.file_type().is_socket() {
        return Err(io::Error::other("Expected a socket"));
    }
    Ok(format!(
        "{}-{}-{}-{}",
        meta.dev(),
        meta.ino(),
        meta.ctime(),
        meta.ctime_nsec()
    ))
}

struct Live {
    socket: Stream,
    daemon: String,
    alive: Vec<(u64, Option<String>)>,
}

/// None when no daemon runs. Its answer and its name belong together only when
/// the name is the same before and after.
fn live() -> io::Result<Option<Live>> {
    let ended = |e: &io::Error| {
        matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
        )
    };
    let path = crate::daemon::path()?;
    let before = match daemon(&path) {
        Ok(name) => name,
        Err(e) if ended(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut socket = match crate::daemon::connect_existing() {
        Ok(socket) => sessions::hello(socket)?,
        Err(e) if ended(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    wire::write(&mut socket, &Request::List)?;
    let list = loop {
        if let Notice::Sessions(list) = sessions::receive(&mut socket)? {
            break list;
        }
    };
    if daemon(&path)? != before {
        return Err(io::Error::other("The daemon changed meanwhile"));
    }
    let roots = ports::roots(&socket, &list);
    let running = list.iter().filter(|s| s.ended.is_none());
    let alive = running
        .map(|s| (s.id.0, roots.get(&s.id.0).and_then(|p| p.identity())))
        .collect();
    Ok(Some(Live {
        socket,
        daemon: before,
        alive,
    }))
}

/// The daemon and its sessions, as [`super::store::once_in`] needs them.
pub(super) fn running() -> io::Result<super::store::Running> {
    Ok(live()?.map(|l| (l.daemon, l.alive)))
}

fn last_rows(socket: &mut Stream, id: u64) -> io::Result<Option<String>> {
    let act = Act::Peek {
        offset: 0,
        rows: SCREEN_ROWS,
    };
    wire::write(socket, &Request::numbered(SessionId(id), act))?;
    let screen = loop {
        if let Notice::Peek { screen, .. } = sessions::receive(socket)? {
            break screen;
        }
    };
    Ok(screen.map(|screen| {
        let lines: Vec<_> = screen.lines().iter().map(|l| sessions::clean(l)).collect();
        let text = lines.join("\n");
        let text = text.trim_matches('\n');
        let mut start = text.len().saturating_sub(SCREEN_BYTES);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].to_owned()
    }))
}

impl NoteJob {
    pub(super) fn of(app: &App, state: PathBuf) -> Self {
        let mut here = vec![];
        let mut places = vec![];
        if !app.offline {
            for w in &app.trees {
                let open = |id| {
                    w.tabs
                        .iter()
                        .any(|t| matches!(t.page, crate::Page::Terminal(tab) if tab == id))
                };
                // Members of a team are their lead's to start.
                let own = w.sessions.iter().filter(|s| s.depth == 0 || open(s.id));
                here.extend(own.map(|s| Entry::of(s, &w.tree, "", now())));
                let place = Place::of(w);
                let noted = app.before.noted.get(&w.tree.root);
                // A new window without tabs has nothing to say.
                if noted != Some(&place) && (noted.is_some() || !w.tabs.is_empty()) {
                    places.push((w.tree.root.clone(), place));
                }
            }
        }
        Self {
            state,
            here,
            closed: app.closed.clone(),
            places,
            screens: app.preferences.on(&SCREENS),
        }
    }

    #[cfg(test)]
    pub fn to_save(&self) -> (&[Entry], &[(PathBuf, Place)]) {
        (&self.here, &self.places)
    }

    #[cfg(test)]
    pub fn places(&self) -> usize {
        self.places.len()
    }

    #[cfg(test)]
    pub fn for_test(state: PathBuf, here: Vec<Entry>, screens: bool) -> Self {
        Self {
            state,
            here,
            closed: HashSet::new(),
            places: vec![],
            screens,
        }
    }

    /// JSON cannot hold a path that is not UTF-8. Such a session or place is
    /// left out, and the others are still noted.
    pub(super) fn drop_unsaved(&mut self) {
        self.here.retain(|e| serde_json::to_vec(e).is_ok());
        self.places.retain(|p| serde_json::to_vec(p).is_ok());
    }

    pub(super) fn note(mut self) -> Reply {
        self.drop_unsaved();
        let mut live = live()?;
        let alive = live.as_ref().map(|l| l.alive.clone()).unwrap_or_default();
        let name = live.as_ref().map(|l| l.daemon.clone());
        // The window can still list the sessions of a daemon that is gone.
        self.here.retain_mut(|e| {
            e.key.daemon = name.clone().unwrap_or_default();
            e.identity.is_some() && alive.contains(&(e.key.id, e.identity.clone()))
        });
        if name.is_none() {
            self.places.clear();
        }
        let shown: Vec<_> = self.here.iter().map(|e| e.key.clone()).collect();
        let places = self.places.clone();
        let seen = Seen {
            daemon: name,
            here: self.here,
            alive,
            closed: self.closed,
            places: self.places,
            now: now(),
        };
        let (known, before) = change(&self.state, |all: &mut Contents| {
            all.update(seen);
            let known: HashSet<Key> = all
                .open
                .iter()
                .chain(&all.before)
                .map(|e| e.key.clone())
                .collect();
            // During a possible shutdown they are left for a later round.
            let stored = |(root, place): &(PathBuf, Place)| {
                let same = |s: &Spot| s.root == *root && s.place == *place;
                all.spots.iter().any(|s| s.daemon == all.daemon && same(s))
            };
            let noted = places.into_iter().filter(stored).collect();
            let before = Before {
                entries: all.before.clone(),
                spots: all.spots.clone(),
                noted,
            };
            (known, before)
        })?;
        if !self.screens {
            screens(&self.state, Vec::clear)?;
        } else if due() {
            let mut fresh = vec![];
            if let Some(live) = &mut live {
                for key in shown.into_iter().take(SCREEN_COUNT) {
                    // It can end meanwhile. The next round reads the others.
                    match last_rows(&mut live.socket, key.id) {
                        Ok(Some(text)) => fresh.push((key, text)),
                        Ok(None) => {}
                        Err(_) => break,
                    }
                }
            }
            screens(&self.state, |all| {
                fresh.sort();
                all.retain(|(key, _)| {
                    known.contains(key) && fresh.binary_search_by(|(k, _)| k.cmp(key)).is_err()
                });
                all.extend(fresh);
            })?;
        }
        Ok(before)
    }
}

fn due() -> bool {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    let due = last.is_none_or(|at| at.elapsed() >= SCREEN_EVERY);
    if due {
        *last = Some(Instant::now());
    }
    due
}

impl Job for NoteJob {
    type Reply = Reply;
    const PACE: Pace = Pace {
        least: Duration::from_secs(2),
        most: Duration::from_secs(8),
    };

    fn visible(app: &App) -> Option<Self> {
        // Another machine's sessions are not this one's to open again.
        let state = super::store::state().ok()?;
        if wire::remote::host().is_some() || app.reopening.is_some() {
            return None;
        }
        Some(Self::of(app, state))
    }

    fn read(mut self) -> Reply {
        // Another window can have turned it off since this one started.
        if let Ok(saved) = Preferences::load() {
            self.screens = saved.on(&SCREENS);
        }
        self.note()
    }

    fn apply(reply: Reply, app: &mut App) -> bool {
        match reply {
            Ok(mut before) => {
                if !app.offline {
                    let old = std::mem::take(&mut app.before.noted);
                    let new = std::mem::replace(&mut before.noted, old);
                    before.noted.extend(new);
                }
                let changed = app.before.entries != before.entries;
                app.before = before;
                app.before_failed = false;
                changed
            }
            Err(e) => {
                // Say it once. The next round tries again.
                let first = !app.before_failed && !app.offline;
                app.before_failed = true;
                if first {
                    let text = format!("Open sessions are not noted · {e}");
                    app.error = Some(sessions::clean(&text));
                }
                first
            }
        }
    }
}
