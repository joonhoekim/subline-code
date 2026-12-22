//! The questions of `slc ask`. They are in one private file, which every
//! window and command changes under the lock of its folder, so an answer is
//! taken once and outlives all of them.
use crate::state_file::{Directory, StateFile};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use subline_core::Place;

const FILE: StateFile = StateFile {
    name: "questions.json",
    label: "Questions",
    limit: 4 * 1024 * 1024,
};
/// Open ones, all askers together. More means that something asks in a loop.
const OPEN: usize = 50;
/// Finished ones that are kept to look back at.
const KEPT: usize = 50;
pub const OPTIONS: usize = 9;
const TEXT: usize = 16 * 1024;
const OPTION: usize = 1024;
/// An answer nobody reads is forgotten after this.
pub const UNREAD_MS: u64 = 7 * 24 * 3600 * 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asker {
    /// The bytes of the daemon's socket path.
    pub daemon: Vec<u8>,
    pub session: u64,
    pub process: String,
    pub name: String,
    /// The program in front when it asked, which gets the line about the answer.
    pub program: Option<String>,
}

impl Asker {
    pub fn place(&self) -> Place {
        Place {
            daemon: self.daemon.clone(),
            session: self.session,
            process: self.process.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Open,
    Answered(String),
    /// The user does not want to answer, with a reason that may be empty.
    Declined(String),
    Withdrawn,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub id: u64,
    /// The worktree it is about.
    #[serde(with = "bytes")]
    pub root: PathBuf,
    pub text: String,
    pub options: Vec<String>,
    pub recommended: Option<usize>,
    pub asker: Option<Asker>,
    pub asked_ms: u64,
    pub key: Option<String>,
    pub state: State,
    /// When it was answered, declined or withdrawn.
    pub ended_ms: Option<u64>,
    /// The asker has read the answer.
    pub read_ms: Option<u64>,
    /// A line in the asker's session pointed to the answer.
    pub typed_ms: Option<u64>,
    /// The process that waits for the answer.
    pub waiter: Option<String>,
}

/// A path that need not be UTF-8.
mod bytes {
    use super::*;
    use serde::{Deserializer, Serializer};
    use std::{
        ffi::OsString,
        os::unix::ffi::{OsStrExt, OsStringExt},
    };

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Repr {
        Text(String),
        Bytes(Vec<u8>),
    }

    pub fn serialize<S: Serializer>(path: &Path, s: S) -> Result<S::Ok, S::Error> {
        match path.to_str() {
            Some(text) => Repr::Text(text.into()),
            None => Repr::Bytes(path.as_os_str().as_bytes().to_vec()),
        }
        .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
        Ok(match Repr::deserialize(d)? {
            Repr::Text(text) => text.into(),
            Repr::Bytes(bytes) => OsString::from_vec(bytes).into(),
        })
    }
}

impl Question {
    /// Numbers start over when somebody deletes the file.
    pub fn is(&self, id: u64, asked_ms: u64) -> bool {
        (self.id, self.asked_ms) == (id, asked_ms)
    }

    pub fn open(&self) -> bool {
        self.state == State::Open
    }

    /// Whether the asker still has to hear how it ended.
    pub fn unread(&self) -> bool {
        matches!(self.state, State::Answered(_) | State::Declined(_)) && self.read_ms.is_none()
    }
}

/// What a new question holds.
#[derive(Default)]
pub struct Draft {
    pub root: PathBuf,
    pub text: String,
    pub options: Vec<String>,
    pub recommended: Option<usize>,
    pub asker: Option<Asker>,
    pub key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    last: u64,
    pub questions: Vec<Question>,
}

impl Shelf {
    pub fn get(&self, id: u64) -> Result<&Question> {
        let found = self.questions.iter().find(|q| q.id == id);
        found.with_context(|| format!("no question D{id}, see slc ask list"))
    }

    fn get_mut(&mut self, id: u64) -> Result<&mut Question> {
        let found = self.questions.iter_mut().find(|q| q.id == id);
        found.with_context(|| format!("no question D{id}, see slc ask list"))
    }

    fn prune(&mut self, now: u64) {
        let old = |q: &Question| now.saturating_sub(q.ended_ms.unwrap_or(now)) > UNREAD_MS;
        self.questions.retain(|q| !(q.unread() && old(q)));
        let over = |q: &Question| !q.open() && !q.unread();
        let count = self.questions.iter().filter(|q| over(q)).count();
        let mut drop = count.saturating_sub(KEPT);
        self.questions.retain(|q| {
            let drops = drop > 0 && over(q);
            drop -= usize::from(drops);
            !drops
        });
    }
}

/// Tells one version of the file from the next.
pub type Stamp = Option<(u64, i64, i64)>;

#[derive(Clone, Debug)]
pub struct Questions(PathBuf);

impl Questions {
    pub fn at(dir: &Path) -> Self {
        Self(dir.to_owned())
    }

    /// Each change makes a new file.
    pub fn stamp(&self) -> Stamp {
        let meta = self.0.join(FILE.name).symlink_metadata().ok()?;
        Some((meta.ino(), meta.mtime(), meta.mtime_nsec()))
    }

    pub fn read(&self) -> Result<Shelf> {
        match FILE.read(&self.0)? {
            Some(bytes) => serde_json::from_slice(&bytes).with_context(|| {
                let path = self.0.join(FILE.name);
                format!("{} is damaged. Move it away to go on", path.display())
            }),
            None => Ok(Shelf::default()),
        }
    }

    fn change<T>(&self, change: impl FnOnce(&mut Shelf) -> Result<T>) -> Result<T> {
        let dir = Directory::private(&self.0)?.lock()?;
        let mut shelf = self.read()?;
        let before = shelf.clone();
        let result = change(&mut shelf)?;
        if shelf != before {
            shelf.prune(crate::tasks::now_ms());
            FILE.write(&dir, &serde_json::to_vec(&shelf)?)?;
        }
        Ok(result)
    }

    pub fn ask(&self, draft: Draft) -> Result<u64> {
        let text = draft.text.trim();
        ensure!(!text.is_empty(), "the question is empty");
        ensure!(
            text.len() <= TEXT,
            "use up to {} KB for a question",
            TEXT / 1024
        );
        ensure!(
            draft.options.len() <= OPTIONS,
            "use up to {OPTIONS} options. The user can always write another answer"
        );
        for (i, option) in draft.options.iter().enumerate() {
            ensure!(
                !option.trim().is_empty() && !option.contains('\n') && option.len() <= OPTION,
                "an option is one line of up to {OPTION} bytes"
            );
            ensure!(
                !draft.options[..i].contains(option),
                "two options are the same: {option}"
            );
        }
        if let Some(at) = draft.recommended {
            ensure!(at < draft.options.len(), "--recommend names no option");
        }
        self.change(|shelf| {
            if let Some(key) = &draft.key {
                let mut known = shelf.questions.iter();
                let same = |q: &&Question| {
                    q.key.as_ref() == Some(key)
                        && q.asker.as_ref().map(Asker::place)
                            == draft.asker.as_ref().map(Asker::place)
                };
                if let Some(q) = known.find(same) {
                    ensure!(
                        q.text == text && q.options == draft.options,
                        "request ID already used for a different question"
                    );
                    return Ok(q.id);
                }
            }
            let open = shelf.questions.iter().filter(|q| q.open()).count();
            ensure!(
                open < OPEN,
                "{OPEN} questions wait for the user already. Withdraw some with slc ask withdraw"
            );
            shelf.last += 1;
            shelf.questions.push(Question {
                id: shelf.last,
                root: draft.root,
                text: text.into(),
                options: draft.options,
                recommended: draft.recommended,
                asker: draft.asker,
                asked_ms: crate::tasks::now_ms(),
                key: draft.key,
                state: State::Open,
                ended_ms: None,
                read_ms: None,
                typed_ms: None,
                waiter: None,
            });
            Ok(shelf.last)
        })
    }

    /// Answer or decline a question that is still open. The first one counts.
    pub fn end(&self, id: u64, asked_ms: u64, state: State) -> Result<()> {
        if let State::Answered(answer) = &state {
            ensure!(!answer.trim().is_empty(), "the answer is empty");
        }
        self.change(|shelf| {
            let q = shelf.get_mut(id)?;
            ensure!(q.is(id, asked_ms), "D{id} is another question now");
            match q.state {
                State::Open => {}
                State::Withdrawn => bail!("the question was withdrawn"),
                _ => bail!("the question was answered already"),
            }
            q.state = state;
            q.ended_ms = Some(crate::tasks::now_ms());
            Ok(())
        })
    }

    pub fn withdraw(&self, id: u64) -> Result<()> {
        let q = self.read()?.get(id)?.clone();
        self.end(id, q.asked_ms, State::Withdrawn)
    }

    /// Say that this process waits, so that no line in its session is needed.
    pub fn wait(&self, id: u64, waiter: Option<String>) -> Result<Question> {
        self.change(|shelf| {
            let q = shelf.get_mut(id)?;
            q.waiter = waiter;
            Ok(q.clone())
        })
    }

    pub fn mark_read(&self, id: u64) -> Result<()> {
        self.change(|shelf| {
            let q = shelf.get_mut(id)?;
            if q.unread() {
                q.read_ms = Some(crate::tasks::now_ms());
            }
            Ok(())
        })
    }

    /// Claim the line that points the asker to the answer. False when it has
    /// read it, or another window types the line.
    pub fn claim_line(&self, id: u64, asked_ms: u64) -> Result<bool> {
        self.change(|shelf| {
            let q = shelf.get_mut(id)?;
            let free = q.is(id, asked_ms) && q.unread() && q.typed_ms.is_none();
            if free {
                q.typed_ms = Some(crate::tasks::now_ms());
            }
            Ok(free)
        })
    }

    /// Nothing was typed, so a later look tries again.
    pub fn unclaim_line(&self, id: u64) -> Result<()> {
        self.change(|shelf| {
            shelf.get_mut(id)?.typed_ms = None;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    fn draft(text: &str) -> Draft {
        Draft {
            root: OsStr::from_bytes(b"/repo\xff").into(),
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_question_is_answered_once_and_survives_in_its_file() {
        let temp = tempfile::tempdir().unwrap();
        let store = Questions::at(&temp.path().join("state"));
        assert_eq!(store.stamp(), None);
        let id = store.ask(draft(" Which tab? ")).unwrap();
        let q = Questions::at(&temp.path().join("state"))
            .read()
            .unwrap()
            .get(id)
            .unwrap()
            .clone();
        assert_eq!((q.text.as_str(), q.root), ("Which tab?", draft("").root));
        let before = store.stamp();
        let answer = |text: &str| store.end(id, q.asked_ms, State::Answered(text.into()));
        assert!(answer(" ").is_err());
        assert!(store.end(id, q.asked_ms + 1, State::Withdrawn).is_err());
        let wins = std::thread::scope(|s| {
            let tries: Vec<_> = (0..8).map(|i| s.spawn(move || (i, ()))).collect();
            let tries = tries.into_iter().map(|t| t.join().unwrap().0);
            tries.filter(|i| answer(&i.to_string()).is_ok()).count()
        });
        assert_eq!(wins, 1);
        assert_ne!(store.stamp(), before);
        assert!(
            store
                .withdraw(id)
                .unwrap_err()
                .to_string()
                .contains("answered")
        );
        assert!(store.claim_line(id, q.asked_ms).unwrap());
        assert!(!store.claim_line(id, q.asked_ms).unwrap());
        store.unclaim_line(id).unwrap();
        store.mark_read(id).unwrap();
        assert!(!store.claim_line(id, q.asked_ms).unwrap(), "it was read");
    }

    #[test]
    fn a_repeated_request_asks_once_and_a_loop_is_stopped() {
        let temp = tempfile::tempdir().unwrap();
        let store = Questions::at(&temp.path().join("state"));
        let keyed = |text| Draft {
            key: Some("k".into()),
            ..draft(text)
        };
        assert_eq!(store.ask(keyed("a")).unwrap(), 1);
        assert_eq!(store.ask(keyed("a")).unwrap(), 1);
        assert!(store.ask(keyed("b")).is_err());
        for i in 1..OPEN {
            store.ask(draft(&i.to_string())).unwrap();
        }
        let refused = store.ask(draft("one more")).unwrap_err().to_string();
        assert!(refused.contains("withdraw"), "{refused}");
        for id in 1..=OPEN as u64 {
            store.withdraw(id).unwrap();
        }
        store.ask(draft("again")).unwrap();
        store.withdraw(OPEN as u64 + 1).unwrap();
        let shelf = store.read().unwrap();
        assert_eq!(shelf.questions.len(), KEPT);
        assert!(shelf.get(1).is_err(), "the oldest went");
    }

    #[test]
    fn options_are_few_different_lines() {
        let temp = tempfile::tempdir().unwrap();
        let store = Questions::at(&temp.path().join("state"));
        let ask = |options: &[&str], recommended| {
            store.ask(Draft {
                options: options.iter().map(|s| s.to_string()).collect(),
                recommended,
                ..draft("q")
            })
        };
        assert!(ask(&["a", "b"], Some(1)).is_ok());
        for (options, recommended) in [
            (&["a", "a"][..], None),
            (&["a", " "], None),
            (&["a\nb"], None),
            (&["a"], Some(1)),
            (&["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"], None),
        ] {
            assert!(ask(options, recommended).is_err(), "{options:?}");
        }
    }
}
