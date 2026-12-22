//! Conversation records that agents save on this machine, shown as turns.
//! A record of lines is read from its end in parts. Other kinds are read whole.
//! Nothing of either is kept on disk here.
mod claude;
mod codex;
mod edits;
pub mod entries;
pub mod excerpt;
pub mod find;
pub(crate) mod gemini;
pub mod job;
pub mod last;
pub mod layout;
mod markdown;
pub(crate) mod opencode;
mod reader;
pub mod stopped;
pub mod view;
pub(crate) mod whole;

use crate::agents::resume;
pub(crate) use layout::wrap;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// Longer texts are cut, with a note of how much is missing.
const TEXT_LIMIT: usize = 256 * 1024;
const TOOL_LIMIT: usize = 64 * 1024;

/// What one record says. A tool's result often comes many records later.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    User(Arc<str>),
    Answer(Arc<str>),
    Thinking(Arc<str>),
    Call {
        id: String,
        name: String,
        /// One line that tells what it does, such as the command.
        summary: String,
        input: Arc<str>,
        diff: Arc<str>,
    },
    Result {
        id: String,
        text: Arc<str>,
        failed: bool,
        diff: Arc<str>,
    },
    /// What a call changed, told apart from its result.
    Edit {
        id: String,
        diff: Arc<str>,
    },
    Note(String),
    Error(String),
    /// Repeated for each part of one answer, so `answer` tells them apart.
    Usage {
        answer: Option<String>,
        model: Option<String>,
        read: u64,
        wrote: u64,
    },
}

pub enum Decoded {
    Events(Vec<Event>),
    /// Nothing for the reader, as with settings and bookkeeping.
    Hidden,
    Unknown,
}

/// Reads one kind of record. Each line of a file is one JSON value.
pub trait Format: Sync {
    fn decode(&self, record: &Value) -> Decoded;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Claude,
    Codex,
    Gemini,
    OpenCode,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Gemini, Self::OpenCode];

    /// The agent's id in the list of known agents.
    pub fn agent(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::OpenCode => "opencode",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Gemini => "Gemini CLI",
            Self::OpenCode => "OpenCode",
        }
    }

    pub fn named(agent: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.agent() == agent)
    }

    /// The format of a file, by how its agent names it.
    fn of_file(path: &Path) -> Option<Self> {
        if let Some(found) = resume::conversation(None, path.to_str()) {
            return Self::named(&found.program);
        }
        let folder = path.parent()?;
        let extension = path.extension().and_then(|e| e.to_str());
        if folder.file_name()? == "chats" && matches!(extension, Some("json" | "jsonl")) {
            Some(Self::Gemini)
        } else {
            (folder.extension()? == "db").then_some(Self::OpenCode)
        }
    }

    /// Where the record of a reported conversation is and its format, when slc
    /// can read it. Nothing is looked up on the disk.
    pub fn of(resume: Option<&str>, transcript: Option<&str>) -> Option<(PathBuf, Self)> {
        let wanted = resume::conversation(resume, None);
        let kind = wanted.as_ref().and_then(|w| Self::named(&w.program));
        let path = match transcript {
            Some(path) => PathBuf::from(path),
            // It reports no file, because all of its conversations are in one.
            None if kind == Some(Self::OpenCode) => opencode::database()?.join(wanted?.id),
            None => return None,
        };
        let kind = kind.or_else(|| Self::of_file(&path))?;
        path.is_absolute().then_some((path, kind))
    }

    pub(crate) fn format(self) -> &'static dyn Format {
        match self {
            Self::Claude => &claude::Claude,
            Self::Codex => &codex::Codex,
            Self::Gemini => &gemini::Gemini,
            Self::OpenCode => &opencode::OpenCode,
        }
    }

    /// Whether earlier parts of the record can change, so that a position is
    /// the number of a message and not a place in the file.
    pub fn whole(self) -> bool {
        matches!(self, Self::Gemini | Self::OpenCode)
    }
}

fn cut(text: &str, limit: usize) -> Arc<str> {
    if text.len() <= limit {
        return text.into();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n… {} KB more",
        &text[..end],
        (text.len() - end).div_ceil(1024)
    )
    .into()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// The text of a string or of a list of parts.
fn parts(content: &Value) -> String {
    let Some(list) = content.as_array() else {
        return text(content).to_owned();
    };
    let mut all: Vec<&str> = vec![];
    for part in list {
        let kind = text(&part["type"]);
        if kind.contains("image") {
            all.push("[image]");
        } else if let Some(text) = part["text"].as_str() {
            all.push(text);
        }
    }
    all.join("\n")
}

/// The most telling argument of a tool call on one line.
fn summary(input: &Value) -> String {
    const KEYS: [&str; 12] = [
        "command",
        "cmd",
        "file_path",
        "path",
        "notebook_path",
        "pattern",
        "query",
        "url",
        "description",
        "skill",
        "prompt",
        "subject",
    ];
    let word = |v: &Value| match v {
        Value::Array(words) => {
            let words: Vec<_> = words.iter().map(text).collect();
            words.join(" ")
        }
        v => text(v).to_owned(),
    };
    let found = KEYS.iter().map(|k| word(&input[k])).find(|s| !s.is_empty());
    let line = found.unwrap_or_default();
    let words: Vec<_> = line.split_whitespace().take(40).collect();
    words.join(" ").chars().take(300).collect()
}

/// A tool's arguments as `name: value` lines, text without its JSON quotes.
fn arguments(input: &Value) -> Arc<str> {
    let Some(map) = input.as_object() else {
        let text = input
            .as_str()
            .map_or_else(|| input.to_string(), str::to_owned);
        return cut(&text, TOOL_LIMIT);
    };
    let mut all = String::new();
    for (name, value) in map {
        let value = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        let gap = if value.contains('\n') { "\n" } else { " " };
        all += &format!("{name}:{gap}{value}\n");
    }
    cut(all.trim_end(), TOOL_LIMIT)
}

#[cfg(test)]
mod tests;
pub mod turns;
