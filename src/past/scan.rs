//! What one record says: the words of the user and of the agent, and the
//! tokens of each request. A long record is read in batches, and a batch knows
//! where the next one starts.
use super::{files::Source, hash};
use crate::transcript::{Decoded, Event, Kind, gemini, whole};
use memchr::memmem;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{FileExt, OpenOptionsExt},
    sync::atomic::{AtomicBool, Ordering},
};

/// The bytes of a record in one batch.
const BATCH: u64 = 4 * 1024 * 1024;
/// A longer line is left out, as it is when the record is read.
const LINE: u64 = 32 * 1024 * 1024;
/// The text of one message that can be found.
const TEXT: usize = 256 * 1024;
const TITLE: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    User,
    Agent,
}

#[derive(Debug)]
pub struct Message {
    /// Where the record has it.
    pub at: u64,
    pub time: u64,
    pub who: Who,
    pub text: String,
    /// Equal in the copy of a conversation, and not for the same words
    /// elsewhere: short requests are typed again and again.
    pub same: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tokens {
    /// Neither read from a cache nor written to one.
    pub input: u64,
    pub cached: u64,
    pub write: u64,
    /// Written to a cache that lasts longer and costs more.
    pub write_long: u64,
    pub output: u64,
}

impl Tokens {
    pub fn read(&self) -> u64 {
        self.input + self.cached + self.write + self.write_long
    }

    pub fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.write += other.write;
        self.write_long += other.write_long;
        self.output += other.output;
    }
}

/// One request to a model.
#[derive(Debug)]
pub struct Spent {
    /// Equal wherever a record repeats the request.
    pub key: [u8; 16],
    pub time: u64,
    pub model: String,
    pub tokens: Tokens,
    /// What the agent itself noted, in dollars.
    pub cost: Option<f64>,
}

/// What a later batch has to know of the earlier ones.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub id: Option<String>,
    pub folder: Option<String>,
    pub title: Option<String>,
    pub helper: bool,
    time: u64,
    model: String,
    provider: Option<String>,
    turn: String,
    total: Option<[u64; 5]>,
    said: u64,
    begun: bool,
}

#[derive(Debug)]
pub struct Batch {
    pub source: usize,
    /// It starts at the beginning and replaces what is known of the record.
    pub first: bool,
    /// The record has nothing more at the moment.
    pub last: bool,
    /// The bytes it covers.
    pub size: u64,
    /// Where the next batch starts.
    pub at: u64,
    /// The first bytes of the record, to notice another one in its place.
    pub head: u64,
    pub state: State,
    pub messages: Vec<Message>,
    pub spent: Vec<Spent>,
}

/// Where to go on in a record that grew.
#[derive(Clone, Debug, Default)]
pub struct From {
    pub at: u64,
    pub head: u64,
    pub state: State,
}

pub fn head(file: &File, at: u64) -> io::Result<u64> {
    let mut bytes = vec![0; at.min(1024) as usize];
    file.read_exact_at(&mut bytes, 0)?;
    Ok(hash(&bytes))
}

fn key(parts: &[&str]) -> [u8; 16] {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    let mut key = [0; 16];
    key.copy_from_slice(&hasher.finalize()[..16]);
    key
}

fn time(record: &Value) -> Option<u64> {
    let stamp = &record["timestamp"];
    let parsed = stamp
        .as_str()
        .and_then(|t| t.parse::<jiff::Timestamp>().ok());
    let time = parsed.map(|t| t.as_millisecond());
    time.or_else(|| record["at"].as_i64())
        .and_then(|t| u64::try_from(t).ok())
}

fn word(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// No request and no conversation has a trillion tokens. Such a number is an
/// error of the record.
fn count(value: &Value) -> u64 {
    let count = value.as_f64().filter(|n| (0.0..1e12).contains(n));
    count.map_or(0, |n| n as u64)
}

/// Read a record and hand over its batches. False from `emit` or `stop` ends
/// it early, and the last batch tells where.
pub fn read(
    source: &Source,
    index: usize,
    from: Option<From>,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(Batch) -> bool,
) -> io::Result<()> {
    match source.kind {
        Kind::Claude | Kind::Codex => lines(source, index, from, stop, emit),
        Kind::Gemini | Kind::OpenCode => {
            let mut scan = Scan::new(source, State::default());
            scan.state.id.clone_from(&source.id);
            scan.state.folder.clone_from(&source.folder);
            let all = if source.kind == Kind::Gemini {
                let (about, all) = gemini::read(&source.path)?;
                scan.state.id = about["sessionId"].as_str().map(str::to_owned);
                scan.state.helper |= about["kind"] == "subagent";
                scan.state.folder = gemini::project(&source.path)
                    .or_else(|| all.iter().take(3).find_map(gemini::folder));
                all
            } else {
                whole::messages(&source.path, source.kind)?
            };
            for (at, message) in all.iter().enumerate() {
                scan.record(at as u64, message);
            }
            emit(scan.batch(index, true, true, source.size, (0, 0)));
            Ok(())
        }
    }
}

fn lines(
    source: &Source,
    index: usize,
    from: Option<From>,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(Batch) -> bool,
) -> io::Result<()> {
    let file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(&source.path)?;
    let from = from.filter(|f| f.at <= source.size && head(&file, f.at).is_ok_and(|h| h == f.head));
    let mut first = from.is_none();
    let From { mut at, state, .. } = from.unwrap_or_default();
    let mut scan = Scan::new(source, state);
    let mut reader = BufReader::with_capacity(256 * 1024, &file);
    reader.seek(SeekFrom::Start(at))?;
    let mut line = vec![];
    let mut start = at;
    loop {
        line.clear();
        let n = reader.by_ref().take(LINE).read_until(b'\n', &mut line)? as u64;
        let mut whole = line.last() == Some(&b'\n');
        let mut skipped = 0;
        if !whole && n == LINE {
            line.clear();
            skipped = skip(&mut reader)?;
            whole = skipped > 0;
        }
        if whole {
            if !scan.skips(&line)
                && let Ok(record) = serde_json::from_slice(&line)
            {
                scan.record(at, &record);
            }
            at += n + skipped;
        }
        let stopped = stop.load(Ordering::Relaxed);
        if !whole || stopped || at - start >= BATCH {
            let place = (at, head(&file, at)?);
            let batch = scan.batch(index, first, !whole, at - start, place);
            (first, start) = (false, at);
            if !emit(batch) || !whole || stopped {
                return Ok(());
            }
        }
    }
}

/// The rest of a line, or 0 when it has no end yet.
fn skip(reader: &mut impl BufRead) -> io::Result<u64> {
    let mut all = 0;
    loop {
        let bytes = reader.fill_buf()?;
        if bytes.is_empty() {
            return Ok(0);
        }
        let end = memchr::memchr(b'\n', bytes);
        let n = end.map_or(bytes.len(), |i| i + 1);
        reader.consume(n);
        all += n as u64;
        if end.is_some() {
            return Ok(all);
        }
    }
}

struct Scan<'a> {
    source: &'a Source,
    state: State,
    messages: Vec<Message>,
    spent: Vec<Spent>,
}

impl<'a> Scan<'a> {
    fn new(source: &'a Source, mut state: State) -> Self {
        state.helper |= source.helper;
        Self {
            source,
            state,
            messages: vec![],
            spent: vec![],
        }
    }

    fn batch(
        &mut self,
        source: usize,
        first: bool,
        last: bool,
        size: u64,
        place: (u64, u64),
    ) -> Batch {
        Batch {
            source,
            first,
            last,
            size,
            at: place.0,
            head: place.1,
            state: self.state.clone(),
            messages: std::mem::take(&mut self.messages),
            spent: std::mem::take(&mut self.spent),
        }
    }

    /// Whether a line is the output of a tool, which is most of a record. The
    /// quotes of text within a string are escaped, so these are never found
    /// in what someone said.
    fn skips(&self, line: &[u8]) -> bool {
        let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
        match self.source.kind {
            Kind::Claude => self.state.folder.is_some() && has(",\"toolUseResult\":"),
            Kind::Codex => {
                has("\"payload\":{\"type\":\"function_call_output\"")
                    || has("\"payload\":{\"type\":\"custom_tool_call_output\"")
                    || has("\"payload\":{\"type\":\"reasoning\"")
            }
            _ => false,
        }
    }

    fn record(&mut self, at: u64, record: &Value) {
        if let Some(time) = time(record) {
            self.state.time = time;
        } else if self.state.time == 0 {
            self.state.time = self.source.updated;
        }
        if self.state.time < self.source.began {
            return;
        }
        let words = match self.source.kind {
            Kind::Claude => self.claude(record),
            Kind::Codex => self.codex(record),
            Kind::Gemini => self.gemini(record),
            Kind::OpenCode => self.opencode(record),
        };
        if !words || self.state.helper {
            return;
        }
        let Decoded::Events(events) = self.source.kind.format().decode(record) else {
            return;
        };
        for event in events {
            let (who, text) = match event {
                Event::User(text) => (Who::User, text),
                Event::Answer(text) => (Who::Agent, text),
                _ => continue,
            };
            let said = hash(&(self.source.kind.agent(), who == Who::User, &*text));
            // Some records hold a message twice in a row.
            if said == self.state.said {
                continue;
            }
            // A copy has the same message before it. The first one has none.
            let before = std::mem::replace(&mut self.state.said, said);
            let same = if before == 0 {
                hash(&(said, self.state.time))
            } else {
                hash(&(said, before))
            };
            if who == Who::User && self.state.title.is_none() {
                self.state.title = title(&text);
            }
            let mut end = text.len().min(TEXT);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            self.messages.push(Message {
                at,
                time: self.state.time,
                who,
                text: text[..end].to_owned(),
                same,
            });
        }
    }

    fn spend(&mut self, key: [u8; 16], model: &str, tokens: Tokens, cost: Option<f64>) {
        if tokens != Tokens::default() {
            self.spent.push(Spent {
                key,
                time: self.state.time,
                model: model.chars().take(200).collect(),
                tokens,
                cost,
            });
        }
    }

    /// True when the record can have words.
    fn claude(&mut self, record: &Value) -> bool {
        if self.state.folder.is_none() {
            self.state.folder = record["cwd"].as_str().map(str::to_owned);
        }
        if self.state.id.is_none() {
            self.state.id = record["sessionId"].as_str().map(str::to_owned);
        }
        let message = &record["message"];
        let usage = &message["usage"];
        let model = word(&message["model"]);
        if record["type"] == "assistant" && usage.is_object() && model != "<synthetic>" {
            let key = match (message["id"].as_str(), record["requestId"].as_str()) {
                (Some(id), request) => key(&["claude", id, request.unwrap_or_default()]),
                _ => key(&["claude", word(&record["uuid"])]),
            };
            let written = count(&usage["cache_creation_input_tokens"]);
            let long = count(&usage["cache_creation"]["ephemeral_1h_input_tokens"]).min(written);
            let tokens = Tokens {
                input: count(&usage["input_tokens"]),
                cached: count(&usage["cache_read_input_tokens"]),
                write: written - long,
                write_long: long,
                output: count(&usage["output_tokens"]),
            };
            self.spend(key, model, tokens, None);
        }
        matches!(word(&record["type"]), "user" | "assistant" | "attachment")
            && record.get("toolUseResult").is_none()
    }

    fn codex(&mut self, record: &Value) -> bool {
        let payload = &record["payload"];
        match word(&record["type"]) {
            // A split conversation repeats the lines of the other one.
            "session_meta" if !self.state.begun => {
                self.state.begun = true;
                self.state.id = payload["id"].as_str().map(str::to_owned);
                self.state.folder = payload["cwd"].as_str().map(str::to_owned);
                let provider = payload["model_provider"].as_str();
                self.state.provider = provider.filter(|p| *p != "openai").map(str::to_owned);
                self.state.helper |= !payload["source"]["subagent"].is_null();
            }
            "turn_context" => {
                self.state.model = word(&payload["model"]).to_owned();
                self.state.turn = word(&payload["turn_id"]).to_owned();
            }
            "event_msg" if payload["type"] == "token_count" => self.counted(&payload["info"]),
            "response_item" => return payload["type"] == "message",
            "event_msg" => {
                return matches!(
                    word(&payload["type"]),
                    "user_message" | "agent_message" | "item_completed"
                );
            }
            _ => {}
        }
        false
    }

    /// The counter of a Codex conversation, with the last request beside it.
    fn counted(&mut self, info: &Value) {
        let read = |usage: &Value| {
            let count = |key: &str| count(&usage[key]);
            [
                count("input_tokens"),
                count("cached_input_tokens"),
                count("cache_write_input_tokens"),
                count("output_tokens"),
                count("total_tokens"),
            ]
        };
        if !info["total_token_usage"].is_object() {
            return;
        }
        let total = read(&info["total_token_usage"]);
        // The counter is written again when only the limits changed.
        let before = self.state.total.replace(total);
        if before == Some(total) {
            return;
        }
        let last = if info["last_token_usage"].is_object() {
            read(&info["last_token_usage"])
        } else {
            let before = before.unwrap_or_default();
            std::array::from_fn(|i| total[i].saturating_sub(before[i]))
        };
        let [input, cached, write, output, _] = last;
        let turn = if self.state.turn.is_empty() {
            self.state.time.to_string()
        } else {
            self.state.turn.clone()
        };
        let key = key(&["codex", &turn, &format!("{total:?}{last:?}")]);
        let tokens = Tokens {
            input: input.saturating_sub(cached + write),
            cached,
            write,
            write_long: 0,
            output,
        };
        let model = match &self.state.provider {
            Some(provider) => format!("{provider}/{}", self.state.model),
            None => self.state.model.clone(),
        };
        self.spend(key, &model, tokens, None);
    }

    fn gemini(&mut self, message: &Value) -> bool {
        let tokens = &message["tokens"];
        if tokens.is_object() {
            let cached = count(&tokens["cached"]);
            let used = Tokens {
                input: count(&tokens["input"]).saturating_sub(cached) + count(&tokens["tool"]),
                cached,
                output: count(&tokens["output"]) + count(&tokens["thoughts"]),
                ..Tokens::default()
            };
            let key = key(&["gemini", word(&message["id"])]);
            self.spend(key, word(&message["model"]), used, None);
        }
        true
    }

    fn opencode(&mut self, message: &Value) -> bool {
        let tokens = &message["tokens"];
        if tokens.is_object() {
            let cache = &tokens["cache"];
            let used = Tokens {
                input: count(&tokens["input"]),
                cached: count(&cache["read"]),
                write: count(&cache["write"]),
                write_long: 0,
                output: count(&tokens["output"]) + count(&tokens["reasoning"]),
            };
            let (model, provider) = (
                word(&message["model"]["id"]),
                word(&message["model"]["providerID"]),
            );
            // Others sell the same models at prices of their own.
            let model = if matches!(provider, "anthropic" | "openai" | "google" | "") {
                model.to_owned()
            } else {
                format!("{provider}/{model}")
            };
            let cost = message["cost"].as_f64().filter(|c| *c > 0.0);
            self.spend(key(&["opencode", word(&message["id"])]), &model, used, cost);
        }
        true
    }
}

fn title(text: &str) -> Option<String> {
    let line = text.lines().find(|l| !l.trim().is_empty())?;
    let words: Vec<_> = line.split_whitespace().collect();
    Some(words.join(" ").chars().take(TITLE).collect())
}
