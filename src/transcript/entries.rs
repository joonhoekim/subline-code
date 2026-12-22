//! What the view lists: messages, and tool calls joined with their results.
use super::{
    Event,
    reader::Line,
    turns::{self, Touched},
};
use std::{collections::HashMap, ops::Range, sync::Arc};

/// The line in the file and the position within it. Loading more of the file
/// does not change it.
pub type Key = (u64, u32);

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    User(Arc<str>),
    Answer(Arc<str>),
    Thinking(Arc<str>),
    Tool {
        name: String,
        summary: String,
        input: Arc<str>,
        result: Option<Arc<str>>,
        failed: bool,
        diff: Arc<str>,
    },
    Note(String),
    Error(String),
    /// After a turn: the files its edits changed.
    Changed(Vec<Touched>),
    /// After a turn: the model, the tokens it last read and those it wrote.
    Total {
        model: Option<String>,
        read: u64,
        wrote: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub key: Key,
    /// The line of a tool's result.
    pub result_at: Option<u64>,
    pub body: Body,
}

#[derive(Default)]
struct Total {
    model: Option<String>,
    read: u64,
    /// The last count of each answer. One answer can take several records,
    /// and each repeats the count so far.
    wrote: Vec<(Option<String>, u64)>,
}

impl Total {
    fn entry(&mut self, key: Key) -> Option<Entry> {
        let wrote = self.wrote.drain(..).map(|(_, n)| n).sum();
        let read = std::mem::take(&mut self.read);
        (read + wrote > 0).then(|| Entry {
            key,
            result_at: None,
            body: Body::Total {
                model: self.model.clone(),
                read,
                wrote,
            },
        })
    }
}

pub fn build(lines: &[Line]) -> Vec<Entry> {
    let mut all: Vec<Entry> = vec![];
    let mut calls: HashMap<&str, usize> = HashMap::new();
    let mut total = Total::default();
    let mut turn = 0;
    for line in lines {
        for (n, event) in line.events.iter().flatten().enumerate() {
            let key = (line.at, n as u32 * 3 + 2);
            let body = match event {
                Event::User(text) => {
                    let body = Body::User(text.clone());
                    if repeated(&all[turn..], &body) {
                        continue;
                    }
                    let changed = changed(&all, turn, (line.at, n as u32 * 3));
                    all.extend(changed);
                    all.extend(total.entry((line.at, n as u32 * 3 + 1)));
                    turn = all.len();
                    body
                }
                Event::Answer(text) => {
                    let body = Body::Answer(text.clone());
                    if repeated(&all[turn..], &body) {
                        continue;
                    }
                    body
                }
                Event::Thinking(text) => Body::Thinking(text.clone()),
                Event::Note(text) => Body::Note(text.clone()),
                Event::Error(text) => Body::Error(text.clone()),
                Event::Usage {
                    answer,
                    model,
                    read,
                    wrote,
                } => {
                    if model.is_some() {
                        total.model.clone_from(model);
                    }
                    if read + wrote > 0 {
                        total.read = *read;
                        match total.wrote.last_mut() {
                            Some((last, n)) if answer.is_some() && last == answer => *n = *wrote,
                            _ => total.wrote.push((answer.clone(), *wrote)),
                        }
                    }
                    continue;
                }
                Event::Call {
                    id,
                    name,
                    summary,
                    input,
                    diff,
                } => {
                    calls.insert(id, all.len());
                    Body::Tool {
                        name: name.clone(),
                        summary: summary.clone(),
                        input: input.clone(),
                        result: None,
                        failed: false,
                        diff: diff.clone(),
                    }
                }
                Event::Edit { id, diff: made } => {
                    if let Some(entry) = calls.get(id.as_str()).and_then(|&i| all.get_mut(i))
                        && let Body::Tool { diff, .. } = &mut entry.body
                    {
                        // Nothing in place of a patch that did not land.
                        *diff = made.clone();
                        continue;
                    }
                    if made.is_empty() {
                        continue;
                    }
                    Body::Tool {
                        name: "Edit".into(),
                        summary: super::edits::names(made),
                        input: "".into(),
                        result: Some("".into()),
                        failed: false,
                        diff: made.clone(),
                    }
                }
                Event::Result {
                    id,
                    text,
                    failed: bad,
                    diff: made,
                } => {
                    if let Some(entry) = calls.get(id.as_str()).and_then(|&i| all.get_mut(i))
                        && let Body::Tool {
                            result,
                            failed,
                            diff,
                            ..
                        } = &mut entry.body
                    {
                        *result = Some(text.clone());
                        *failed = *bad;
                        if !made.is_empty() {
                            *diff = made.clone();
                        }
                        entry.result_at = Some(line.at);
                        continue;
                    }
                    // Its call is in a part that is not loaded.
                    Body::Tool {
                        name: "Result".into(),
                        summary: "of an earlier call".into(),
                        input: "".into(),
                        result: Some(text.clone()),
                        failed: *bad,
                        diff: made.clone(),
                    }
                }
            };
            all.push(Entry {
                key,
                result_at: None,
                body,
            });
        }
    }
    if let Some(last) = lines.last() {
        all.extend(changed(&all, turn, (last.at, u32::MAX - 1)));
        all.extend(total.entry((last.at, u32::MAX)));
    }
    all
}

/// A record can hold a message twice, as a message and as a finished item,
/// with nothing said in between.
fn repeated(turn: &[Entry], body: &Body) -> bool {
    let mut said = turn
        .iter()
        .rev()
        .filter(|e| matches!(e.body, Body::User(_) | Body::Answer(_)));
    said.next().is_some_and(|e| e.body == *body)
}

/// The files that the turn from `start` on changed.
fn changed(all: &[Entry], start: usize, key: Key) -> Option<Entry> {
    let turn = &all[start.min(all.len())..];
    let files = turns::files(turn);
    (!files.is_empty()).then_some(Entry {
        key,
        result_at: None,
        body: Body::Changed(files),
    })
}

/// The turn that has entry `index`. None when its start is not there.
pub fn span(entries: &[Entry], index: usize) -> Option<Range<usize>> {
    let user = |e: &Entry| matches!(e.body, Body::User(_));
    let start = entries.get(..=index)?.iter().rposition(user)?;
    let end = entries[start + 1..].iter().position(user);
    Some(start..end.map_or(entries.len(), |n| start + 1 + n))
}

/// The user's text and the answers of the turn that has entry `index`.
pub fn turn(entries: &[Entry], index: usize) -> Option<String> {
    let said = entries[span(entries, index)?]
        .iter()
        .filter_map(|e| match &e.body {
            Body::User(text) | Body::Answer(text) => Some(&**text),
            _ => None,
        });
    Some(said.collect::<Vec<_>>().join("\n\n"))
}
