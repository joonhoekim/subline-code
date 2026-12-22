//! The conversations of OpenCode. All of them are in one SQLite database, and
//! the path of one is `DATABASE/ID`. Version 2 has a row for each message and
//! for each part of an answer. The tables of version 1 are read as if they
//! were those.
use super::{
    Decoded, Event, Format, TEXT_LIMIT, TOOL_LIMIT, arguments, cut,
    edits::{self, What},
    parts, summary, text,
    whole::LIMIT,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, io,
    path::{Path, PathBuf},
    time::Duration,
};

pub struct OpenCode;

/// Where OpenCode keeps its database unless told otherwise.
pub fn database() -> Option<PathBuf> {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/share")))?;
    let name = env::var_os("OPENCODE_DB").unwrap_or_else(|| "opencode.db".into());
    Some(data.join("opencode").join(name))
}

fn failed(error: rusqlite::Error) -> io::Error {
    io::Error::other(format!("OpenCode's database · {error}"))
}

/// Open the database for reading only. OpenCode may be writing to it.
pub fn open(path: &Path) -> io::Result<Connection> {
    if !path.metadata()?.is_file() {
        return Err(io::Error::other("Not a file"));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let db = Connection::open_with_flags(path, flags).map_err(failed)?;
    db.busy_timeout(Duration::from_secs(2)).map_err(failed)?;
    Ok(db)
}

pub fn has(db: &Connection, table: &str) -> bool {
    let query = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?";
    let found = db.query_row(query, [table], |_| Ok(())).optional();
    found.is_ok_and(|f| f.is_some())
}

fn split(path: &Path) -> io::Result<(&Path, &str)> {
    let id = path.file_name().and_then(|id| id.to_str());
    path.parent()
        .zip(id)
        .ok_or_else(|| io::Error::other("Expected a database and a conversation"))
}

fn second(db: &Connection, id: &str) -> io::Result<bool> {
    if !has(db, "session_v2") {
        return Ok(false);
    }
    let query = "SELECT 1 FROM session_v2 WHERE id = ?";
    let found = db.query_row(query, [id], |_| Ok(())).optional();
    Ok(found.map_err(failed)?.is_some())
}

pub fn stamp(path: &Path) -> io::Result<(i64, i64, i64, i64)> {
    let (file, id) = split(path)?;
    let db = open(file)?;
    let latest = |table: &str| -> io::Result<(i64, i64)> {
        if !has(&db, table) {
            return Ok((0, 0));
        }
        let query = format!(
            "SELECT count(*), coalesce(max(time_updated), 0) FROM {table} WHERE session_id = ?"
        );
        db.query_row(&query, [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(failed)
    };
    let (message, part) = if second(&db, id)? {
        ("session_message", "session_part")
    } else {
        ("message", "part")
    };
    let ((a, b), (c, d)) = (latest(message)?, latest(part)?);
    Ok((a, b, c, d))
}

/// A conversation can grow without an end, so the newest part of it is kept.
struct Room(u64);

impl Room {
    fn take(&mut self, data: &str) -> bool {
        self.0 = self.0.saturating_sub(data.len() as u64);
        self.0 > 0
    }
}

pub fn messages(path: &Path) -> io::Result<Vec<Value>> {
    let (file, id) = split(path)?;
    let db = open(file)?;
    if second(&db, id)? {
        read_second(&db, id)
    } else {
        read_first(&db, id)
    }
}

/// The parts of each message, in order.
fn pieces(
    db: &Connection,
    query: &str,
    id: &str,
    room: &mut Room,
) -> io::Result<HashMap<String, Vec<Value>>> {
    let mut all: HashMap<String, Vec<Value>> = HashMap::new();
    let mut rows = db.prepare(query).map_err(failed)?;
    let mut rows = rows.query(params![id]).map_err(failed)?;
    while let Some(row) = rows.next().map_err(failed)? {
        let message: String = row.get(0).map_err(failed)?;
        let data: String = row.get(1).map_err(failed)?;
        if !room.take(&data) {
            break;
        }
        if let Ok(part) = serde_json::from_str(&data) {
            all.entry(message).or_default().push(part);
        }
    }
    for parts in all.values_mut() {
        parts.reverse();
    }
    Ok(all)
}

fn read_second(db: &Connection, id: &str) -> io::Result<Vec<Value>> {
    let mut room = Room(LIMIT);
    let mut parts = if has(db, "session_part") {
        let query = "SELECT p.message_id, p.data FROM session_part p
            JOIN session_message m ON m.id = p.message_id
            WHERE p.session_id = ? ORDER BY m.seq DESC, p.ordinal DESC";
        pieces(db, query, id, &mut room)?
    } else {
        HashMap::new()
    };
    let query = "SELECT id, type, data, time_created FROM session_message
        WHERE session_id = ? ORDER BY seq DESC";
    let mut rows = db.prepare(query).map_err(failed)?;
    let mut rows = rows.query([id]).map_err(failed)?;
    let mut all = vec![];
    while let Some(row) = rows.next().map_err(failed)? {
        let id: String = row.get(0).map_err(failed)?;
        let kind: String = row.get(1).map_err(failed)?;
        let data: String = row.get(2).map_err(failed)?;
        let time: i64 = row.get(3).map_err(failed)?;
        if !room.take(&data) {
            break;
        }
        let Ok(mut message) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        if !message.is_object() {
            continue;
        }
        if let Some(parts) = parts.remove(&id) {
            message["content"] = parts.into();
        }
        message["id"] = id.into();
        message["type"] = kind.into();
        message["at"] = time.into();
        all.push(message);
    }
    all.reverse();
    Ok(all)
}

/// Version 1 as messages of version 2.
fn read_first(db: &Connection, id: &str) -> io::Result<Vec<Value>> {
    if !has(db, "message") || !has(db, "part") {
        return Err(io::Error::other("The conversation is not in the database"));
    }
    let mut room = Room(LIMIT);
    let query = "SELECT message_id, data FROM part WHERE session_id = ?
        ORDER BY message_id DESC, id DESC";
    let mut parts = pieces(db, query, id, &mut room)?;
    let query = "SELECT id, data, time_created FROM message
        WHERE session_id = ? ORDER BY time_created DESC, id DESC";
    let mut rows = db.prepare(query).map_err(failed)?;
    let mut rows = rows.query([id]).map_err(failed)?;
    let mut all = vec![];
    while let Some(row) = rows.next().map_err(failed)? {
        let id: String = row.get(0).map_err(failed)?;
        let data: String = row.get(1).map_err(failed)?;
        let time: i64 = row.get(2).map_err(failed)?;
        if !room.take(&data) {
            break;
        }
        let Ok(old) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        let content = parts.remove(&id).unwrap_or_default();
        all.push(first(&id, time, &old, content));
    }
    all.reverse();
    Ok(all)
}

fn first(id: &str, time: i64, old: &Value, content: Vec<Value>) -> Value {
    let said = |p: &&Value| p["type"] == "text" && p["synthetic"] != true && p["ignored"] != true;
    if old["role"] == "user" {
        let words: Vec<_> = content
            .iter()
            .filter(said)
            .map(|p| text(&p["text"]))
            .collect();
        return json!({"id": id, "type": "user", "at": time, "text": words.join("\n")});
    }
    let content: Vec<_> = content
        .into_iter()
        .filter(|p| p["type"] != "text" || said(&p))
        .map(|mut part| {
            if part["type"] == "tool" {
                let output = part["state"]["output"].take();
                if output.is_string() {
                    part["state"]["content"] = json!([{"type": "text", "text": output}]);
                }
                if part["state"]["error"].is_string() {
                    part["state"]["error"] = json!({"message": part["state"]["error"].take()});
                }
                part["name"] = part["tool"].take();
                part["id"] = part["callID"].take();
            }
            part
        })
        .collect();
    let mut error = old["error"].clone();
    if error["message"].is_null() && error["data"]["message"].is_string() {
        error = error["data"].take();
    }
    json!({"id": id, "type": "assistant", "at": time, "content": content,
        "model": {"id": old["modelID"], "providerID": old["providerID"]},
        "tokens": old["tokens"], "cost": old["cost"], "error": error})
}

/// What an edit changed, from the details a tool keeps for the window.
fn diff(state: &Value) -> std::sync::Arc<str> {
    let details = &state["metadata"];
    let mut patch = String::new();
    let one = &details["filediff"];
    let files = details["files"].as_array();
    for file in files
        .into_iter()
        .flatten()
        .chain(one.is_object().then_some(one))
    {
        let word = |keys: &[&str]| {
            let mut found = keys.iter().filter_map(|k| file[k].as_str());
            found.next().unwrap_or_default()
        };
        let what = match word(&["status", "type"]) {
            "added" | "add" => What::Added,
            "deleted" | "delete" => What::Deleted,
            _ => What::Changed,
        };
        let path = word(&["file", "relativePath", "filePath"]);
        patch += &edits::unified(path, what, word(&["patch", "diff"]));
    }
    if patch.is_empty()
        && let Some(diff) = details["diff"].as_str().filter(|d| d.contains("@@"))
    {
        let input = &state["input"];
        let path = input["filePath"].as_str().or(input["path"].as_str());
        patch = edits::unified(path.unwrap_or("file"), What::Changed, diff);
    }
    edits::cut(patch)
}

impl Format for OpenCode {
    fn decode(&self, message: &Value) -> Decoded {
        let words = text(&message["text"]).trim();
        let events = match text(&message["type"]) {
            "user" if !words.is_empty() => vec![Event::User(cut(words, TEXT_LIMIT))],
            "assistant" => answer(message),
            "shell" => {
                let id = text(&message["id"]).to_owned();
                let output = &message["output"];
                let output = output.as_str().unwrap_or(text(&output["output"]));
                vec![
                    Event::Call {
                        id: id.clone(),
                        name: "shell".into(),
                        summary: summary(message),
                        input: cut(text(&message["command"]), TOOL_LIMIT),
                        diff: "".into(),
                    },
                    Event::Result {
                        id,
                        text: cut(output, TOOL_LIMIT),
                        failed: message["exit"].as_i64().is_some_and(|code| code != 0),
                        diff: "".into(),
                    },
                ]
            }
            "compaction" if message["status"] == "completed" => {
                let mut events = vec![Event::Note("Earlier messages were summarised".into())];
                events.extend(usage(message));
                events
            }
            "idle" if message["outcome"] == "interrupted" => {
                vec![Event::Note("Interrupted".into())]
            }
            "user" | "compaction" | "idle" | "synthetic" | "system" | "skill"
            | "agent-switched" | "model-switched" | "location-switched" => vec![],
            _ => return Decoded::Unknown,
        };
        if events.is_empty() {
            Decoded::Hidden
        } else {
            Decoded::Events(events)
        }
    }
}

fn answer(message: &Value) -> Vec<Event> {
    let mut events = vec![];
    for part in message["content"].as_array().into_iter().flatten() {
        let words = text(&part["text"]).trim();
        match text(&part["type"]) {
            "text" if !words.is_empty() => events.push(Event::Answer(cut(words, TEXT_LIMIT))),
            "reasoning" if !words.is_empty() => {
                events.push(Event::Thinking(cut(words, TEXT_LIMIT)));
            }
            "tool" => {
                let (state, id) = (&part["state"], text(&part["id"]).to_owned());
                events.push(Event::Call {
                    id: id.clone(),
                    name: text(&part["name"]).into(),
                    summary: summary(&state["input"]),
                    input: arguments(&state["input"]),
                    diff: diff(state),
                });
                let failed = state["status"] == "error";
                if failed || state["status"] == "completed" {
                    let mut output = parts(&state["content"]);
                    if failed {
                        output += text(&state["error"]["message"]);
                    }
                    events.push(Event::Result {
                        id,
                        text: cut(&output, TOOL_LIMIT),
                        failed,
                        diff: "".into(),
                    });
                }
            }
            _ => {}
        }
    }
    if let Some(error) = message["error"]["message"].as_str() {
        events.push(Event::Error(error.chars().take(2000).collect()));
    }
    events.extend(usage(message));
    events
}

fn usage(message: &Value) -> Option<Event> {
    let tokens = &message["tokens"];
    let count = |v: &Value| v.as_f64().map_or(0, |n| n.max(0.0) as u64);
    let cache = &tokens["cache"];
    tokens.is_object().then(|| Event::Usage {
        answer: message["id"].as_str().map(Into::into),
        model: message["model"]["id"].as_str().map(Into::into),
        read: count(&tokens["input"]) + count(&cache["read"]) + count(&cache["write"]),
        wrote: count(&tokens["output"]) + count(&tokens["reasoning"]),
    })
}
