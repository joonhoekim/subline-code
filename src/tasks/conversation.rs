//! `slc task read`: what a worker's agent said and did, from the record that the
//! agent keeps. A cursor says where the next reading goes on.
use super::{Options, observe::Observer, place};
use crate::{
    sessions::{self, clean},
    transcript::{
        Kind,
        entries::{self, Body, Entry},
        excerpt, layout,
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};
use subline_core::{Assigned, Store};
use subline_terminal_proto::{SessionInfo, Stream};

/// As many turns of the user as one reading without a cursor looks back.
const TURNS: usize = 1;
const LIMIT: usize = 50;

/// Remember where the agent of a run keeps its conversation. The session forgets
/// it when the agent ends.
pub(super) fn keep(db: &mut Store, run: i64, session: &SessionInfo) -> Result<()> {
    let Some(agent) = session.agents.first() else {
        return Ok(());
    };
    let now = (agent.transcript.clone(), agent.resume.clone());
    // Most looks change nothing, and a reader must not wait for the store.
    if db.record_of(run)? != now {
        db.keep_record(run, now.0.as_deref(), now.1.as_deref())?;
    }
    Ok(())
}

/// The same for the worker that runs this command.
pub(crate) fn keep_own(db: &mut Store, run: i64, daemon: &Path, session: &str) -> Result<()> {
    let list = sessions::list(&mut sessions::hello(Stream::connect(daemon)?)?)?;
    match list.iter().find(|s| s.id.0.to_string() == session) {
        Some(session) => keep(db, run, session),
        None => Ok(()),
    }
}

/// Where a reading ended. The tag tells one record from another, because the
/// agent can begin a new one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cursor {
    at: u64,
    tag: u16,
}

fn tag(path: &Path) -> u16 {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    hasher.finish() as u16
}

impl Cursor {
    fn parse(text: &str) -> Option<Self> {
        let (at, tag) = text.split_once('-')?;
        Some(Self {
            at: at.parse().ok()?,
            tag: u16::from_str_radix(tag, 16).ok()?,
        })
    }

    fn text(self) -> String {
        format!("{}-{:04x}", self.at, self.tag)
    }
}

struct Part {
    entries: Vec<Entry>,
    next: u64,
    /// Whether more follows, and whether something before it was left out.
    more: bool,
    earlier: bool,
}

/// Thoughts and totals are left out, and so is the late result of a call that an
/// earlier reading showed, unless the call failed.
fn told(entry: &Entry) -> bool {
    match &entry.body {
        Body::User(_) | Body::Answer(_) | Body::Error(_) | Body::Note(_) => true,
        Body::Tool { name, failed, .. } => *failed || name != "Result",
        Body::Thinking(_) | Body::Changed(_) | Body::Total { .. } => false,
    }
}

fn latest(path: &Path, kind: Kind, turns: usize, limit: usize) -> std::io::Result<Part> {
    let (lines, above) = excerpt::last(path, kind, turns)?;
    let all = entries::build(&lines);
    let asked = |e: &Entry| matches!(e.body, Body::User(_));
    let turn = all.iter().rev().filter(|e| asked(e)).nth(turns - 1);
    let from = turn.map_or(0, |e| e.key.0);
    let mut kept: Vec<Entry> = all.iter().filter(|e| told(e)).cloned().collect();
    let count = kept.len();
    kept.retain(|e| e.key.0 >= from);
    let kept = kept.split_off(kept.len().saturating_sub(limit));
    Ok(Part {
        earlier: above || kept.len() < count,
        entries: kept,
        next: lines.last().map_or(0, |l| after(kind, l.at)),
        more: false,
    })
}

/// The place after the last line. A message of the other kinds can still grow, so
/// the last one is read again.
fn after(kind: Kind, last: u64) -> u64 {
    last + u64::from(!kind.whole())
}

fn since(path: &Path, kind: Kind, at: u64, limit: usize) -> std::io::Result<Part> {
    // The reader starts at a line, and the cursor may be behind its start.
    let (mut lines, mut more) = excerpt::from(path, kind, at.saturating_sub(1), 1000)?;
    // A cursor comes after something that was read, unless the record was
    // written anew since. Then nothing would ever follow it.
    if at > 0 && lines.is_empty() && !more {
        return Err(std::io::Error::other(
            "it is shorter than at that reading. Read it without --after",
        ));
    }
    lines.retain(|l| l.at >= at);
    let mut next = lines.last().map_or(at, |l| after(kind, l.at));
    let mut kept: Vec<Entry> = entries::build(&lines).into_iter().filter(told).collect();
    if kept.len() > limit {
        // One line can hold several entries, and a cursor names a line.
        let line = |i: usize| kept.get(i).map(|e| e.key.0);
        let mut cut = limit;
        while cut > 0 && line(cut - 1) == line(cut) {
            cut -= 1;
        }
        if cut == 0 {
            cut = kept.iter().take_while(|e| Some(e.key.0) == line(0)).count();
        }
        if let Some(rest) = line(cut) {
            (next, more) = (rest, true);
        }
        kept.truncate(cut);
    }
    Ok(Part {
        entries: kept,
        next,
        more,
        earlier: false,
    })
}

/// The agent's report while its session lives, and what was kept of it later.
fn record(db: &mut Store, run: &Assigned) -> Result<(PathBuf, Kind)> {
    if let Some(at) = &run.place
        && let Some((_, list)) = Observer::new().daemon(&at.daemon)
        && let Some(session) = place::session(list, at)
    {
        keep(db, run.run, session)?;
    }
    let (transcript, resume) = db.record_of(run.run)?;
    Kind::of(resume.as_deref(), transcript.as_deref()).with_context(|| {
        format!(
            "No conversation of R{} is known. slc reads those of Claude Code, Codex, Gemini CLI and OpenCode, and learns of them through the slt hook. Look at its session instead.",
            run.run
        )
    })
}

fn entry(entry: &Entry) -> Value {
    let (role, text, tool, failed) = match &entry.body {
        Body::User(text) => ("user", &**text, None, None),
        Body::Answer(text) => ("agent", &**text, None, None),
        Body::Error(text) => ("error", text.as_str(), None, None),
        Body::Tool {
            name,
            summary,
            failed,
            ..
        } => ("tool", summary.as_str(), Some(name), Some(failed)),
        Body::Note(text) => ("note", text.as_str(), None, None),
        Body::Thinking(_) | Body::Changed(_) | Body::Total { .. } => ("note", "", None, None),
    };
    json!({"role": role, "text": text, "tool": tool, "failed": failed})
}

fn print(entry: &Value) {
    let word = |name: &str| entry[name].as_str().unwrap_or_default();
    let failed = if entry["failed"] == true {
        " (failed)"
    } else {
        ""
    };
    match entry["tool"].as_str() {
        Some(tool) => println!("tool{failed}\n  | {} {}", clean(tool), clean(word("text"))),
        None => {
            println!("{}", word("role"));
            for line in word("text").lines() {
                println!("  | {}", layout::plain(line));
            }
        }
    }
}

pub(crate) fn run(db: &mut Store, run: i64, mut options: Options) -> Result<()> {
    let as_json = options.flag("--json");
    let mut number = |name: &str, usual: usize| -> Result<Option<usize>> {
        let Some(text) = options.take(name)? else {
            return Ok(None);
        };
        let number = text.parse().ok().filter(|n| (1..=1000).contains(n));
        ensure!(
            number.is_some(),
            "{name} takes a number from 1 to 1000, {usual} unless told otherwise"
        );
        Ok(number)
    };
    let turns = number("--turns", TURNS)?;
    let limit = number("--limit", LIMIT)?.unwrap_or(LIMIT);
    let cursor = options.take("--after")?;
    options.done()?;
    ensure!(
        cursor.is_none() || turns.is_none(),
        "--turns is for a reading without --after"
    );
    // Also an earlier attempt, or one of a task that was cancelled.
    let runs = db.tree(run)?;
    let run = runs
        .iter()
        .find(|r| r.run == run)
        .with_context(|| format!("no run R{run}"))?;
    let (path, kind) = record(db, run)?;
    let tag = tag(&path);
    let part = match cursor {
        Some(text) => {
            let cursor =
                Cursor::parse(&text).context("--after takes a cursor that read printed")?;
            if cursor.tag != tag {
                bail!(
                    "The agent of R{} is in another conversation now. Read it without --after.",
                    run.run
                );
            }
            since(&path, kind, cursor.at, limit)
        }
        None => latest(&path, kind, turns.unwrap_or(TURNS), limit),
    };
    let part = part.with_context(|| format!("Cannot read {}", path.display()))?;
    let next = Cursor { at: part.next, tag }.text();
    let entries: Vec<Value> = part.entries.iter().map(entry).collect();
    if as_json {
        println!(
            "{}",
            json!({
                "run": run.run, "agent": kind.agent(), "record": path, "cursor": next,
                "more": part.more, "earlier": part.earlier, "untrusted_entries": entries,
            })
        );
        return Ok(());
    }
    if part.earlier {
        println!("Earlier ones are left out. See --turns and --limit.");
    }
    entries.iter().for_each(print);
    let word = match (entries.is_empty(), part.more) {
        (true, _) => "Nothing new.",
        (_, true) => "The record goes on.",
        _ => "This is the end for now.",
    };
    println!("{word} Continue with --after {next}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, io::Write};

    fn said(part: &Part) -> Vec<String> {
        let text = |e: &Entry| entry(e)["text"].as_str().unwrap().to_owned();
        part.entries.iter().map(text).collect()
    }

    #[test]
    fn a_reading_goes_on_where_the_last_one_ended() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        let mut file = File::create(&path).unwrap();
        let mut say = |role: &str, texts: &[&str]| {
            let parts: Vec<_> = texts
                .iter()
                .map(|t| json!({"type": "text", "text": t}))
                .collect();
            let message = json!({"role": role, "content": parts});
            writeln!(file, "{}", json!({"type": role, "message": message})).unwrap();
        };
        say("user", &["one"]);
        say("assistant", &["first"]);
        say("user", &["two"]);
        say("assistant", &["second"]);
        let part = latest(&path, Kind::Claude, 1, 9).unwrap();
        assert_eq!(said(&part), ["two", "second"]);
        assert!(part.earlier && !part.more);
        assert_eq!(said(&latest(&path, Kind::Claude, 2, 9).unwrap()).len(), 4);
        assert_eq!(
            said(&latest(&path, Kind::Claude, 2, 1).unwrap()),
            ["second"]
        );

        let nothing = since(&path, Kind::Claude, part.next, 9).unwrap();
        assert_eq!((said(&nothing).len(), nothing.next), (0, part.next));
        say("assistant", &["a", "b"]);
        say("assistant", &["c"]);
        // Both parts of one line stay together.
        let part = since(&path, Kind::Claude, part.next, 1).unwrap();
        assert_eq!(said(&part), ["a", "b"]);
        assert!(part.more);
        let part = since(&path, Kind::Claude, part.next, 1).unwrap();
        assert_eq!(said(&part), ["c"]);
        assert!(!part.more);
        assert_eq!(said(&since(&path, Kind::Claude, 0, 9).unwrap()).len(), 7);
        let error = since(&path, Kind::Claude, 1 << 40, 9).err().unwrap();
        assert!(error.to_string().contains("without --after"));
    }

    #[test]
    fn a_cursor_reads_back_as_it_was() {
        let cursor = Cursor { at: 12, tag: 10 };
        assert_eq!(Cursor::parse(&cursor.text()), Some(cursor));
        for wrong in ["", "12", "x-000a", "12-g"] {
            assert_eq!(Cursor::parse(wrong), None);
        }
    }
}
