//! The room an open session has left: how full its context is, the usage limit
//! it stopped at, and whether it goes on by itself after that.
use super::*;

use crate::{
    after_limit::{Entry, State, Store, clock},
    background::{Job, Pace},
    pages::short,
    transcript::{
        Kind,
        last::{self, Context, End, Stamp},
    },
    ui::{Layout, cut, row},
};
use ratatui::{Frame, layout::Rect, style::Stylize};
use std::{collections::HashMap, path::PathBuf, time::Duration};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RoomAction {
    /// Go on after a limit, or no longer, for this session.
    Continue(u64),
}

struct Seen {
    path: PathBuf,
    stamp: Stamp,
    end: End,
}

pub struct Room {
    /// None in tests, which must not see the user's own.
    dir: Option<PathBuf>,
    seen: HashMap<u64, Seen>,
    entries: Vec<Entry>,
    /// Sessions to turn it on or off for, with their processes.
    wanted: Vec<(u64, String)>,
}

impl Default for Room {
    fn default() -> Self {
        let dir = || crate::tasks::state_dir().ok();
        Self {
            dir: (!cfg!(test)).then(dir).flatten(),
            seen: HashMap::new(),
            entries: vec![],
            wanted: vec![],
        }
    }
}

/// The active tab, when its session has a record that slc can read.
fn session(app: &App) -> Option<u64> {
    let w = app.trees.get(app.selected)?;
    match w.page()? {
        Page::Terminal(id) => can(app, *id).then_some(*id),
        _ => None,
    }
}

/// The record of a session, when its agent writes there how full its context is.
fn record(session: &crate::sessions::Session) -> Option<(PathBuf, Kind)> {
    let record = session.record()?.readable()?;
    last::tells(record.1).then_some(record)
}

/// Whether the session tells about its limits.
pub fn can(app: &App, id: u64) -> bool {
    let session = app.trees.get(app.selected).and_then(|w| w.session(id));
    session.is_some_and(|s| s.identity.is_some() && !s.away && record(s).is_some())
}

/// The words for turning it on or off in a menu.
pub fn title(app: &App, id: u64) -> &'static str {
    match app.room.entry(app.current().session(id)) {
        Some(e) if e.active() => "Do not continue after a limit",
        _ => CONTINUE.name,
    }
}

pub const CONTINUE: Command = Command {
    id: "window.continue-after-limit",
    name: "Continue after a usage limit",
    place: crate::keys::Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| session(app).map(|id| Action::Room(RoomAction::Continue(id))),
    available: |app| session(app).is_some(),
};

impl RoomAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        let Self::Continue(id) = self;
        let identity = app.current().session(id).and_then(|s| s.identity.clone());
        app.room
            .wanted
            .extend(identity.map(|identity| (id, identity)));
        Ok(())
    }
}

fn percent(context: Context) -> Option<u64> {
    let size = context.size.filter(|size| *size > 0)?;
    Some((context.tokens * 100 + size / 2) / size)
}

/// From the longest to the shortest way to say it.
fn figures(context: Context) -> Vec<String> {
    let tokens = short(context.tokens);
    match (context.size, percent(context)) {
        (Some(size), Some(used)) => vec![
            format!("Context {used}% · {tokens} of {}", short(size)),
            format!("Context {used}%"),
            format!("{used}%"),
        ],
        _ => vec![format!("Context {tokens} tokens"), tokens],
    }
}

impl Room {
    fn entry(&self, session: Option<&crate::sessions::Session>) -> Option<&Entry> {
        let identity = session?.identity.as_deref()?;
        self.entries.iter().find(|e| e.process == identity)
    }

    /// The button about going on, and whether it stands out.
    fn button(&self, app: &App, id: u64) -> Option<(Vec<String>, bool)> {
        let resets = self.seen.get(&id).and_then(|s| s.end.resets);
        let Some(entry) = self.entry(app.current().session(id)) else {
            let at = clock(resets?);
            return Some((
                vec![
                    format!("Limit until {at} · Continue then"),
                    format!("Continue {at}?"),
                ],
                true,
            ));
        };
        let words = |long: String, brief: &str| vec![long, brief.to_owned()];
        Some(match entry.state {
            State::On => (
                words("Continues after a limit  ×".into(), "Continues ×"),
                false,
            ),
            State::Waiting(at) => {
                let at = clock(at);
                (vec![format!("Continues {at}  ×"), format!("{at} ×")], false)
            }
            State::Sent(at) => (
                words(format!("Continued {}  ×", clock(at)), "Continued ×"),
                false,
            ),
            State::GaveUp => (
                words("Not continued, gave up  ×".into(), "Gave up ×"),
                false,
            ),
        })
    }
}

/// At the right of the line above the session. Returns what is left of it.
pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, id: u64, line: Rect) -> Rect {
    // The name of the session stays readable.
    const NAME: u16 = 14;
    let p = crate::theme::get();
    let fits = |texts: Vec<String>, line: Rect| {
        let room = line.width.saturating_sub(NAME);
        texts.into_iter().find(|t| t.width() as u16 + 2 <= room)
    };
    let mut line = line;
    if let Some((texts, strong)) = app.room.button(app, id)
        && let Some(text) = fits(texts, line)
    {
        let width = text.width() as u16 + 2;
        let area = cut(line, line.width - width, width);
        layout.button(
            f,
            area,
            &text,
            strong,
            Action::Room(RoomAction::Continue(id)),
        );
        line = cut(line, 0, line.width - width - 1);
    }
    if let Some(context) = app.room.seen.get(&id).and_then(|s| s.end.context)
        && let Some(text) = fits(figures(context), line)
    {
        let width = text.width() as u16 + 1;
        let ink = match percent(context) {
            Some(90..) => p.red,
            Some(75..) => p.gold,
            _ => p.muted,
        };
        row(f, cut(line, line.width - width, width), 0, text.fg(ink));
        line = cut(line, 0, line.width - width - 1);
    }
    line
}

struct Request {
    id: u64,
    path: PathBuf,
    kind: Kind,
    seen: Option<Stamp>,
}

pub struct RoomJob {
    dir: PathBuf,
    requests: Vec<Request>,
    wanted: Vec<(u64, String)>,
}

pub struct Reply {
    /// The open sessions, with what is new.
    open: Vec<(u64, Option<Seen>)>,
    /// The size of a context, from the status line of its agent.
    sizes: HashMap<u64, u64>,
    entries: Vec<Entry>,
    done: usize,
    error: Option<String>,
}

impl Job for RoomJob {
    type Reply = Reply;
    const PACE: Pace = Pace {
        least: Duration::from_secs(2),
        most: Duration::from_secs(10),
    };

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let panes = app.layout.geometry.panes.iter();
        let requests: Vec<_> = panes
            .filter_map(|pane| {
                let Page::Terminal(id) = w.tabs.get(pane.tab)?.page else {
                    return None;
                };
                let (path, kind) = record(w.session(id).filter(|s| !s.away)?)?;
                let seen = app.room.seen.get(&id).filter(|s| s.path == path);
                Some(Request {
                    id,
                    seen: seen.map(|s| s.stamp),
                    path,
                    kind,
                })
            })
            .collect();
        let wanted = app.room.wanted.clone();
        (!requests.is_empty() || !wanted.is_empty()).then_some(Self {
            dir: app.room.dir.clone()?,
            requests,
            wanted,
        })
    }

    fn urgent(app: &App) -> bool {
        !app.room.wanted.is_empty()
    }

    fn read(self) -> Reply {
        let store = Store::at(&self.dir);
        let mut error = None;
        for (id, process) in &self.wanted {
            // One that is done goes away with the first press.
            let result = match store.off(process) {
                Ok(true) => Ok(()),
                Ok(false) => store
                    .on(|s| {
                        let now = || crate::ports::Process::read(s.pid?)?.identity();
                        s.id.0 == *id && now().as_ref() == Some(process)
                    })
                    .map(drop),
                Err(e) => Err(e),
            };
            error = result.err().or(error);
        }
        // It may have been killed.
        let _ = store.ensure();
        let sizes = crate::usage::context_sizes(&self.dir);
        let size = |r: &Request| Some((r.id, *sizes.get(r.path.file_stem()?.to_str()?)?));
        Reply {
            sizes: self.requests.iter().filter_map(size).collect(),
            open: self
                .requests
                .into_iter()
                .map(|r| {
                    let new = last::read(&r.path, r.kind, r.seen).ok().flatten();
                    let path = r.path;
                    (r.id, new.map(|(stamp, end)| Seen { path, stamp, end }))
                })
                .collect(),
            entries: store.list().unwrap_or_default(),
            done: self.wanted.len(),
            error,
        }
    }

    fn apply(reply: Reply, app: &mut App) -> bool {
        let mut changed = app.room.entries != reply.entries || reply.error.is_some();
        app.room.entries = reply.entries;
        app.room.wanted.drain(..reply.done);
        if reply.error.is_some() {
            app.error = reply.error;
        }
        let open: Vec<_> = reply.open.iter().map(|(id, _)| *id).collect();
        app.room.seen.retain(|id, _| open.contains(id));
        for (id, new) in reply.open {
            changed |= new.is_some();
            app.room.seen.extend(new.map(|new| (id, new)));
        }
        for (id, size) in reply.sizes {
            let seen = app.room.seen.get_mut(&id);
            if let Some(context) = seen.and_then(|s| s.end.context.as_mut())
                && context.size != Some(size)
            {
                context.size = Some(size);
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn a_figure_is_a_share_only_when_the_size_is_known() {
        let context = |tokens, size| Context { tokens, size };
        let words = figures(context(82_400, Some(258_000)));
        assert_eq!(words[0], "Context 32% · 82k of 258k");
        assert_eq!(figures(context(1_249_000, None))[0], "Context 1.2M tokens");
    }

    #[test]
    fn the_line_above_a_session_says_what_is_left_and_what_follows() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![temp.path().into()]).unwrap();
        let mut session = session_row(7, None, temp.path());
        session.identity = Some("9:boot:1".into());
        session.agents.push(subline_terminal_proto::Agent {
            transcript: Some("/x/projects/-w/00000000-0000-4000-8000-000000000001.jsonl".into()),
            resume: Some("claude --resume 00000000-0000-4000-8000-000000000001".into()),
            cwd: None,
            at_ms: 0,
        });
        let w = app.current_mut();
        w.sessions = vec![session];
        w.open(Page::Terminal(7));
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "{}\n").unwrap();
        let (stamp, _) = last::read(file.path(), Kind::Claude, None)
            .unwrap()
            .unwrap();
        let end = End {
            context: Some(Context {
                tokens: 80,
                size: Some(100),
            }),
            resets: Some(4_000_000_000),
        };
        let seen = Seen {
            path: file.path().into(),
            stamp,
            end,
        };
        app.room.seen.insert(7, seen);
        let toggle = Action::Room(RoomAction::Continue(7));
        for (width, height) in [(140, 30), (100, 26), (44, 10)] {
            let text = crate::testing::screen(&mut app, width, height).join("\n");
            let area = app.layout.screen;
            assert!(visible(&app, area, toggle) || width == 44, "{text}");
            assert!(text.contains("80%") || width == 44, "{text}");
        }
        assert_eq!(title(&app, 7), CONTINUE.name);
        assert_eq!((CONTINUE.action)(&app), Some(toggle));
        RoomAction::Continue(7).run(&mut app).unwrap();
        assert_eq!(app.room.wanted, [(7, "9:boot:1".to_owned())]);
        // The records of other agents say nothing about it.
        let agent = &mut app.current_mut().sessions[0].agents[0];
        agent.transcript = Some("/x/.gemini/tmp/w/chats/session-1.json".into());
        agent.resume = Some("gemini --resume 00000000-0000-4000-8000-000000000001".into());
        assert!(!can(&app, 7));
    }
}
