//! Records whose earlier parts can change: a file that is replayed, or rows of
//! a database. They are read whole, and a position is the number of a message.
use super::{
    Decoded, Kind, gemini,
    job::{Change, Loaded, Range, Request, Want},
    opencode,
    reader::{self, Id, Line},
};
use serde_json::Value;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    io,
    path::Path,
};

/// More of one conversation is not read.
pub const LIMIT: u64 = 64 * 1024 * 1024;

/// Differs whenever the contents may differ, without reading them.
pub fn stamp(path: &Path, kind: Kind) -> io::Result<Id> {
    let mut hasher = DefaultHasher::new();
    match kind {
        Kind::OpenCode => opencode::stamp(path)?.hash(&mut hasher),
        _ => gemini::stamp(path)?.hash(&mut hasher),
    }
    Ok(Id(u64::MAX, hasher.finish()))
}

/// Each message as its format reads it.
pub fn messages(path: &Path, kind: Kind) -> io::Result<Vec<Value>> {
    match kind {
        Kind::OpenCode => opencode::messages(path),
        _ => gemini::read(path).map(|(_, all)| all),
    }
}

pub fn lines(path: &Path, kind: Kind) -> io::Result<(u64, Vec<Line>)> {
    let format = kind.format();
    let all = messages(path, kind)?;
    let decode = |(i, message): (usize, &Value)| {
        let events = match format.decode(message) {
            Decoded::Events(events) => Some(events),
            Decoded::Hidden => return None,
            Decoded::Unknown => None,
        };
        Some(Line {
            at: i as u64,
            events,
        })
    };
    Ok((
        all.len() as u64,
        all.iter().enumerate().filter_map(decode).collect(),
    ))
}

pub fn load(request: &Request) -> io::Result<Loaded> {
    let (path, kind) = (&request.path, request.kind);
    let id = stamp(path, kind)?;
    if let Some(range) = request.have
        && range.id == id
        && matches!(request.want, Want::Follow | Want::Older | Want::Newer)
    {
        return Ok(Loaded {
            change: Change::None,
            range,
            lines: vec![],
            more: false,
            target: None,
        });
    }
    let (end, lines) = lines(path, kind)?;
    let find = |from: u64, back: bool, wanted: &dyn Fn(&Line) -> bool| {
        let split = lines.partition_point(|l| l.at < from);
        let found = if back {
            lines[..split].iter().rev().find(|l| wanted(l))
        } else {
            lines[split..].iter().find(|l| wanted(l))
        };
        found.map(|l| l.at)
    };
    let target = match &request.want {
        Want::Find { query, from, back } => find(*from, *back, &|line| {
            let events = line.events.as_deref();
            events.is_some_and(|events| reader::shows(events, query))
        }),
        Want::User { from, back } => find(*from, *back, &|line| {
            line.events.as_deref().is_some_and(reader::asks)
        }),
        _ => None,
    };
    let change = match (request.have, &request.want) {
        (None, _) | (_, Want::Latest) => Change::Replace,
        _ => Change::Refresh,
    };
    Ok(Loaded {
        change,
        range: Range { id, start: 0, end },
        lines,
        more: false,
        target,
    })
}

#[cfg(test)]
mod tests;
