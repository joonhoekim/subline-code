//! Everything a person can choose by key, with its name and when it applies.
//! Keys, the help page, menus and the status bar read this one table.
use super::*;
use crossterm::event::{KeyEvent, KeyEventKind};

pub struct Command {
    /// The label in a menu.
    pub name: &'static str,
    /// The key as the help page and buttons print it.
    pub key: &'static str,
    pub bindings: &'static [Binding],
    pub help: HelpRow,
    /// The action for the current screen. With None the key is free for the
    /// next command that has it.
    pub action: fn(&App) -> Option<Action>,
    /// Whether to offer it. The key still works, and may explain in an error
    /// what is missing.
    pub available: fn(&App) -> bool,
}

/// How the help page shows a command.
pub enum HelpRow {
    /// Its key and name.
    Own,
    /// Keys and text for this command and related ones.
    Group(fn(&App) -> (&'static str, &'static str)),
    /// Part of the row of a related command.
    Shared,
}

/// Modifiers a binding does not name are ignored, and a binding that names
/// one is preferred: Alt+N is still N. Only Ctrl with a letter is a key of its
/// own, so Ctrl+F without a file to search does not become F.
pub struct Binding {
    code: Key,
    modifiers: KeyModifiers,
    /// Ignore the repeats of a held key.
    once: bool,
}

impl Binding {
    pub const fn new(code: Key) -> Self {
        alt_key(code, KeyModifiers::NONE)
    }

    pub const fn once(self) -> Self {
        Self { once: true, ..self }
    }

    fn matches(&self, key: &KeyEvent) -> bool {
        let control = |m: KeyModifiers| m.contains(KeyModifiers::CONTROL);
        self.code == key.code
            && match self.code {
                Key::Char(c) if c.is_ascii_alphabetic() && control(key.modifiers) => {
                    control(self.modifiers) && key.modifiers.contains(self.modifiers)
                }
                // Terminals differ in what they report beside a letter.
                Key::Char(_) | Key::F(_) => key.modifiers.contains(self.modifiers),
                _ => self.modifiers.is_empty() || key.modifiers == self.modifiers,
            }
    }
}

pub const fn alt_key(code: Key, modifiers: KeyModifiers) -> Binding {
    Binding {
        code,
        modifiers,
        once: false,
    }
}

pub const fn char(c: char) -> Binding {
    Binding::new(Key::Char(c))
}

pub const fn ctrl(c: char) -> Binding {
    alt_key(Key::Char(c), KeyModifiers::CONTROL)
}

/// A line of the help page about the pointer or a key outside the table.
pub const fn gesture(row: fn(&App) -> (&'static str, &'static str)) -> Command {
    Command {
        name: "",
        key: "",
        bindings: &[],
        help: HelpRow::Group(row),
        action: |_| None,
        available: |_| false,
    }
}

pub const SAVED: Command = Command {
    name: "Saved artifacts",
    key: "i",
    bindings: &[char('i')],
    help: HelpRow::Group(|_| ("i", "Browse saved project artifacts")),
    action: |_| Some(Action::Saved),
    available: |_| true,
};
pub const HELP: Command = Command {
    name: "Keyboard shortcuts",
    key: "?",
    bindings: &[char('?')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Help),
    available: |_| true,
};
pub const SETTINGS: Command = Command {
    name: "Settings",
    key: ",",
    bindings: &[char(',')],
    help: HelpRow::Group(|_| (",  /  t", "Settings / switch colours")),
    action: |_| Some(Action::Settings),
    available: |_| true,
};
/// Reached from the settings and by name.
pub const SETUP: Command = Command {
    name: "Check the setup",
    key: "",
    bindings: &[],
    help: HelpRow::Shared,
    action: |_| Some(Action::Setup),
    available: |_| true,
};
pub const THEME: Command = Command {
    name: "Switch colours",
    key: "t",
    bindings: &[char('t')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Theme),
    available: |_| true,
};
pub const USAGE: Command = Command {
    name: "Usage limits",
    key: "U",
    bindings: &[char('U')],
    help: HelpRow::Group(|_| ("U", "Usage details when available")),
    action: |app| app.has_usage().then_some(Action::Usage),
    available: App::has_usage,
};
pub const QUIT: Command = Command {
    name: "Quit",
    key: "q",
    bindings: &[char('q'), ctrl('c')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Quit),
    available: |_| true,
};
const F6: Command = gesture(|_| ("F6 / F7", "Focus workbench / next pane"));
const RANGE: Command = gesture(|_| ("Shift click/←→", "Select range · Ctrl or Alt click toggles"));
const MENU: Command = gesture(|_| ("Right click", "Context menu · Esc dismisses"));
const DRAG_TAB: Command = gesture(|_| ("Drag tab", "Reorder or dock at a pane edge"));
const DRAG_BORDER: Command = gesture(|_| ("Drag border", "Resize a pane or sidebar"));

/// Commands that belong to no area.
pub mod general {
    pub use super::{HELP, QUIT, SAVED, THEME};
}

/// In the order of the help page. An area lists its commands here.
pub const ALL: &[&Command] = &[
    // The keys of a picture mean something else elsewhere.
    &files::LARGER,
    &files::SMALLER,
    &files::FIT,
    &files::TOP,
    &files::BOTTOM,
    // Before the keys of the window that a diff uses while it has them.
    &review::UP,
    &review::DOWN,
    &review::SELECT_UP,
    &review::PAGE_UP,
    &review::PAGE_DOWN,
    &review::OLD_SIDE,
    &review::NEW_SIDE,
    &review::LEAVE,
    // Likewise on the branch tab.
    &branch::FETCH,
    &branch::PULL,
    &branch::PUSH,
    &branch::REBASE,
    &branch::SWITCH,
    &branch::CONTINUE,
    &branch::SKIP,
    &branch::ABORT,
    &branch::FIRST,
    &branch::SECOND,
    &branch::RESOLVE,
    &projects::OPEN,
    &projects::REMOVE,
    &projects::SETTINGS,
    &worktrees::ADD,
    &worktrees::REMOVE,
    &view::DOWN,
    &view::UP,
    &worktrees::NEXT,
    &worktrees::PREVIOUS,
    &view::SIDEBAR,
    &view::FILES,
    &view::AGENTS,
    &view::CHANGES,
    &sessions::TEAMS,
    &changes::TREE,
    &changes::FOLD_PARENT,
    &explorer::NEW_FILE,
    &explorer::NEW_FOLDER,
    &explorer::RENAME,
    &explorer::DUPLICATE,
    &explorer::DELETE,
    &explorer::SHELL,
    &explorer::COPY_RELATIVE,
    &files::COPY_PLACE,
    &explorer::STOP,
    &explorer::MENU,
    &explorer::HIDDEN,
    &explorer::IGNORED,
    &explorer::REVEAL,
    &review::ENTER,
    &staging::TOGGLE,
    &staging::DISCARD,
    &staging::MARK,
    &staging::EXTEND_UP,
    &staging::EXTEND_DOWN,
    &staging::CLEAR_MARKS,
    &changes::UNFILTER,
    &commit::OPEN,
    &commit::WRITE,
    &commit::COMMIT,
    &commit::AMEND,
    &commit::COPY,
    &commit::END,
    &branch::OPEN,
    &branch::SYNC,
    &branch::FORCE,
    &branch::COMPARE,
    &branch::COPY,
    &branch::END,
    &view::ENTER,
    &F6,
    &tabs::NEXT_PANE,
    &tabs::PREVIOUS_PANE,
    &tabs::PREVIOUS,
    &tabs::NEXT,
    &tabs::CLOSE,
    &RANGE,
    &tabs::MARK_LEFT,
    &tabs::MARK_RIGHT,
    &MENU,
    &tabs::SPLIT_RIGHT,
    &tabs::SPLIT_BELOW,
    &tabs::UNSPLIT,
    &DRAG_TAB,
    &DRAG_BORDER,
    &SAVED,
    &automations::OPEN,
    &forge::PULL,
    &forge::ISSUES,
    &forge::SEARCH,
    &crate::jump::OPEN,
    &files::OPEN,
    &incoming::SHOW,
    &search::SHOW,
    &search::NEXT,
    &search::PREVIOUS,
    &changes::FILTER,
    &files::FIND,
    &files::FIND_NEXT,
    &files::FIND_PREVIOUS,
    &files::EDIT,
    &files::PAN_LEFT,
    &files::PAN_RIGHT,
    &files::READ,
    &files::LINKS,
    &files::WRAP,
    &resources::SHOW,
    &resources::END,
    &resources::MEASURE,
    &selection::UP,
    &selection::DOWN,
    &selection::CLEAR,
    &selection::COPY,
    &selection::SEND,
    &review::CHOOSE,
    &history::SHOW,
    &history::FILE,
    &history::KEYS,
    &history::MORE,
    &blame::SHOW,
    &review::NEXT_FILE,
    &review::PREVIOUS_FILE,
    &review::NEXT_CHANGE,
    &review::PREVIOUS_CHANGE,
    &review::START,
    &review::END,
    &review::SELECT_DOWN,
    &review::OUTLINE,
    &review::FOLD,
    &review::VIEWED,
    &review::SPLIT,
    &review::SPACE,
    &review::WHOLE,
    &review::WRAP,
    &review::PAN_LEFT,
    &review::PAN_RIGHT,
    &review::NOTE,
    &review::NOTES,
    &SETTINGS,
    &SETUP,
    &room::CONTINUE,
    &THEME,
    &USAGE,
    &view::PAGE_UP,
    &view::PAGE_DOWN,
    &agents::LAUNCH,
    &agents::RESUME,
    &before::SHOW,
    &past::SEARCH,
    &past::TOKENS,
    &transcript::READ,
    &transcript::FIND,
    &transcript::PREVIOUS,
    &transcript::NEXT,
    &transcript::COPY,
    &transcript::UNFOLD,
    &transcript::EDITS,
    &transcript::HAND_OFF,
    &quick::QUICK,
    &sessions::NEW,
    &worktrees::REFRESH,
    &tools::FIRST,
    &decisions::SHOW,
    &view::WIDE,
    &tabs::CLEAR_MARKS,
    &view::HOME,
    &QUIT,
    &HELP,
];

/// The command for a key, if one applies to the current screen.
pub fn find(app: &App, key: &KeyEvent) -> Option<Action> {
    for named in [true, false] {
        for command in ALL {
            let mut bindings = command.bindings.iter();
            let Some(binding) =
                bindings.find(|b| b.matches(key) && b.modifiers.is_empty() != named)
            else {
                continue;
            };
            let Some(action) = (command.action)(app) else {
                continue;
            };
            let ignored = binding.once && key.kind == KeyEventKind::Repeat;
            return (!ignored).then_some(action);
        }
    }
    None
}

/// The rows of the help page.
pub fn help(app: &App) -> impl Iterator<Item = (&'static str, &'static str)> {
    ALL.iter().filter_map(|c| match c.help {
        HelpRow::Own => Some((c.key, c.name)),
        HelpRow::Group(row) => Some(row(app)),
        HelpRow::Shared => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binding_that_names_a_modifier_comes_first_and_no_key_has_two_meanings() {
        let root = tempfile::tempdir().unwrap();
        crate::testing::git(root.path(), &["init", "-q", "-b", "main"]);
        let mut app = App::new(vec![root.path().into()]).unwrap();
        let press = |app: &App, code, modifiers| find(app, &KeyEvent::new(code, modifiers));
        let (none, control) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
        let w = |app: &App, modifiers| press(app, Key::Char('w'), modifiers);
        assert_eq!(w(&app, none), (worktrees::ADD.action)(&app));
        assert_eq!(w(&app, control), (tabs::CLOSE.action)(&app));
        assert_eq!(w(&app, KeyModifiers::ALT), (worktrees::ADD.action)(&app));
        let mut held = KeyEvent::new(Key::Char('w'), control);
        held.kind = KeyEventKind::Repeat;
        assert_eq!(find(&app, &held), None);
        let back = Some(Action::Tabs(TabAction::Pane(-1)));
        assert_eq!(press(&app, Key::F(7), control | KeyModifiers::SHIFT), back);
        // Without an open file these have nothing to do, and are not the letter.
        for c in ['g', 'f', 'q', 'n'] {
            assert_eq!(press(&app, Key::Char(c), control), None, "{c}");
            assert!(press(&app, Key::Char(c), none).is_some(), "{c}");
        }
        assert_eq!(press(&app, Key::Char('c'), control), Some(Action::Quit));
        // Ctrl+← falls back to the plain key.
        assert_eq!(
            press(&app, Key::Left, control),
            Some(Action::Worktrees(WorktreeAction::Switch(0)))
        );
        let past = Page::Conversation(crate::workspace::Record {
            session: "earlier".into(),
            transcript: Some("/records/one.jsonl".into()),
            resume: Some("claude --resume one".into()),
            cwd: None,
            at: 0,
        });
        for (right, page) in [
            (false, None),
            (true, None),
            (true, Some(Page::Issues)),
            (true, Some(past)),
        ] {
            app.focus_right = right;
            if let Some(page) = page {
                app.current_mut().open(page);
            }
            for (i, a) in ALL.iter().enumerate() {
                for b in &ALL[i + 1..] {
                    let same = a.bindings.iter().any(|x| {
                        let mut others = b.bindings.iter();
                        others.any(|y| (x.code, x.modifiers) == (y.code, y.modifiers))
                    });
                    let both = (a.action)(&app).is_some() && (b.action)(&app).is_some();
                    assert!(!(same && both), "{} and {}", a.name, b.name);
                }
            }
        }
    }
}
