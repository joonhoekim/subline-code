//! Who last changed each line of a file. Git answers commit by commit, and
//! lines fill in as it does.
mod read;

use crate::{
    App, Page,
    background::{Job, Pace},
    changes::stream::{Stream, Update as Read},
    files::Highlight,
    widgets::List,
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers};
pub use read::{Commit, Update};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// The state of the file whose lines are explained.
#[derive(Clone, Debug, PartialEq)]
pub enum Version {
    Worktree,
    Index,
    /// A commit, or a name that leads to one.
    Commit(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    /// The checkout in a folder of several. Empty for the worktree itself.
    pub dir: PathBuf,
    pub path: PathBuf,
    pub version: Version,
}

/// The text of a file, as it was when Git was asked about it.
pub struct Text {
    pub lines: Vec<Box<str>>,
    pub colours: Highlight,
    pub widest: usize,
    /// Commits named in `.git-blame-ignore-revs` are passed over.
    pub skips: bool,
    /// More lines than are read.
    pub cut: bool,
}

#[derive(Default)]
pub struct Blame {
    pub text: Option<Text>,
    pub commits: Vec<Commit>,
    /// For each line its commit in the list, and the number it had there.
    pub origins: Vec<Option<(u32, u32)>>,
    pub list: List,
    /// Cells of the text left of the pane.
    pub left: usize,
    /// None while Git works.
    pub result: Option<Result<bool, String>>,
    run: Option<Stream<Update>>,
    /// The state of the file and the commit that this explains.
    print: Option<u64>,
}

impl Blame {
    pub fn at(line: usize) -> Self {
        let mut blame = Self::default();
        blame.list.reset(line);
        blame
    }

    pub fn commit(&self, line: usize) -> Option<&Commit> {
        let (commit, _) = (*self.origins.get(line)?)?;
        self.commits.get(commit as usize)
    }

    /// Whether the line begins a part from another commit than the one above.
    pub fn begins(&self, line: usize) -> bool {
        let commit = |i: usize| self.origins.get(i).copied().flatten().map(|o| o.0);
        line == 0 || commit(line) != commit(line - 1)
    }

    pub fn running(&self) -> bool {
        self.result.is_none()
    }

    fn poll(&mut self, visible: bool) -> bool {
        if !visible {
            if self.run.take().is_some() {
                self.print = None;
            }
            return false;
        }
        let mut changed = false;
        for _ in 0..16 {
            let Some(update) = self.run.as_ref().and_then(Stream::next) else {
                break;
            };
            changed = true;
            match update {
                Read::Some(Update::Text(text)) => {
                    // The line under the cursor may have moved.
                    let index = self.list.index;
                    let old = self.text.as_ref().map(|t| {
                        let lines = t.lines.iter().map(|l| &**l).collect::<Vec<_>>();
                        let now = text.lines.iter().map(|l| &**l).collect();
                        let now = crate::changes::follow::Text::new(now);
                        crate::changes::follow::line(&lines, index, &now)
                    });
                    let last = text.lines.len().saturating_sub(1);
                    self.list.index = old.flatten().unwrap_or(index).min(last);
                    self.origins = vec![None; text.lines.len()];
                    self.commits.clear();
                    self.text = Some(*text);
                }
                Read::Some(Update::Lines { commit, new, parts }) => {
                    self.commits.extend(new);
                    for (at, from, count) in parts {
                        let lines = self.origins.iter_mut().skip(at as usize);
                        for (i, line) in lines.take(count as usize).enumerate() {
                            *line = Some((commit, from + i as u32));
                        }
                    }
                }
                Read::Done(result) => {
                    self.result = Some(result);
                    self.run = None;
                }
            }
        }
        changed
    }
}

impl App {
    fn blame(&self) -> Option<(&Subject, &Blame)> {
        let w = self.trees.get(self.selected)?;
        let Some(Page::Blame(subject)) = w.page() else {
            return None;
        };
        Some((subject, w.blame(subject)?))
    }

    /// The line at the cursor, its commit and where it is from.
    pub fn blamed(&self) -> Option<(&Subject, &Commit, u32)> {
        let (subject, blame) = self.blame()?;
        let line = blame.list.index;
        let (_, from) = (*blame.origins.get(line)?)?;
        Some((subject, blame.commit(line)?, from))
    }

    /// Keys for the blame of a file. None leaves the event to the window.
    pub fn blame_input(&mut self, event: &Event) -> Option<Result<bool, String>> {
        use crate::app::BlameAction::{Before, Copy, Open};
        use crate::keys::{Place, blame as keys, hears};
        let Event::Key(key) = event else { return None };
        let held = KeyModifiers::CONTROL | KeyModifiers::ALT;
        if self.focus_right || key.modifiers.intersects(held) && !hears(Place::Blame, key) {
            return None;
        }
        let height = usize::from(self.layout.body.height);
        let room = usize::from(self.layout.body.width) / 2;
        let subject = self.blame()?.0.clone();
        let blame = self.current_mut().blame_mut(&subject)?;
        let result = match key.code {
            Key::Enter => Open.run(self),
            _ if keys::COPY.pressed(key) => Copy.run(self),
            _ if keys::BEFORE.pressed(key) => Before.run(self),
            Key::Left => {
                blame.left = blame.left.saturating_sub(8);
                Ok(())
            }
            Key::Right => {
                let widest = blame.text.as_ref().map_or(0, |t| t.widest);
                blame.left = (blame.left + 8).min(widest.saturating_sub(room));
                Ok(())
            }
            _ => {
                let count = blame.origins.len();
                if !blame.list.key(key, count, height.saturating_sub(3)) {
                    return None;
                }
                Ok(())
            }
        };
        if result.is_ok() {
            self.error = None;
        }
        Some(result.map(|()| true))
    }

    pub fn poll_blames(&mut self) -> bool {
        let selected = self.selected;
        let shown: Vec<_> = if self.trees.is_empty() {
            vec![]
        } else {
            blames(self).cloned().collect()
        };
        let mut changed = false;
        for (i, w) in self.trees.iter_mut().enumerate() {
            let tabs = &w.tabs;
            let open = |s: &Subject| {
                tabs.iter()
                    .any(|t| matches!(&t.page, Page::Blame(b) if b == s))
            };
            w.blames.retain(|(subject, _)| open(subject));
            for (subject, blame) in &mut w.blames {
                let visible = i == selected && shown.contains(subject);
                changed |= blame.poll(visible) && visible;
            }
        }
        changed
    }
}

fn blames(app: &App) -> impl Iterator<Item = &Subject> {
    crate::sync::panes(app).filter_map(|(_, page)| match page {
        Page::Blame(subject) => Some(subject),
        _ => None,
    })
}

/// Sees that a file on screen has other contents or another commit now.
pub struct BlameJob {
    root: PathBuf,
    subjects: Vec<(Subject, Option<u64>)>,
}

type Found = (Subject, read::Source);

impl Job for BlameJob {
    type Reply = (PathBuf, Vec<Found>);
    const PACE: Pace = Pace {
        least: Duration::from_secs(3),
        most: Duration::from_secs(12),
    };

    fn urgent(app: &App) -> bool {
        let w = app.trees.get(app.selected);
        w.is_some_and(|w| blames(app).any(|s| w.blame(s).is_some_and(|b| b.print.is_none())))
    }

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let subjects: Vec<_> = blames(app)
            .filter_map(|s| Some((s.clone(), w.blame(s)?.print)))
            .collect();
        (!subjects.is_empty()).then(|| Self {
            root: w.tree.root.clone(),
            subjects,
        })
    }

    fn read(self) -> Self::Reply {
        let subjects = self.subjects.into_iter();
        let found = subjects.filter_map(|(subject, old)| {
            let source = read::source(&self.root.join(&subject.dir), &subject);
            (Some(source.print) != old).then_some((subject, source))
        });
        let found = found.collect();
        (self.root, found)
    }

    fn apply((root, found): Self::Reply, app: &mut App) -> bool {
        // Look again soon while the file changes. Lines fill in by `poll`.
        let changed = !found.is_empty();
        let mut trees = app.trees.iter_mut();
        let Some(w) = trees.find(|w| w.tree.root == root) else {
            return false;
        };
        for (subject, source) in found {
            let dir = root.join(&subject.dir);
            if let Some(blame) = w.blame_mut(&subject) {
                blame.print = Some(source.print);
                blame.result = None;
                let subject = Arc::new(subject);
                blame.run = Some(Stream::start(move |out| {
                    read::blame(&dir, &subject, source, out)
                }));
            }
        }
        changed
    }
}

impl crate::Worktree {
    pub fn blame(&self, subject: &Subject) -> Option<&Blame> {
        let mut blames = self.blames.iter();
        blames.find_map(|(s, blame)| (s == subject).then_some(blame))
    }

    pub fn blame_mut(&mut self, subject: &Subject) -> Option<&mut Blame> {
        let mut blames = self.blames.iter_mut();
        blames.find_map(|(s, blame)| (s == subject).then_some(blame))
    }
}

/// The path below the worktree.
impl Subject {
    pub fn full(&self) -> PathBuf {
        self.dir.join(&self.path)
    }

    pub fn name(&self) -> &Path {
        self.path.file_name().map_or(&self.path, Path::new)
    }
}

#[cfg(test)]
#[path = "blame/tests.rs"]
mod tests;
