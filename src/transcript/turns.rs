//! What the edits of one turn changed. They come from the record, so they show
//! what the agent did and not what became of the files since.
use super::{
    Kind,
    entries::{Body, Entry, build, span},
    excerpt, whole,
};
use crate::changes::patch::Patch;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

/// A turn by the line of its record, or the message, that starts it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Turn {
    pub path: PathBuf,
    pub kind: Kind,
    pub at: u64,
}

/// A file with the lines that edits added and removed.
#[derive(Clone, Debug, PartialEq)]
pub struct Touched {
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

/// The patch of a finished edit. One that failed or was refused changed nothing.
pub fn edit(body: &Body) -> Option<&str> {
    match body {
        Body::Tool {
            diff,
            failed: false,
            result: Some(_),
            ..
        } if !diff.is_empty() => Some(diff),
        _ => None,
    }
}

/// The files of the edits, in the order in which they were first changed.
pub fn files(entries: &[Entry]) -> Vec<Touched> {
    let mut files: Vec<Touched> = vec![];
    let mut known: HashMap<&str, usize> = HashMap::new();
    for patch in entries.iter().filter_map(|e| edit(&e.body)) {
        let mut at = None;
        for line in patch.lines() {
            if let Some(names) = line.strip_prefix("diff --git a/") {
                // Both names are the same, with " b/" between them.
                let path = names.get(..names.len().saturating_sub(3) / 2);
                let path = path.unwrap_or(names);
                at = Some(*known.entry(path).or_insert_with(|| {
                    files.push(Touched {
                        path: path.into(),
                        added: 0,
                        removed: 0,
                    });
                    files.len() - 1
                }));
            } else if let Some(at) = at {
                files[at].added += usize::from(line.starts_with('+'));
                files[at].removed += usize::from(line.starts_with('-'));
            }
        }
    }
    files
}

impl Turn {
    /// Changes whenever the record does. None when that cannot be told.
    pub fn stamp(&self) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        if self.kind.whole() {
            whole::stamp(&self.path, self.kind)
                .ok()?
                .1
                .hash(&mut hasher);
        } else {
            let meta = self.path.metadata().ok()?;
            (meta.len(), meta.modified().ok()?).hash(&mut hasher);
        }
        Some(hasher.finish())
    }

    /// The edits by file. The hunks of a file that was changed several times
    /// follow in the order of the changes.
    pub fn patch(&self, root: &Path, limit: usize, hide_space: bool) -> Result<Patch, String> {
        let (lines, cut) = excerpt::from(&self.path, self.kind, self.at, 1)
            .map_err(|e| format!("Cannot read the record · {e}"))?;
        let entries = build(&lines);
        let range = span(&entries, 0).ok_or("This turn is not in the record any more")?;
        let mut all = Patch {
            // The rest of the turn was not read.
            truncated: cut && range.end == entries.len(),
            ..Patch::default()
        };
        let (mut known, mut count) = (HashMap::new(), 0);
        for text in entries[range].iter().filter_map(|e| edit(&e.body)) {
            let patch = Patch::parse(text.as_bytes(), limit - count);
            all.truncated |= patch.truncated;
            for mut file in patch.files {
                count += file.lines.len();
                // Each edit by itself: the lines of a later one can come first.
                file.shape(None, None, hide_space);
                file.fixed = true;
                if let Ok(path) = file.path.strip_prefix(root) {
                    file.path = path.into();
                }
                match known.get(&file.path) {
                    Some(&at) => {
                        let old: &mut crate::changes::patch::File = &mut all.files[at];
                        old.append(file);
                    }
                    None => {
                        known.insert(file.path.clone(), all.files.len());
                        all.files.push(file);
                    }
                }
            }
            if count >= limit {
                all.truncated = true;
                break;
            }
        }
        Ok(all)
    }
}
