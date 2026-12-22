//! Every key that does something: the commands of the window and the keys of
//! pages and dialogs, each with the place where it is heard. A user changes
//! them on the page of keys or in `keys.json`.
mod binding;
mod dialogs;
mod file;
mod page;
#[cfg(test)]
mod tests;

pub use binding::{Binding, alt_key, char, ctrl};
pub use dialogs::*;
pub use file::load;
use file::{reset, save};
pub use page::Page;

use crossterm::event::{KeyCode as Key, KeyEvent, KeyEventKind};
use std::{cell::RefCell, collections::BTreeMap};

/// One command and its keys unless the user chose others.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut {
    /// Its name in the file. Renaming one drops the key a user chose.
    pub id: &'static str,
    pub name: &'static str,
    pub place: Place,
    pub bindings: &'static [Binding],
}

macro_rules! places {
    ($($place:ident $name:literal),* $(,)?) => {
        /// Where keys are heard, in the order of the page of keys. Two commands
        /// of one place cannot share a key.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
        pub enum Place { $($place),* }

        impl Place {
            pub fn name(self) -> &'static str {
                match self { $(Self::$place => $name),* }
            }
        }
    };
}

places! {
    Window "Window",
    Files "Files list",
    Changes "Changes list",
    File "File",
    FindBar "Finding in a file",
    Diff "Diff",
    Branch "Branch tab",
    Commit "Commit tab",
    History "History",
    Blame "Blame",
    Search "Search tab",
    Issues "Issues",
    Resources "Resources",
    Conversation "Conversation",
    Past "Past conversations",
    PastList "Past conversations, in the list",
    Lists "Lists of settings, automations and matches",
    Settings "Settings",
    Setup "Setup",
    HandOff "Handing work to an agent",
    HandComments "Choosing comments for an agent",
    Instructions "Instructions for agents",
    Keys "This page",
    ProjectSettings "Project settings",
    Automations "Automations",
    Notes "Review notes",
    NoteForm "Writing a note",
    Compose "Writing for a pull request",
    SendNotes "Sending notes",
    SendText "Sending a selection",
    QuickCommands "Quick commands",
    QuickForm "Editing a quick command",
    OpenFile "Open file",
    Folders "Choosing a folder",
    NewWorktree "New worktree",
    Cleanup "Removing several worktrees",
    SwitchBranch "Switching branches",
    Before "Sessions from before",
    Decision "Questions for you",
    Artifact "Saved artifact",
    Artifacts "Saved artifacts",
    Editor "Editor",
    CloseEditor "Closing the editor",
}

impl Place {
    /// The number of layers a key passes on its way through the window.
    pub const DEPTHS: u8 = 3;

    /// What hears a key first in the window: the list with the focus, then the
    /// page in front, then the window itself. Of one depth only one is there.
    pub fn depth(self) -> u8 {
        match self {
            Self::Files | Self::Changes | Self::FindBar => 0,
            Self::Window => 2,
            _ => 1,
        }
    }

    fn is_dialog(self) -> bool {
        self >= Self::Settings
    }

    /// Whether characters go into a text here, so that a command needs Ctrl,
    /// Alt or a function key.
    pub fn typing(self) -> bool {
        matches!(
            self,
            Self::FindBar
                | Self::Commit
                | Self::Search
                | Self::Past
                | Self::HandOff
                | Self::Instructions
                | Self::Keys
                | Self::NoteForm
                | Self::Compose
                | Self::QuickCommands
                | Self::QuickForm
                | Self::OpenFile
                | Self::NewWorktree
                | Self::SwitchBranch
                | Self::Artifacts
                | Self::Editor
        )
    }

    /// Both hear a key at the same time and neither comes first.
    fn shares(self, other: Self) -> bool {
        const LISTS: [Place; 4] = [
            Place::ProjectSettings,
            Place::Automations,
            Place::Search,
            Place::PastList,
        ];
        let past = [self, other].map(|p| matches!(p, Self::Past | Self::PastList | Self::Lists));
        if past == [true; 2] {
            return true;
        }
        self == other
            || self == Self::Lists && LISTS.contains(&other)
            || other == Self::Lists && LISTS.contains(&self)
    }

    /// While this is there it hears a key before the other does.
    fn covers(self, other: Self) -> bool {
        let window = |p: Self| !p.is_dialog() && p != Self::Lists;
        window(self) && window(other) && self.depth() < other.depth()
    }
}

/// The keys the user chose, and what of the file could not be used.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Chosen {
    keys: BTreeMap<&'static str, Vec<Binding>>,
    pub problems: Vec<Problem>,
}

/// An entry of the file that could not be used.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Empty for the file as a whole.
    pub id: String,
    pub why: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.id.is_empty() {
            return f.write_str(&self.why);
        }
        write!(f, "slc/keys.json · {} · {}", self.id, self.why)
    }
}

// Only the UI thread handles keys and draws them, as with colours.
thread_local! {
    static CHOSEN: RefCell<Chosen> = RefCell::default();
}

/// Use these keys from now on.
pub fn install(chosen: Chosen) {
    CHOSEN.set(chosen);
}

fn problems() -> Vec<Problem> {
    CHOSEN.with_borrow(|c| c.problems.clone())
}

impl Shortcut {
    /// Its keys now. Buttons print the first, so a chosen one comes first.
    pub fn bindings(&self) -> Vec<Binding> {
        CHOSEN.with_borrow(|c| self.under(c))
    }

    fn under(&self, chosen: &Chosen) -> Vec<Binding> {
        match chosen.keys.get(self.id) {
            Some(own) => own.iter().copied().chain(self.fixed()).collect(),
            None => self.bindings.to_vec(),
        }
    }

    fn fixed(&self) -> impl Iterator<Item = Binding> + use<> {
        self.bindings.iter().copied().filter(Binding::is_fixed)
    }

    pub fn is_changed(&self) -> bool {
        CHOSEN.with_borrow(|c| c.keys.contains_key(self.id))
    }

    /// The key as buttons print it, or nothing.
    pub fn key(&self) -> String {
        self.bindings()
            .first()
            .map(ToString::to_string)
            .unwrap_or_default()
    }

    /// All its keys, or None without one.
    pub fn keys(&self) -> Option<String> {
        let all: Vec<_> = self.bindings().iter().map(ToString::to_string).collect();
        (!all.is_empty()).then(|| all.join(" / "))
    }

    /// Whether a page or dialog should act on this key.
    pub fn pressed(&self, key: &KeyEvent) -> bool {
        self.bindings()
            .iter()
            .any(|b| b.is(key) && !(b.once && key.kind == KeyEventKind::Repeat))
    }
}

/// The table: what the window can do, then the keys of pages and dialogs.
pub fn all() -> impl Iterator<Item = Shortcut> {
    crate::app::commands::all()
        .map(crate::app::commands::Command::shortcut)
        .chain(DIALOGS.iter().copied())
}

fn named(id: &str) -> Option<Shortcut> {
    all().find(|s| s.id == id)
}

/// The keys of several commands in one line. One without a key shows a dash,
/// so that the others still stand where the text names them.
pub fn together(ids: &[&str]) -> Option<String> {
    let all: Vec<_> = ids.iter().filter_map(|id| named(id)).collect();
    if let [one] = all[..] {
        return one.keys();
    }
    let keys: Vec<_> = all.iter().map(Shortcut::key).collect();
    let shown = |k: &String| {
        if k.is_empty() {
            "–".into()
        } else {
            k.clone()
        }
    };
    keys.iter()
        .any(|k| !k.is_empty())
        .then(|| keys.iter().map(shown).collect::<Vec<_>>().join(" / "))
}

/// Whether a command that is in front while text is typed takes this key.
pub fn hears(place: Place, key: &KeyEvent) -> bool {
    let mut all = all().filter(|s| s.place == place);
    all.any(|s| s.bindings().iter().any(|b| !b.is_fixed() && b.is(key)))
}

/// The key that takes the keyboard from a terminal. It cannot be changed.
pub fn leaves_terminal(key: &KeyEvent) -> bool {
    key.code == Key::F(6) && key.modifiers.is_empty()
}

/// A program in a terminal needs the other keys.
pub fn passes_terminal(key: &KeyEvent) -> bool {
    matches!(key.code, Key::F(_))
}

/// The other commands that hear this key in the same place.
fn holders(of: &Shortcut, binding: Binding) -> Vec<Shortcut> {
    all()
        .filter(|s| s.id != of.id && s.place.shares(of.place))
        .filter(|s| s.bindings().iter().any(|b| b.same(&binding)))
        .collect()
}

/// The commands that take this key while their page or list is in front.
fn covering(of: &Shortcut, binding: Binding) -> Vec<Shortcut> {
    all()
        .filter(|s| s.place.covers(of.place))
        .filter(|s| s.bindings().iter().any(|b| b.same(&binding)))
        .collect()
}
