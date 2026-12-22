//! What the tree of files shows of a Git report. It comes from the same report
//! as the Changes panel, so the two never disagree.
use super::{Change, Kind};
use crate::theme;
use ratatui::style::Color;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// In the order in which one wins over another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    /// Everything about it is staged.
    Staged,
    Untracked,
    Edited,
    Conflict,
}

impl State {
    /// The colours of the Changes panel, with one more for what is staged.
    pub fn ink(self, p: theme::Theme) -> Color {
        match self {
            Self::Staged => p.blue,
            Self::Untracked => p.mint,
            Self::Edited => p.gold,
            Self::Conflict => p.red,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub state: State,
    /// The letters of the Changes panel. Empty for a folder.
    pub status: String,
}

#[derive(Debug, Default)]
pub struct Marks(HashMap<PathBuf, Mark>);

impl Marks {
    /// Committed changes are part of the branch and not of the working tree.
    pub fn new(items: &[Change]) -> Self {
        let mut marks = HashMap::<PathBuf, Mark>::new();
        for item in items {
            let state = match item.key.kind {
                Kind::Conflicts => State::Conflict,
                Kind::Changes if item.status == "??" => State::Untracked,
                Kind::Changes => State::Edited,
                Kind::Staged => State::Staged,
                Kind::Committed => continue,
            };
            let mut add = |path: &Path, status: &str| {
                let status = status.to_owned();
                match marks.get_mut(path) {
                    Some(mark) if mark.state >= state => {}
                    Some(mark) => *mark = Mark { state, status },
                    None => {
                        marks.insert(path.into(), Mark { state, status });
                    }
                }
            };
            add(&item.key.path, &item.status);
            for folder in item.key.path.ancestors().skip(1) {
                if !folder.as_os_str().is_empty() {
                    add(folder, "");
                }
            }
        }
        Self(marks)
    }

    pub fn get(&self, path: &Path) -> Option<&Mark> {
        self.0.get(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::Key;

    #[test]
    fn a_folder_shows_the_strongest_state_below_it() {
        let item = |path: &str, kind, status: &str| Change {
            key: Key {
                path: path.into(),
                kind,
            },
            status: status.into(),
            from: None,
            lines: None,
            comparison: None,
        };
        let marks = Marks::new(&[
            item("src/a", Kind::Changes, "M"),
            item("src/deep/new", Kind::Changes, "??"),
            item("src/a", Kind::Staged, "A"),
            item("docs/b", Kind::Staged, "M"),
            item("old", Kind::Committed, "M"),
        ]);
        let get = |path: &str| {
            marks
                .get(Path::new(path))
                .map(|m| (m.state, m.status.as_str()))
        };
        assert_eq!(get("src/a"), Some((State::Edited, "M")));
        assert_eq!(get("src"), Some((State::Edited, "")));
        assert_eq!(get("src/deep"), Some((State::Untracked, "")));
        assert_eq!(get("docs"), Some((State::Staged, "")));
        assert_eq!((get("old"), get("")), (None, None));
    }
}
