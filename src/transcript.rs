//! Conversation records that agents save on this machine, shown as turns.
//! A record is read from its end in parts, and nothing of it is kept on disk.
mod claude;
mod codex;
mod entries;
pub mod find;
pub mod job;
mod layout;
mod markdown;
mod reader;
pub mod stopped;
pub mod view;

use crate::agents::resume;
pub(crate) use layout::wrap;
use serde_json::Value;
use std::sync::Arc;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Claude,
    Codex,
}

impl Kind {
    /// The format of a reported conversation, when slc can read it.
    pub fn of(resume: Option<&str>, transcript: Option<&str>) -> Option<Self> {
        let of =
            |resume, transcript| match resume::conversation(resume, transcript)?.program.as_str() {
                "claude" => Some(Self::Claude),
                "codex" => Some(Self::Codex),
                _ => None,
            };
        transcript?;
        of(resume, None).or_else(|| of(None, transcript))
    }

    fn format(self) -> &'static dyn Format {
        match self {
            Self::Claude => &claude::Claude,
            Self::Codex => &codex::Codex,
        }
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
