//! What a diff tab shows and where its reader is. The Git reader hands over
//! finished documents. Positions name lines, not rows, so that they survive a
//! refresh, a fold and a change of layout.
mod draw;
pub mod outline;
mod rows;
pub mod scope;
#[cfg(test)]
mod tests;
mod view;

pub use draw::{Pane, SPLIT_WIDTH, plain};
pub use rows::{Row, Spot};
pub use view::{Reach, View};

use crate::{
    changes::{
        load::{Loaded, Target},
        patch::{Change, Content, File, Patch, Status, renamed, shape::Shape},
    },
    files::Highlight,
    notes::Book,
    sessions::clean,
    settings::{Kind, Setting},
    workspace::Worktree,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use unicode_width::UnicodeWidthStr;

pub const SPLIT: Setting = Setting {
    key: "split_diffs",
    name: "Side by side diffs",
    description: "Open diffs with old and new text side by side where the pane has room.",
    kind: Kind::Switch,
    default: 0,
};

/// A patch with everything that does not depend on the window.
pub struct Document {
    pub patch: Patch,
    pub raw: u64,
    /// What the reader asked for when it was read.
    pub shape: Shape,
    pub widest: usize,
    pub digits: usize,
    colours: Vec<Colours>,
}

/// Highlighted text of one file. A hunk is read once for each side.
#[derive(Default)]
struct Colours {
    parts: Vec<Highlight>,
    /// For each line its part and the line in it.
    at: Vec<Option<(u32, u32)>>,
}

/// Lines of a patch that get colours. More would only cost memory.
const COLOURED: usize = 60_000;

impl Colours {
    fn new(file: &File, budget: &mut usize) -> Self {
        let mut colours = Self::default();
        if file.content != Content::Text || file.lines.len() > *budget {
            return colours;
        }
        *budget -= file.lines.len();
        colours.at = vec![None; file.lines.len()];
        for hunk in &file.hunks {
            for hidden in [Change::Added, Change::Removed] {
                let lines: Vec<_> = hunk
                    .lines
                    .clone()
                    .filter(|&i| file.lines[i].change != hidden)
                    .collect();
                // Without a removed line the new side has them all.
                let removed = |i: &usize| file.lines[*i].change == Change::Removed;
                if hidden == Change::Added && !lines.iter().any(removed) {
                    continue;
                }
                let mut rest = &lines[..];
                while !rest.is_empty() {
                    let text = rest.iter().map(|&i| &*file.lines[i].text);
                    let part = Highlight::new(&file.path, text);
                    let covered = part.covered();
                    for (n, &i) in rest.iter().take(covered).enumerate() {
                        colours.at[i] = Some((colours.parts.len() as u32, n as u32));
                    }
                    if !part.known() {
                        break;
                    }
                    if covered > 0 {
                        colours.parts.push(part);
                    }
                    // A line too long to colour is passed over.
                    rest = &rest[covered.max(1)..];
                }
            }
        }
        colours
    }
}

impl Document {
    /// Slow for a large patch. Runs on the reader's thread.
    pub fn new(loaded: Loaded) -> Self {
        let mut budget = COLOURED;
        let files = &loaded.patch.files;
        let lines = || files.iter().flat_map(|f| &f.lines);
        let widest = lines().map(|l| l.text.width()).max().unwrap_or(0);
        let last = lines().filter_map(|l| l.old.max(l.new)).max().unwrap_or(0);
        Self {
            colours: files.iter().map(|f| Colours::new(f, &mut budget)).collect(),
            raw: loaded.raw,
            shape: loaded.shape,
            widest,
            digits: last.to_string().len().max(2),
            patch: loaded.patch,
        }
    }

    pub fn files(&self) -> &[File] {
        &self.patch.files
    }
}

/// What happened to the file besides its lines.
pub fn about(file: &File) -> Option<String> {
    let mut parts = vec![];
    if let Some(from) = renamed(file) {
        let verb = if file.status == Status::Copied {
            "Copied"
        } else {
            "Renamed"
        };
        let same = file.similarity.map(|n| format!(" · {n}% the same"));
        parts.push(format!(
            "{verb} from {}{}",
            clean(&from.to_string_lossy()),
            same.unwrap_or_default()
        ));
    }
    if let Some((old, new)) = &file.modes {
        parts.push(match (&**old, &**new) {
            ("100644", "100755") => "Now executable".into(),
            ("100755", "100644") => "No longer executable".into(),
            _ => format!("Mode {old} → {new}"),
        });
    }
    if file.hidden > 0 {
        let lines = if file.hidden == 1 { "line" } else { "lines" };
        let hidden = file.hidden;
        parts.push(format!("White space changes hidden in {hidden} {lines}"));
    }
    if file.too_large {
        parts.push("The whole file is too large to show".into());
    }
    match file.content {
        Content::Binary => parts.push("Binary file".into()),
        Content::Submodule => parts.push("Submodule".into()),
        Content::Text if file.lines.is_empty() && parts.is_empty() => {
            parts.push(match file.status {
                Status::Added => "New empty file".into(),
                Status::Deleted => "Empty file deleted".into(),
                Status::Conflicted => "Conflict without text. Compare both versions in Git.".into(),
                _ => "No text changes".into(),
            })
        }
        Content::Text => {}
    }
    (!parts.is_empty()).then(|| parts.join("  ·  "))
}

type Name = (PathBuf, Target);

/// The open diffs of this window.
#[derive(Default)]
pub struct Diffs {
    views: HashMap<Name, View>,
    /// The keyboard moves the line cursor of the active diff.
    pub focus: bool,
    /// Where to go once the diff is there.
    pub go: Option<(Target, Go)>,
    /// Requests to read again without waiting, and the last one answered.
    asked: u64,
    answered: u64,
}

pub enum Go {
    File(PathBuf),
    Note(u64),
}

impl Diffs {
    pub fn request(&mut self) {
        self.asked += 1;
    }

    pub fn asked(&self) -> u64 {
        self.asked
    }

    pub fn answered(&mut self, request: u64) {
        self.answered = request;
    }

    pub fn is_requested(&self) -> bool {
        self.answered < self.asked
    }

    pub fn get(&self, root: &Path, target: &Target) -> Option<&View> {
        // The key owns its parts, and few diffs are open.
        self.views
            .iter()
            .find_map(|((r, t), view)| (r == root && t == target).then_some(view))
    }

    pub fn get_mut(&mut self, root: &Path, target: &Target) -> Option<&mut View> {
        self.views
            .iter_mut()
            .find_map(|((r, t), view)| (r == root && t == target).then_some(view))
    }

    /// Take what the reader found. False when nothing on screen changes.
    pub fn install(
        &mut self,
        root: &Path,
        target: &Target,
        found: Result<Option<Document>, String>,
        top: usize,
        book: &Arc<Book>,
    ) -> bool {
        let changed = self.set(root, target, found, top);
        if self.go.as_ref().is_some_and(|(t, _)| t == target)
            && let Some(view) = self.get(root, target)
        {
            match &self.go.as_ref().unwrap().1 {
                Go::File(path) => view.show_file(path),
                Go::Note(id) => view.show_note(*id, book),
            };
            self.go = None;
            return true;
        }
        changed
    }

    fn set(
        &mut self,
        root: &Path,
        target: &Target,
        found: Result<Option<Document>, String>,
        top: usize,
    ) -> bool {
        let old = self.get_mut(root, target);
        match (found, old) {
            (Ok(None), _) => false,
            (Err(error), Some(old)) if old.error() == Some(&error) => false,
            (Ok(Some(document)), Some(old)) => {
                old.refresh(document);
                true
            }
            (Err(error), Some(old)) => {
                old.fail(error);
                true
            }
            (found, None) => {
                let single = matches!(target, Target::File(_));
                let mut view = View::new(single, top);
                match found {
                    Ok(Some(document)) => view.refresh(document),
                    Err(error) => view.fail(error),
                    Ok(None) => return false,
                }
                self.views.insert((root.into(), target.clone()), view);
                true
            }
        }
    }

    /// Forget diffs without a tab.
    pub fn prune(&mut self, trees: &[Worktree]) {
        self.views.retain(|(root, target), _| {
            trees.iter().any(|w| {
                w.tree.root == *root
                    && w.tabs
                        .iter()
                        .any(|t| t.page.target().as_ref() == Some(target))
            })
        });
    }
}
