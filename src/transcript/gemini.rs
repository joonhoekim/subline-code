//! The records of Gemini CLI, `tmp/PROJECT/chats/session-TIME-ID.jsonl`. A
//! message is written again when its tokens or tools change, and later lines
//! can take messages back. Older versions wrote one JSON object.
use super::{
    Decoded, Event, Format, TEXT_LIMIT, TOOL_LIMIT, arguments, cut,
    edits::{self, What},
    parts, summary, text,
    whole::LIMIT,
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

pub struct Gemini;

pub fn stamp(path: &Path) -> io::Result<(u64, u64, i64, i64)> {
    let meta = path.metadata()?;
    Ok((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

/// The messages in their order, each as it was last written.
#[derive(Default)]
struct Replay {
    order: Vec<String>,
    all: HashMap<String, Value>,
    /// The conversation itself: its id, and whether it is one of a helper.
    about: Value,
}

impl Replay {
    fn put(&mut self, message: Value) {
        let Some(id) = message["id"].as_str().map(str::to_owned) else {
            return;
        };
        if self.all.insert(id.clone(), message).is_none() {
            self.order.push(id);
        }
    }

    fn put_all(&mut self, messages: &mut Value) {
        for message in messages.as_array_mut().into_iter().flatten() {
            self.put(message.take());
        }
    }

    fn rewind(&mut self, to: &str) {
        let from = self.order.iter().position(|id| id == to).unwrap_or(0);
        for id in self.order.drain(from..) {
            self.all.remove(&id);
        }
    }

    fn update(&mut self, change: &Value) {
        let Some(message) = change["id"].as_str().and_then(|id| self.all.get_mut(id)) else {
            return;
        };
        if let Some(content) = change.get("content") {
            message["content"] = content.clone();
        }
        for tool in change["toolCalls"].as_array().into_iter().flatten() {
            let calls = message["toolCalls"].as_array_mut();
            let mut calls = calls.into_iter().flatten();
            if let (Some(call), Some(result)) =
                (calls.find(|c| c["id"] == tool["id"]), tool.get("result"))
            {
                call["result"] = result.clone();
            }
        }
    }

    fn patch(&mut self, patch: &Value) {
        self.update(patch);
        for change in patch["updates"].as_array().into_iter().flatten() {
            self.update(change);
        }
        for id in patch["removeIds"].as_array().into_iter().flatten() {
            self.all.remove(text(id));
            self.order.retain(|known| known != text(id));
        }
        if let Some(ids) = patch["orderIds"].as_array() {
            let place: HashMap<&str, usize> = ids
                .iter()
                .enumerate()
                .map(|(i, id)| (text(id), i))
                .collect();
            let last = ids.len();
            self.order
                .sort_by_key(|id| place.get(id.as_str()).copied().unwrap_or(last));
        }
    }

    fn line(&mut self, mut record: Value) {
        if let Some(id) = record["$rewindTo"].as_str() {
            let id = id.to_owned();
            self.rewind(&id);
        } else if record.get("$patch").is_some() {
            self.patch(&record["$patch"]);
        } else if record.get("$set").is_some() {
            let messages = &mut record["$set"]["messages"];
            if messages.is_array() {
                self.order.clear();
                self.all.clear();
                self.put_all(messages);
            }
        } else if record["id"].is_string() {
            self.put(record);
        } else if record.is_object() {
            self.put_all(&mut record["messages"]);
            if record["sessionId"].is_string() && self.about.is_null() {
                record["messages"] = Value::Null;
                self.about = record;
            }
        }
    }

    fn finish(mut self) -> (Value, Vec<Value>) {
        let order = std::mem::take(&mut self.order);
        let all = order.iter().filter_map(|id| self.all.remove(id)).collect();
        (self.about, all)
    }
}

/// What the record says of itself, and its messages.
pub fn read(path: &Path) -> io::Result<(Value, Vec<Value>)> {
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("Not a file"));
    }
    if meta.len() > LIMIT {
        return Err(io::Error::other("The record is too large to read"));
    }
    let mut bytes = vec![];
    file.take(LIMIT).read_to_end(&mut bytes)?;
    let mut replay = Replay::default();
    if path.extension().is_some_and(|e| e == "json") {
        replay.line(serde_json::from_slice(&bytes)?);
    } else {
        for line in bytes.split(|&b| b == b'\n') {
            // The last line may be on its way.
            if let Ok(record) = serde_json::from_slice(line) {
                replay.line(record);
            }
        }
    }
    Ok(replay.finish())
}

/// The folder from the context that opens a conversation.
pub fn folder(message: &Value) -> Option<String> {
    let all = parts(&message["content"]);
    let (_, list) = all
        .starts_with("<session_context>")
        .then(|| all.split_once("**Workspace Directories:**"))??;
    let line = list.lines().find_map(|l| l.trim().strip_prefix("- "))?;
    Some(line.trim().to_owned())
}

/// The folder that a record's place stands for.
pub fn project(path: &Path) -> Option<String> {
    let mut above = path.ancestors();
    let chats = above.find(|dir| dir.file_name().is_some_and(|n| n == "chats"))?;
    let mut text = String::new();
    let file = File::open(chats.with_file_name(".project_root")).ok()?;
    file.take(16 * 1024).read_to_string(&mut text).ok()?;
    let text = text.trim();
    text.starts_with('/').then(|| text.to_owned())
}

impl Format for Gemini {
    fn decode(&self, message: &Value) -> Decoded {
        let shown = if message["displayContent"].is_null() {
            &message["content"]
        } else {
            &message["displayContent"]
        };
        let words = parts(shown);
        let words = words.trim();
        let events = match text(&message["type"]) {
            "user" if words.is_empty() || words.starts_with("<session_context>") => vec![],
            "user" => vec![Event::User(cut(words, TEXT_LIMIT))],
            "gemini" => answer(message, words),
            "info" | "warning" => vec![Event::Note(line(words))],
            "error" => vec![Event::Error(words.chars().take(2000).collect())],
            _ => return Decoded::Unknown,
        };
        if events.is_empty() {
            Decoded::Hidden
        } else {
            Decoded::Events(events)
        }
    }
}

fn line(words: &str) -> String {
    let first = words.lines().next().unwrap_or_default();
    first.chars().take(300).collect()
}

fn answer(message: &Value, words: &str) -> Vec<Event> {
    let mut events = vec![];
    for thought in message["thoughts"].as_array().into_iter().flatten() {
        let all = [text(&thought["subject"]), text(&thought["description"])];
        let all = all.join("\n");
        if !all.trim().is_empty() {
            events.push(Event::Thinking(cut(all.trim(), TEXT_LIMIT)));
        }
    }
    if !words.is_empty() {
        events.push(Event::Answer(cut(words, TEXT_LIMIT)));
    }
    for call in message["toolCalls"].as_array().into_iter().flatten() {
        let id = text(&call["id"]).to_owned();
        let shown = &call["resultDisplay"];
        let diff = match shown["fileDiff"].as_str() {
            Some(diff) => {
                let path = shown["filePath"].as_str();
                let path = path.unwrap_or(text(&shown["fileName"]));
                let what = if shown["isNewFile"] == true {
                    What::Added
                } else {
                    What::Changed
                };
                edits::cut(edits::unified(path, what, diff))
            }
            None => "".into(),
        };
        events.push(Event::Call {
            id: id.clone(),
            name: text(&call["name"]).into(),
            summary: summary(&call["args"]),
            input: arguments(&call["args"]),
            diff,
        });
        let status = text(&call["status"]);
        if matches!(status, "success" | "error" | "cancelled") {
            let output = match shown.as_str() {
                Some(words) => words.to_owned(),
                None => result(&call["result"]),
            };
            events.push(Event::Result {
                id,
                text: cut(&output, TOOL_LIMIT),
                failed: status != "success",
                diff: "".into(),
            });
        }
    }
    let tokens = &message["tokens"];
    let count = |key: &str| tokens[key].as_u64().unwrap_or(0);
    if tokens.is_object() {
        events.push(Event::Usage {
            answer: message["id"].as_str().map(Into::into),
            model: message["model"].as_str().map(Into::into),
            read: count("input") + count("tool"),
            wrote: count("output") + count("thoughts"),
        });
    }
    events
}

/// What a tool gave to the model: text, or an answer to a function call.
fn result(result: &Value) -> String {
    let mut all = parts(result);
    for part in result.as_array().into_iter().flatten() {
        let response = &part["functionResponse"]["response"];
        let words = response["output"].as_str().or(response["error"].as_str());
        all += words.unwrap_or_default();
    }
    all
}
