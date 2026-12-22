//! Questions to the index. The words come from it, and the text to show is
//! read from the record at the place the index names.
use super::{
    price::Prices,
    scan::{Tokens, Who},
    store::Store,
};
use crate::transcript::{Decoded, Event, Kind, whole};
use anyhow::Result;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsStr,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

/// The bytes of a line that is read again for its text.
const LINE: u64 = 32 * 1024 * 1024;
const BEFORE: usize = 40;
const AFTER: usize = 260;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub agent: Option<Kind>,
    /// A checkout. Its worktrees and the folders in it belong to it.
    pub project: Option<PathBuf>,
    /// Milliseconds since 1970, from and before.
    pub since: Option<u64>,
    pub until: Option<u64>,
}

impl Filter {
    fn holds(&self, time: u64) -> bool {
        self.since.is_none_or(|t| time >= t) && self.until.is_none_or(|t| time < t)
    }
}

/// A conversation in a list of results.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub path: PathBuf,
    pub kind: Kind,
    pub id: Option<String>,
    pub folder: Option<String>,
    /// The main checkout of the folder, or the folder.
    pub project: String,
    pub title: Option<String>,
    pub updated: u64,
    pub helper: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub conversation: usize,
    /// Where the record has the message, and when it was written.
    pub at: u64,
    pub time: u64,
    pub who: Who,
    pub before: String,
    pub matched: String,
    pub after: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub conversations: Vec<Conversation>,
    pub hits: Vec<Hit>,
    /// The messages that match, with those that are not listed.
    pub total: usize,
    /// Older conversations whose words the index has no room for.
    pub left_out: usize,
}

fn stands_alone(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11ff | 0x2e80..=0x2fff | 0x3040..=0x31ff | 0x3400..=0x4dbf | 0x4e00..=0x9fff
        | 0xa960..=0xa97f | 0xac00..=0xd7ff | 0xf900..=0xfaff | 0x20000..=0x3ffff)
}

/// Text for the index. Korean, Chinese and Japanese are found by any part of a
/// word, so each of their letters counts as one.
pub fn spaced(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len() + text.len() / 4);
    for c in text.chars() {
        if stands_alone(c) {
            spaced.push(' ');
            spaced.push(c);
            spaced.push(' ');
        } else {
            spaced.push(c);
        }
    }
    spaced
}

/// The words to look for. Quotes keep several together.
pub fn terms(words: &str) -> Vec<String> {
    let mut terms = vec![];
    for (i, part) in words.split('"').enumerate() {
        if i % 2 == 1 {
            terms.push(part.trim().to_owned());
        } else {
            terms.extend(part.split_whitespace().map(str::to_owned));
        }
    }
    terms.retain(|t| t.chars().any(char::is_alphanumeric));
    terms
}

/// Every term has to be there. The last word of each can go on.
fn expression(terms: &[String]) -> String {
    let term = |t: &String| {
        let open = t.chars().last().is_some_and(|c| !stands_alone(c));
        format!("\"{}\"{}", spaced(t), if open { "*" } else { "" })
    };
    terms.iter().map(term).collect::<Vec<_>>().join(" AND ")
}

/// The text of a file that says where a checkout is. A folder that a record
/// names can hold anything, also a pipe that never ends.
fn small(path: &Path) -> Option<String> {
    let mut file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let mut text = String::new();
    let file = file.metadata().ok()?.is_file().then_some(&mut file)?;
    file.take(16 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The main checkout a folder belongs to, by the files Git leaves there.
pub fn project(folder: &Path) -> PathBuf {
    if !folder.is_dir() {
        return folder.to_owned();
    }
    for dir in folder.ancestors() {
        let git = dir.join(".git");
        let Ok(meta) = git.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            return dir.to_owned();
        }
        let linked = small(&git).and_then(|text| {
            let path = text.trim().strip_prefix("gitdir: ")?;
            let (main, _) = path.split_once("/.git/worktrees/")?;
            Some(PathBuf::from(main)).filter(|p| p.is_absolute())
        });
        return linked.unwrap_or_else(|| dir.to_owned());
    }
    folder.to_owned()
}

/// Every conversation the filter lets through, by its number in the index.
fn conversations(db: &Connection, filter: &Filter) -> Result<HashMap<i64, Conversation>> {
    let mut rows = db.prepare(
        "SELECT id, path, agent, conversation, folder, title, updated, helper, main
        FROM record",
    )?;
    let mut rows = rows.query([])?;
    let mut projects: HashMap<String, PathBuf> = HashMap::new();
    let wanted = filter.project.as_deref().map(project);
    let mut all = HashMap::new();
    while let Some(row) = rows.next()? {
        let agent: String = row.get(2)?;
        let Some(kind) = Kind::named(&agent) else {
            continue;
        };
        let folder: Option<String> = row.get(4)?;
        let noted: Option<String> = row.get(8)?;
        let known = folder.as_ref().map(|folder| {
            let main = projects.entry(folder.clone());
            &*main.or_insert_with(|| match noted {
                Some(main) if !Path::new(folder).is_dir() => main.into(),
                _ => project(Path::new(folder)),
            })
        });
        let within = |wanted: &PathBuf| {
            known.is_some_and(|k| k.starts_with(wanted))
                || folder
                    .as_ref()
                    .is_some_and(|f| Path::new(f).starts_with(wanted))
        };
        if filter.agent.is_some_and(|a| a != kind) || !wanted.as_ref().is_none_or(within) {
            continue;
        }
        let path: Vec<u8> = row.get(1)?;
        let conversation = Conversation {
            path: OsStr::from_bytes(&path).into(),
            kind,
            id: row.get(3)?,
            project: known.map_or("", |k| k.to_str().unwrap_or("")).to_owned(),
            folder,
            title: row.get(5)?,
            updated: row.get::<_, i64>(6)? as u64,
            helper: row.get(7)?,
        };
        all.insert(row.get(0)?, conversation);
    }
    Ok(all)
}

/// The messages with all of the words, or the latest conversations when there
/// are none. The newest come first.
pub fn search(store: &Store, words: &str, filter: &Filter, limit: usize) -> Result<Found> {
    let db = &store.db;
    let mut known = conversations(db, filter)?;
    known.retain(|_, c| !c.helper);
    let left_out = "SELECT count(*) FROM record WHERE NOT indexed AND NOT helper";
    let mut found = Found {
        left_out: db.query_row(left_out, [], |r| r.get::<_, i64>(0))? as usize,
        ..Found::default()
    };
    let terms = terms(words);
    if terms.is_empty() {
        if words.trim().is_empty() {
            let mut all: Vec<_> = known.into_values().collect();
            all.retain(|c| c.title.is_some() && filter.holds(c.updated));
            all.sort_by_key(|c| std::cmp::Reverse(c.updated));
            found.total = all.len();
            all.truncate(limit);
            found.conversations = all;
        }
        return Ok(found);
    }
    // Only the numbers are read for matches that are not listed.
    let mut query = db.prepare_cached(
        "SELECT m.record, m.at, m.time, m.who, m.same FROM words w JOIN message m ON m.id = w.rowid
        WHERE words MATCH ? ORDER BY m.time DESC, m.id DESC",
    )?;
    let mut rows = query.query([expression(&terms)])?;
    let mut said = HashSet::new();
    let mut listed: HashMap<i64, usize> = HashMap::new();
    while let Some(row) = rows.next()? {
        let (record, time): (i64, i64) = (row.get(0)?, row.get(2)?);
        // A conversation that was continued or split repeats what was said.
        if !known.contains_key(&record)
            || !filter.holds(time as u64)
            || !said.insert(row.get::<_, i64>(4)?)
        {
            continue;
        }
        found.total += 1;
        if found.hits.len() == limit {
            continue;
        }
        let conversation = *listed.entry(record).or_insert_with(|| {
            found.conversations.push(known[&record].clone());
            found.conversations.len() - 1
        });
        let agent: i64 = row.get(3)?;
        found.hits.push(Hit {
            conversation,
            at: row.get::<_, i64>(1)? as u64,
            time: time as u64,
            who: if agent == 1 { Who::Agent } else { Who::User },
            before: String::new(),
            matched: String::new(),
            after: String::new(),
        });
    }
    let mut texts = Texts::default();
    let conversations = &found.conversations;
    found.hits.retain_mut(|hit| {
        let conversation = &conversations[hit.conversation];
        let Some(text) = texts.read(conversation, hit, &terms) else {
            // The record is gone or changed. The next update sees that too.
            return false;
        };
        (hit.before, hit.matched, hit.after) = excerpt(&text, &terms);
        true
    });
    Ok(found)
}

/// Reads messages again. The records that are read whole are kept meanwhile.
#[derive(Default)]
struct Texts {
    whole: Option<(PathBuf, Vec<Value>)>,
}

impl Texts {
    fn read(&mut self, of: &Conversation, hit: &Hit, terms: &[String]) -> Option<String> {
        let line;
        let record = if matches!(of.kind, Kind::Claude | Kind::Codex) {
            line = line_at(&of.path, hit.at)?;
            &line
        } else {
            if self.whole.as_ref().is_none_or(|(path, _)| *path != of.path) {
                let all = whole::messages(&of.path, of.kind).ok()?;
                self.whole = Some((of.path.clone(), all));
            }
            self.whole.as_ref()?.1.get(usize::try_from(hit.at).ok()?)?
        };
        let Decoded::Events(events) = of.kind.format().decode(record) else {
            return None;
        };
        let mut texts = events.into_iter().filter_map(|event| match event {
            Event::User(text) if hit.who == Who::User => Some(text),
            Event::Answer(text) if hit.who == Who::Agent => Some(text),
            _ => None,
        });
        // One line can hold several answers.
        let first = texts.next()?;
        if place(&first, terms).is_some() {
            return Some(first.to_string());
        }
        let other = texts.find(|t| place(t, terms).is_some());
        Some(other.unwrap_or(first).to_string())
    }
}

fn line_at(path: &Path, at: u64) -> Option<Value> {
    let mut file = File::options()
        .read(true)
        .custom_flags(nix::libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut line = vec![];
    let mut reader = BufReader::new(file).take(LINE);
    reader.read_until(b'\n', &mut line).ok()?;
    serde_json::from_slice(&line).ok()
}

/// The first place where one of the terms stands, in any case.
fn place(text: &str, terms: &[String]) -> Option<(usize, usize)> {
    let mut lower = String::with_capacity(text.len());
    // Where each byte in lower case comes from.
    let mut from = Vec::with_capacity(text.len() + 1);
    for (at, c) in text.char_indices() {
        for l in c.to_lowercase() {
            lower.push(l);
            from.resize(lower.len(), at);
        }
    }
    from.push(text.len());
    let find = |term: &String| {
        let term = term.to_lowercase();
        let inside = |at: usize| {
            // Words are found from their start, as the index does it.
            let before = lower[..at].chars().next_back();
            let first = term.chars().next().is_some_and(stands_alone);
            !first && before.is_some_and(|c| c.is_alphanumeric() && !stands_alone(c))
        };
        let mut all = lower.match_indices(&term).map(|(at, _)| at);
        let at = all.find(|&at| !inside(at))?;
        Some((from[at], from[at + term.len()]))
    };
    terms.iter().filter_map(find).min()
}

/// A little text around the match, on one line.
fn excerpt(text: &str, terms: &[String]) -> (String, String, String) {
    let join = |text: &str| {
        let mut all = String::new();
        for c in text.chars() {
            if !c.is_whitespace() && !c.is_control() {
                all.push(c);
            } else if !all.ends_with(' ') {
                all.push(' ');
            }
        }
        all
    };
    let (start, end) = place(text, terms).unwrap_or((0, 0));
    let before = &text[..start];
    let from = before.char_indices().rev().take(BEFORE).last();
    let from = from.map_or(0, |(i, _)| i);
    let cut = if from > 0 { "…" } else { "" };
    let after: String = text[end..].chars().take(AFTER).collect();
    (
        format!("{cut}{}", join(&before[from..]).trim_start()),
        join(&text[start..end]),
        join(&after).trim_end().to_owned(),
    )
}

/// The parts tokens can be counted by.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Group {
    /// The local day as YYYY-MM-DD.
    pub day: String,
    pub project: String,
    pub agent: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sum {
    pub requests: u64,
    pub tokens: Tokens,
    /// In dollars, for the requests whose price is known.
    pub cost: f64,
    /// Requests without a known price.
    pub unpriced: u64,
}

impl Sum {
    pub fn add(&mut self, other: &Self) {
        self.requests += other.requests;
        self.tokens.add(&other.tokens);
        self.cost += other.cost;
        self.unpriced += other.unpriced;
    }
}

struct One {
    record: i64,
    time: u64,
    model: String,
    tokens: Tokens,
    cost: Option<f64>,
}

/// The tokens of each group. A request that several records repeat counts
/// once, where it was made first.
pub fn tokens(store: &Store, filter: &Filter, prices: &Prices) -> Result<BTreeMap<Group, Sum>> {
    let known = conversations(&store.db, filter)?;
    let mut rows = store.db.prepare(
        "SELECT key, record, time, model, input, cached, write, write_long, output, cost
        FROM spent ORDER BY key",
    )?;
    let mut rows = rows.query([])?;
    let mut all: BTreeMap<Group, Sum> = BTreeMap::new();
    let mut days: HashMap<u64, String> = HashMap::new();
    let mut count = |one: One| {
        let Some(of) = known.get(&one.record).filter(|_| filter.holds(one.time)) else {
            return;
        };
        // No place changes its clock by less than a quarter of an hour.
        let quarter = one.time / 900_000;
        let day = days.entry(quarter).or_insert_with(|| day(one.time)).clone();
        let cost = prices.cost(&one.model, &day, &one.tokens).or(one.cost);
        let group = Group {
            day,
            project: of.project.clone(),
            agent: of.kind.agent().into(),
            model: one.model,
        };
        all.entry(group).or_default().add(&Sum {
            requests: 1,
            tokens: one.tokens,
            cost: cost.unwrap_or(0.0),
            unpriced: cost.is_none().into(),
        });
    };
    let mut last: Option<(Vec<u8>, One)> = None;
    while let Some(row) = rows.next()? {
        let number = |i: usize| row.get::<_, i64>(i).map(|n| n as u64);
        let key: Vec<u8> = row.get(0)?;
        let one = One {
            record: row.get(1)?,
            time: number(2)?,
            model: row.get(3)?,
            tokens: Tokens {
                input: number(4)?,
                cached: number(5)?,
                write: number(6)?,
                write_long: number(7)?,
                output: number(8)?,
            },
            cost: row.get(9)?,
        };
        match &mut last {
            Some((k, old)) if *k == key => {
                if one.time < old.time {
                    *old = one;
                }
            }
            _ => {
                if let Some((_, done)) = last.replace((key, one)) {
                    count(done);
                }
            }
        }
    }
    if let Some((_, done)) = last {
        count(done);
    }
    Ok(all)
}

/// The local day of a time.
pub fn day(time: u64) -> String {
    let stamp = jiff::Timestamp::from_millisecond(time as i64).unwrap_or_default();
    let zone = jiff::tz::TimeZone::system();
    zone.to_datetime(stamp).date().to_string()
}
