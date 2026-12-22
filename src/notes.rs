//! Review notes: what the user wrote about lines of code, with a copy of the
//! code. They belong to a worktree and are kept in a private file.
pub mod form;
pub mod list;
pub mod message;
pub mod send;
pub mod state;
pub mod store;

use crate::changes::{
    follow::{self, CONTEXT},
    load::Scope,
    patch::{Change, Line},
};
use serde::{Deserialize, Serialize};
use std::{ops::Range, path::PathBuf};

pub fn strs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// Text that a change took away.
    Old,
    #[default]
    New,
}

impl Side {
    /// The lines of a patch this side does not have.
    pub fn hides(self) -> Change {
        match self {
            Self::Old => Change::Added,
            Self::New => Change::Removed,
        }
    }

    pub fn number(self, line: &Line) -> Option<u32> {
        match self {
            Self::Old => line.old,
            Self::New => line.new,
        }
    }
}

/// Lines a note can be about.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub side: Side,
    pub line: u32,
    pub code: Vec<String>,
    pub above: Vec<String>,
    pub below: Vec<String>,
}

impl Place {
    /// `range` of the `text` of one side. Its first line has the number `line`.
    pub fn new(path: PathBuf, side: Side, line: u32, text: &[&str], range: Range<usize>) -> Self {
        let copy = |lines: &[&str]| lines.iter().map(|s| s.to_string()).collect();
        Self {
            path,
            side,
            line,
            code: copy(&text[range.clone()]),
            above: copy(&text[range.start.saturating_sub(CONTEXT)..range.start]),
            below: copy(&text[range.end..text.len().min(range.end + CONTEXT)]),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    /// Milliseconds since 1970.
    pub at: u64,
    pub session: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: u64,
    /// Relative to the worktree.
    #[serde(with = "store::path")]
    pub path: PathBuf,
    pub side: Side,
    /// The number of the first line, as last seen.
    pub line: u32,
    pub code: Vec<String>,
    #[serde(default)]
    pub above: Vec<String>,
    #[serde(default)]
    pub below: Vec<String>,
    pub text: String,
    pub created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    #[serde(default)]
    pub resolved: bool,
    /// The code is no longer in the file.
    #[serde(default)]
    pub outdated: bool,
    /// The file had the same code in another place too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repeated: bool,
}

impl Note {
    pub fn lines(&self) -> String {
        let last = self.line + (self.code.len() as u32).saturating_sub(1);
        if last > self.line {
            format!("{}-{last}", self.line)
        } else {
            self.line.to_string()
        }
    }

    pub fn state(&self) -> String {
        let mut parts = vec![];
        if self.resolved {
            parts.push("resolved".to_owned());
        }
        if self.outdated {
            parts.push("outdated".into());
        }
        parts.push(match &self.sent {
            Some(sent) => format!("sent to {}", crate::sessions::clean(&sent.session)),
            None => "not sent".into(),
        });
        parts.join(" · ")
    }

    /// Look for the code in the current lines of its file.
    fn follow(&mut self, text: Option<&follow::Text>) {
        let (above, below) = (self.above.clone(), self.below.clone());
        let (code, above, below) = (strs(&self.code), strs(&above), strs(&below));
        let found = text.and_then(|text| {
            let place = follow::Place {
                code: &code,
                above: &above,
                below: &below,
                at: (self.line as usize).saturating_sub(1),
                repeated: self.repeated,
            };
            let at = place.find(text)?;
            Some((text.lines(), at, place.is_repeated(text, at)))
        });
        self.outdated = found.is_none();
        if let Some((text, at, repeated)) = found {
            self.repeated = repeated;
            let now = Place::new(PathBuf::new(), self.side, 0, text, at..at + self.code.len());
            self.line = at as u32 + 1;
            (self.above, self.below) = (now.above, now.below);
        }
    }
}

/// A file the user has read in a section, as it was then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Viewed {
    pub scope: Scope,
    #[serde(with = "store::path")]
    pub path: PathBuf,
    pub hash: u64,
}

/// Everything kept for one worktree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Book {
    /// The worktree, because the folder has only a hash of it.
    #[serde(with = "store::path")]
    pub root: PathBuf,
    pub last: u64,
    pub notes: Vec<Note>,
    #[serde(default)]
    pub viewed: Vec<Viewed>,
}

impl Book {
    pub fn note(&self, id: u64) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    /// The hash of the file's diff when it was marked.
    pub fn viewed(&self, scope: &Scope, path: &std::path::Path) -> Option<u64> {
        let mut marks = self.viewed.iter();
        let mark = marks.find(|v| v.path == path && v.scope == *scope)?;
        Some(mark.hash)
    }

    /// Notes that still ask for something.
    pub fn open(&self) -> impl Iterator<Item = &Note> {
        self.notes.iter().filter(|n| !n.resolved)
    }
}
