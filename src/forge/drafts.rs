//! Texts for a service that are not sent, or whose answer never came. They
//! outlive the window, since a review comment can take an hour to write.
use super::requests::Place;
use crate::state_file::{Directory, StateFile};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};
use subline_forge::{Sent, clock};

const FILE: StateFile = StateFile {
    name: "drafts.json",
    label: "Unsent texts",
    limit: 8 * 1024 * 1024,
};
/// Texts to keep. The oldest go first.
const MOST: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Text {
    pub title: String,
    pub base: String,
    pub draft: bool,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub text: Text,
    /// It left, and nobody has read an answer yet.
    pub sent: bool,
    at: u64,
}

#[derive(Default)]
pub struct Drafts {
    /// None keeps them only in this window.
    pub dir: Option<PathBuf>,
    /// Also what could not be written.
    known: HashMap<String, Draft>,
}

/// The name of a text: what it is about and what it would become there.
pub fn name(place: &Place, what: &str) -> String {
    match place {
        Place::Request(address) => format!("{}\n{what}", address.full()),
        // The escaped form also tells names apart that are not UTF-8.
        Place::New(root) => format!("{root:?}\n{what}"),
    }
}

fn load(dir: &Path) -> io::Result<HashMap<String, Draft>> {
    let bytes = FILE.read(dir)?.unwrap_or_default();
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

impl Drafts {
    /// The newest version, whichever window wrote it.
    pub fn get(&self, name: &str) -> Option<Draft> {
        let saved = self.dir.as_ref().and_then(|dir| load(dir).ok());
        match saved {
            Some(mut all) => all.remove(name),
            None => self.known.get(name).cloned(),
        }
    }

    pub fn keep(&mut self, name: &str, text: Text, sent: bool) -> Result<(), String> {
        let at = clock::now();
        self.put(name, Some(Draft { text, sent, at }))
    }

    pub fn forget(&mut self, name: &str) -> Result<(), String> {
        self.put(name, None)
    }

    /// The service refused it, so it can go out again.
    pub fn returned(&mut self, name: &str) -> Result<(), String> {
        match self.get(name) {
            Some(draft) => self.keep(name, draft.text, false),
            None => Ok(()),
        }
    }

    /// What the answer to a text that was sent means for it.
    pub fn settle(&mut self, name: &str, sent: &Sent) -> Result<(), String> {
        match sent {
            Sent::Done(_) => self.forget(name),
            Sent::Refused(_) => self.returned(name),
            Sent::Unknown { .. } => Ok(()),
        }
    }

    fn put(&mut self, name: &str, draft: Option<Draft>) -> Result<(), String> {
        let change = |all: &mut HashMap<String, Draft>| match &draft {
            Some(draft) => {
                all.insert(name.to_owned(), draft.clone());
            }
            None => {
                all.remove(name);
            }
        };
        change(&mut self.known);
        let Some(dir) = &self.dir else { return Ok(()) };
        let write = || {
            let dir = Directory::private(dir)?.lock()?;
            let mut all = load(dir.path())?;
            change(&mut all);
            while all.len() > MOST {
                let oldest = all.iter().min_by_key(|(_, d)| d.at);
                let oldest = oldest.map(|(name, _)| name.clone());
                all.remove(&oldest.unwrap_or_default());
            }
            FILE.write(&dir, &serde_json::to_vec(&all)?)
        };
        write().map_err(|e: io::Error| format!("The text is only kept in this window · {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_outlives_its_window_and_the_oldest_go_first() {
        let temp = tempfile::tempdir().unwrap();
        let dir = Some(temp.path().join("forge"));
        let open = || Drafts {
            dir: dir.clone(),
            ..Drafts::default()
        };
        let text = |body: &str| Text {
            body: body.into(),
            ..Text::default()
        };
        let (mut one, mut two) = (open(), open());
        one.keep("a", text("한글"), false).unwrap();
        two.keep("b", text("b"), true).unwrap();
        assert_eq!(two.get("a").unwrap().text.body, "한글");
        assert!(open().get("b").unwrap().sent);
        one.returned("b").unwrap();
        assert!(!two.get("b").unwrap().sent);
        two.keep("b", text("b"), true).unwrap();
        let lost = Sent::Unknown {
            problem: subline_forge::Problem::Other(String::new()),
            looked: true,
        };
        two.settle("b", &lost).unwrap();
        assert!(open().get("b").unwrap().sent, "the next window says so");
        two.settle("b", &Sent::Done(None)).unwrap();
        assert_eq!(open().get("b"), None);
        two.forget("a").unwrap();
        assert_eq!(one.get("a"), None);
        for i in 0..MOST {
            one.keep(&i.to_string(), text("x"), false).unwrap();
        }
        assert_eq!(load(dir.as_ref().unwrap()).unwrap().len(), MOST);
        // Without a folder they last as long as the window.
        let mut lone = Drafts::default();
        lone.keep("a", text("a"), false).unwrap();
        assert!(lone.get("a").is_some());
    }
}
