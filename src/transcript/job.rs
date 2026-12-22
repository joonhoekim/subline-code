//! Reads the records on screen away from the input thread.
use super::{
    Kind,
    reader::{self, Id, Line, Record},
    view::View,
    whole,
};
use crate::{
    App, Page,
    background::{Job, Pace},
};
use std::{
    io,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

/// How far behind the end a view may be before it starts over there.
const BEHIND: u64 = 4 * reader::STEP;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Want {
    /// Look for new lines, or read the end the first time.
    #[default]
    Follow,
    Older,
    Newer,
    Latest,
    /// Text in lower case, from the line at `from`.
    Find {
        query: String,
        from: u64,
        back: bool,
    },
    User {
        from: u64,
        back: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub id: Id,
    pub start: u64,
    pub end: u64,
}

pub struct Request {
    pub path: PathBuf,
    pub kind: Kind,
    pub have: Option<Range>,
    /// Whether the newest lines belong in the view.
    pub following: bool,
    pub want: Want,
    pub serial: u64,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, PartialEq)]
pub enum Change {
    None,
    Replace,
    /// The same record with other contents. The position stays.
    Refresh,
    Before,
    After,
}

#[derive(Debug)]
pub struct Loaded {
    pub change: Change,
    pub range: Range,
    pub lines: Vec<Line>,
    /// The file has complete lines after the range.
    pub more: bool,
    /// The line that was looked for.
    pub target: Option<u64>,
}

pub struct Reply {
    pub path: PathBuf,
    pub serial: u64,
    pub have: Option<Range>,
    pub result: Result<Loaded, String>,
}

impl Request {
    pub fn read(self) -> Reply {
        Reply {
            result: if self.kind.whole() {
                whole::load(&self)
            } else {
                self.load()
            }
            .map_err(|e| e.to_string()),
            path: self.path,
            serial: self.serial,
            have: self.have,
        }
    }

    fn load(&self) -> io::Result<Loaded> {
        let format = self.kind.format();
        let mut record = Record::open(&self.path)?;
        // A replaced or shortened file is another record.
        let have = self
            .have
            .filter(|h| h.id == record.id && h.end <= record.len);
        let known = have.is_some();
        let have = match (have, &self.want) {
            (Some(have), _) => have,
            // Nothing is loaded, and the place to look from is known.
            (None, Want::Find { from, .. }) => Range {
                id: record.id,
                start: *from,
                end: *from,
            },
            (None, _) => return self.latest(&mut record),
        };
        let same = |record: &mut Record, target| -> io::Result<Loaded> {
            Ok(Loaded {
                change: Change::None,
                range: have,
                lines: vec![],
                more: record.complete()? > have.end,
                target,
            })
        };
        let (from, back) = match &self.want {
            Want::Latest => return self.latest(&mut record),
            Want::Older if have.start > 0 => {
                let (start, lines) = record.older(have.start, format)?;
                return Ok(Loaded {
                    change: Change::Before,
                    range: Range { start, ..have },
                    lines,
                    more: record.complete()? > have.end,
                    target: None,
                });
            }
            Want::Older => return same(&mut record, None),
            Want::Follow if record.len == have.end => return same(&mut record, None),
            Want::Follow if self.following && record.len - have.end > BEHIND => {
                return self.latest(&mut record);
            }
            Want::Follow if !self.following => return same(&mut record, None),
            Want::Follow | Want::Newer => {
                let (end, lines) = record.newer(have.end, format)?;
                return Ok(Loaded {
                    change: if end == have.end {
                        Change::None
                    } else {
                        Change::After
                    },
                    range: Range { end, ..have },
                    lines,
                    more: record.complete()? > end,
                    target: None,
                });
            }
            Want::Find { from, back, .. } | Want::User { from, back } => (*from, *back),
        };
        let wanted = |line: &[u8]| match &self.want {
            Want::Find { query, .. } => reader::has(line, query, format),
            _ => reader::starts_turn(line, format),
        };
        let end = record.complete()?;
        let from = from.min(end);
        let Some(target) = record.search(from, back, end, &self.cancel, wanted)? else {
            if !known {
                return self.latest(&mut record);
            }
            return same(&mut record, None);
        };
        if (have.start..have.end).contains(&target) {
            return same(&mut record, Some(target));
        }
        let (start, mut lines) = if target == 0 {
            (0, vec![])
        } else {
            record.older(target, format)?
        };
        let (end, after) = record.newer(target, format)?;
        lines.extend(after);
        Ok(Loaded {
            change: Change::Replace,
            range: Range {
                id: record.id,
                start,
                end,
            },
            lines,
            more: record.complete()? > end,
            target: Some(target),
        })
    }

    fn latest(&self, record: &mut Record) -> io::Result<Loaded> {
        let end = record.complete()?;
        let (start, lines) = if end == 0 {
            (0, vec![])
        } else {
            record.older(end, self.kind.format())?
        };
        Ok(Loaded {
            change: Change::Replace,
            range: Range {
                id: record.id,
                start,
                end,
            },
            lines,
            more: false,
            target: None,
        })
    }
}

/// The records of the visible panes.
pub struct RecordJob(Vec<Request>);

fn visible(app: &App) -> impl Iterator<Item = (PathBuf, Kind)> {
    let panes = app.layout.geometry.panes.iter();
    panes.filter_map(|pane| match &app.current().tabs.get(pane.tab)?.page {
        Page::Conversation(record) => record.readable(),
        _ => None,
    })
}

impl Job for RecordJob {
    type Reply = Vec<Reply>;
    const PACE: Pace = Pace {
        least: Duration::from_millis(500),
        most: Duration::from_secs(4),
    };

    fn visible(app: &App) -> Option<Self> {
        app.trees.get(app.selected)?;
        let requests: Vec<_> = visible(app)
            .map(|(path, kind)| match app.transcripts.get(&path) {
                Some(view) => view.request(path, kind),
                None => View::default().request(path, kind),
            })
            .collect();
        (!requests.is_empty()).then_some(Self(requests))
    }

    fn urgent(app: &App) -> bool {
        !app.trees.is_empty()
            && visible(app)
                .any(|(path, _)| app.transcripts.get(&path).is_none_or(|view| view.waits()))
    }

    fn read(self) -> Vec<Reply> {
        self.0.into_iter().map(Request::read).collect()
    }

    fn apply(replies: Vec<Reply>, app: &mut App) -> bool {
        // Views of closed tabs hold a part of a file in memory.
        let pages = app.trees.iter().flat_map(|w| &w.tabs);
        let open: std::collections::HashSet<_> = pages
            .filter_map(|tab| match &tab.page {
                Page::Conversation(record) => Some(record.readable()?.0),
                _ => None,
            })
            .collect();
        app.transcripts.retain(|path, _| open.contains(path));
        let mut changed = false;
        for reply in replies {
            if open.contains(&reply.path) {
                let view = app.transcripts.entry(reply.path.clone()).or_default();
                changed |= view.apply(reply);
            }
        }
        changed
    }
}
