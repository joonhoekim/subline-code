//! Everything a person can choose by key, with its name and when it applies.
//! Keys, the help page, menus and the status bar read this one table. With the
//! keys of dialogs in `crate::keys` it is all that a user can change.
use super::*;
use crate::keys::{self, Shortcut};
use crossterm::event::{KeyEvent, KeyEventKind};

pub struct Command {
    /// Its name in the file of keys. Renaming one drops the key a user chose.
    pub id: &'static str,
    /// The label in a menu.
    pub name: &'static str,
    /// Where its keys are heard.
    pub place: Place,
    /// Its keys unless the user chose others. None is fine: it can be given one.
    pub bindings: &'static [Binding],
    pub help: HelpRow,
    /// The action for the current screen. With None the key is free for the
    /// next command that has it.
    pub action: fn(&App) -> Option<Action>,
    /// Whether to offer it. The key still works, and may explain in an error
    /// what is missing.
    pub available: fn(&App) -> bool,
}

impl Command {
    pub const fn shortcut(&self) -> Shortcut {
        Shortcut {
            id: self.id,
            name: self.name,
            place: self.place,
            bindings: self.bindings,
        }
    }

    /// The key as buttons and lists print it, or nothing.
    pub fn key(&self) -> String {
        self.shortcut().key()
    }
}

/// How the help page shows a command.
pub enum HelpRow {
    /// Its keys and name.
    Own,
    /// The same, while it is available.
    Offered,
    /// The keys of these commands, by id, and a text about them.
    Row(&'static [&'static str], &'static str),
    /// The pointer, or a key that cannot be changed.
    Gesture(&'static str, &'static str),
    /// Part of the row of a related command.
    Shared,
}

/// A line of the help page that is no command.
const fn line(help: HelpRow) -> Command {
    Command {
        id: "",
        name: "",
        place: Place::Window,
        bindings: &[],
        help,
        action: |_| None,
        available: |_| false,
    }
}

const fn gesture(keys: &'static str, text: &'static str) -> Command {
    line(HelpRow::Gesture(keys, text))
}

/// A row about keys of a page or dialog, by id.
pub const fn row(ids: &'static [&'static str], text: &'static str) -> Command {
    line(HelpRow::Row(ids, text))
}

pub const SAVED: Command = Command {
    id: "window.saved",
    name: "Saved artifacts",
    place: Place::Window,
    bindings: &[char('i')],
    help: HelpRow::Row(&["window.saved"], "Saved artifacts"),
    action: |_| Some(Action::Saved),
    available: |_| true,
};
pub const HELP: Command = Command {
    id: "window.help",
    name: "Keyboard shortcuts",
    place: Place::Window,
    bindings: &[char('?')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Help),
    available: |_| true,
};
pub const SETTINGS: Command = Command {
    id: "window.settings",
    name: "Settings",
    place: Place::Window,
    bindings: &[char(',')],
    help: HelpRow::Row(
        &["window.settings", "window.theme"],
        "Settings / switch theme",
    ),
    action: |_| Some(Action::Settings),
    available: |_| true,
};
/// Reached from the settings and by name.
pub const SETUP: Command = Command {
    id: "window.setup",
    name: "Check the setup",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |_| Some(Action::Setup),
    available: |_| true,
};
pub const THEME: Command = Command {
    id: "window.theme",
    name: "Switch theme",
    place: Place::Window,
    bindings: &[char('t')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Theme),
    available: |_| true,
};
pub const USAGE: Command = Command {
    id: "window.usage",
    name: "Usage limits",
    place: Place::Window,
    bindings: &[char('U')],
    help: HelpRow::Row(&["window.usage"], "Usage details when available"),
    action: |app| app.has_usage().then_some(Action::Usage),
    available: App::has_usage,
};
pub const QUIT: Command = Command {
    id: "window.quit",
    name: "Quit",
    place: Place::Window,
    bindings: &[char('q'), ctrl('c')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Quit),
    available: |_| true,
};
pub const KEYS: Command = Command {
    id: "window.keys",
    name: "Change keys…",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |_| Some(Action::Keys),
    available: |_| true,
};
const F6: Command = gesture("F6", "From a terminal back to the workbench");
const PANES: Command = row(
    &["tabs.next-pane", "tabs.previous-pane"],
    "Next / previous pane",
);
const RANGE: Command = gesture("Shift click/←→", "Select range · Ctrl or Alt click toggles");
const MENU: Command = gesture("Right click", "Context menu · Esc dismisses");
const DRAG_TAB: Command = gesture("Drag tab", "Reorder or dock at a pane edge");
const DRAG_BORDER: Command = gesture("Drag border", "Resize a pane or sidebar");

/// Commands that belong to no area.
pub mod general {
    pub use super::{HELP, KEYS, QUIT, SAVED, SETTINGS, USAGE};
}

/// In the order of the help page. An area lists its commands here.
pub const ALL: &[&Command] = &[
    &files::LARGER,
    &files::SMALLER,
    &files::FIT,
    &files::TOP,
    &files::BOTTOM,
    &review::UP,
    &review::DOWN,
    &review::SELECT_UP,
    &review::PAGE_UP,
    &review::PAGE_DOWN,
    &review::OLD_SIDE,
    &review::NEW_SIDE,
    &review::LEAVE,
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
    &listing::FILTER,
    &listing::ARRANGE,
    &listing::UNFILTER,
    &listing::MARK,
    &listing::CLEAR_MARKS,
    &listing::CLEAN_UP,
    &listing::UNREAD,
    &worktrees::NAME,
    &worktrees::SETUP,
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
    &instructions::DRAFT_MESSAGE,
    &instructions::COMMIT,
    &instructions::GIT,
    &instructions::CONFLICTS,
    &instructions::DRAFT_PULL,
    &instructions::CHECKS,
    &instructions::COMMENTS,
    &instructions::ISSUE,
    &instructions::SETTINGS,
    &branch::OPEN,
    &branch::SYNC,
    &branch::FORCE,
    &branch::COMPARE,
    &branch::COPY,
    &branch::END,
    &view::ENTER,
    &F6,
    &PANES,
    &tabs::NEXT_PANE,
    &tabs::PREVIOUS_PANE,
    &tabs::PREVIOUS,
    &tabs::NEXT,
    &tabs::CLOSE,
    &tabs::REOPEN,
    &tabs::PIN,
    &tabs::NAME,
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
    &requests::LIST,
    &crate::jump::OPEN,
    &crate::jump::BACK,
    &crate::jump::FORWARD,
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
    &KEYS,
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
    &sessions::END,
    &worktrees::REFRESH,
    &tools::FIRST,
    &decisions::SHOW,
    &view::WIDE,
    &tabs::CLEAR_MARKS,
    &view::HOME,
    &QUIT,
    &HELP,
];

/// The commands, without the lines that are only for the help page.
pub fn all() -> impl Iterator<Item = &'static Command> {
    ALL.iter().copied().filter(|c| !c.id.is_empty())
}

/// The command for a key, if one applies to the current screen. The list with
/// the focus comes before the page in front, and the page before the window.
pub fn find(app: &App, key: &KeyEvent) -> Option<Action> {
    for named in [true, false] {
        for depth in 0..Place::DEPTHS {
            for command in all().filter(|c| c.place.depth() == depth) {
                let bindings = command.shortcut().bindings();
                let mut bindings = bindings.iter();
                let Some(binding) = bindings.find(|b| b.hears(key) && b.is_named() == named) else {
                    continue;
                };
                let Some(action) = (command.action)(app) else {
                    continue;
                };
                let ignored = binding.once && key.kind == KeyEventKind::Repeat;
                return (!ignored).then_some(action);
            }
        }
    }
    None
}

/// The parts of the help page, each with the beginnings of the ids in it. What
/// a new user needs comes first, and an id goes to the first part that has it.
const PARTS: &[(&str, &[&str])] = &[
    (
        "To begin with",
        &[
            "jump.",
            "agents.",
            "decisions.",
            "view.enter",
            "F6",
            "Right click",
            "incoming.",
        ],
    ),
    (
        "Projects and worktrees",
        &["projects.", "worktrees.", "sessions.", "before.", "forge."],
    ),
    (
        "Lists and files",
        &[
            "view.up",
            "view.sidebar",
            "view.files",
            "files.",
            "explorer.",
            "search.",
            "selection.",
            "view.page",
        ],
    ),
    (
        "Changes and commits",
        &["changes.", "staging.", "commit.", "branch."],
    ),
    (
        "Diffs and notes",
        &["diff.", "notes.", "history.", "blame."],
    ),
    (
        "Conversations and commands",
        &["conversation.", "past.", "quick.", "automations."],
    ),
    ("Tabs and panes", &["tabs.", "Shift click", "Drag"]),
    ("Window", &[""]),
];

/// The rows of the help page below the names of its parts, which have no key.
/// A command without a key has no row.
pub fn help(app: &App) -> Vec<(String, &'static str)> {
    rows(|command| (command.available)(app))
}

fn rows(available: impl Fn(&Command) -> bool) -> Vec<(String, &'static str)> {
    let mut parts: Vec<_> = PARTS.iter().map(|(name, _)| (*name, vec![])).collect();
    for command in ALL {
        let (id, row) = match command.help {
            HelpRow::Offered if !available(command) => continue,
            HelpRow::Own | HelpRow::Offered => (
                command.id,
                command.shortcut().keys().zip(Some(command.name)),
            ),
            HelpRow::Row(ids, text) => (ids[0], keys::together(ids).zip(Some(text))),
            HelpRow::Gesture(keys, text) => (keys, Some((keys.into(), text))),
            HelpRow::Shared => continue,
        };
        let has = |(_, starts): &(_, &[&str])| starts.iter().any(|s| id.starts_with(s));
        if let (Some(row), Some(part)) = (row, PARTS.iter().position(has)) {
            parts[part].1.push(row);
        }
    }
    parts.retain(|(_, rows)| !rows.is_empty());
    let rows = |(name, rows)| std::iter::once((String::new(), name)).chain(rows);
    parts.into_iter().flat_map(rows).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `SLC_WRITE_KEYS=1 cargo test lists_every_key` brings the page up to date.
    #[test]
    fn the_guide_lists_every_key() {
        let mut page = String::from(
            "# Keys\n\nThese are the keys unless you [choose others](settings.md#keys). \
             `?` shows the current ones. In a terminal press F6 first.\n",
        );
        for (key, text) in rows(|_| true) {
            page += &match key.is_empty() {
                true => format!("\n## {text}\n\n| Keys | Action |\n| --- | --- |\n"),
                false => format!("| {} | {text} |\n", key.replace('|', "\\|")),
            };
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/docs/keys.md");
        if std::env::var_os("SLC_WRITE_KEYS").is_some() {
            std::fs::write(path, &page).unwrap();
        }
        let guide = std::fs::read_to_string(path).unwrap();
        assert!(guide == page, "docs/keys.md is not what the commands say");
    }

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
            // The key of a command leads to it, or to one that is in front.
            for command in all() {
                let Some(action) = (command.action)(&app) else {
                    continue;
                };
                for binding in command.bindings {
                    let found = find(&app, &binding.event());
                    let front = all().any(|c| {
                        c.place.depth() < command.place.depth() && (c.action)(&app) == found
                    });
                    assert!(found == Some(action) || front, "{}", command.id);
                }
            }
        }
    }
}
