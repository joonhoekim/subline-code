//! The keys of dialogs, of lists and of pages with keys of their own. A key
//! listed here can be changed, and the code that hears it asks
//! `keys::notes::SEND.pressed(key)` and prints `keys::notes::SEND.key()`.
use super::{Binding, Place, Shortcut, char, ctrl};
use crossterm::event::{KeyCode as Key, KeyModifiers};

const fn alt(c: char) -> Binding {
    super::alt_key(Key::Char(c), KeyModifiers::ALT)
}

const fn other(code: Key) -> Binding {
    Binding::new(code)
}

macro_rules! dialogs {
    ($($module:ident $place:ident {
        $($const:ident $id:literal $name:literal [$($binding:expr),*];)*
    })*) => {
        $(pub mod $module {
            use super::*;
            $(pub const $const: Shortcut = Shortcut {
                id: $id,
                name: $name,
                place: Place::$place,
                bindings: &[$($binding),*],
            };)*
        })*

        pub(super) const DIALOGS: &[Shortcut] = &[$($($module::$const,)*)*];
    };
}

dialogs! {
    find_bar FindBar {
        CASE "find-bar.case" "Match upper and lower case" [alt('c')];
    }
    history History {
        MESSAGE "history.message" "Whole message, or the list again" [char(' ')];
        COPY "history.copy" "Copy ID" [char('y')];
        WORKTREE "history.worktree" "New worktree from this commit" [char('w')];
        SEARCH "history.search" "Search commits" [char('/')];
        ALL "history.all" "All branches or this one" [char('o')];
    }
    blame Blame {
        COPY "blame.copy" "Copy ID" [char('y')];
        BEFORE "blame.before" "The file before this commit" [char('p')];
    }
    search Search {
        CASE "search.case" "Match upper and lower case" [alt('c')];
        WORD "search.word" "Match whole words" [alt('w')];
        REGEX "search.regex" "Use a regular expression" [alt('r')];
    }
    past Past {
        PROJECT "past.project" "This project or all" [alt('p')];
        AGENT "past.agent" "One agent or all" [alt('a')];
        TIME "past.time" "Another time" [alt('t')];
    }
    past_list PastList {
        FIELD "past-list.field" "Type in the search field" [char('/')];
    }
    hand_off HandOff {
        START "hand-off.start" "Start" [ctrl('s')];
    }
    hand_comments HandComments {
        CHECK "hand-comments.check" "Select or deselect" [char(' ')];
        ALL "hand-comments.all" "Select all" [char('a')];
    }
    instructions Instructions {
        SAVE "instructions.save" "Save" [ctrl('s')];
        BUILT_IN "instructions.built-in" "The built-in text" [other(Key::F(2))];
        PLACE "instructions.place" "For this project or every one" [other(Key::F(3))];
    }
    lists Lists {
        UP "lists.up" "Up" [char('k')];
        DOWN "lists.down" "Down" [char('j')];
    }
    settings Settings {
        DEFAULTS "settings.defaults" "Defaults" [char('r')];
        KEYS "settings.keys" "Change keys…" [char('k')];
        SETUP "settings.setup" "Setup" [char('s')];
    }
    setup Setup {
        AGAIN "setup.again" "Check again" [char('r')];
    }
    choices Keys {
        ADD "keys.add" "Add another key" [alt('a')];
        REMOVE "keys.remove" "Remove its keys" [alt('x')];
        DEFAULT "keys.default" "Its default keys" [alt('d')];
    }
    project_settings ProjectSettings {
        RESET "project-settings.reset" "Back to the default" [other(Key::Delete), other(Key::Backspace)];
        APPROVE "project-settings.approve" "Read a proposed command" [char('a')];
        FILE "project-settings.file" "Edit the file" [char('e')];
    }
    automations Automations {
        SWITCH "automations.switch" "Turn on or off" [char(' ')];
        RUN "automations.run" "Run now" [char('n')];
        OPEN "automations.open-run" "Open its session" [char('o')];
        FILE "automations.file" "Edit the file" [char('e')];
        STOP "automations.stop" "Stop the run" [char('s')];
    }
    notes Notes {
        CLOSE "notes.close" "Close" [char('q')];
        CHECK "notes.check" "Select or deselect" [char(' ')];
        ALL "notes.all" "Select all" [char('a')];
        SEND "notes.send" "Send…" [char('s')];
        COPY "notes.copy" "Copy" [char('c')];
        RESOLVE "notes.resolve" "Resolve" [char('r')];
        DELETE "notes.delete" "Delete" [char('d'), other(Key::Delete)];
        EDIT "notes.edit" "Edit" [char('e')];
    }
    note_form NoteForm {
        SAVE "note-form.save" "Save" [ctrl('s')];
    }
    compose Compose {
        SEND "compose.send" "Send" [ctrl('s')];
        DRAFT "compose.draft" "Draft with an agent" [alt('d')];
    }
    send_notes SendNotes {
        ENTER "send-notes.enter" "Press Enter after the text or not" [char(' ')];
        COPY "send-notes.copy" "Copy" [char('c')];
    }
    send_text SendText {
        COPY "send-text.copy" "Copy" [char('c')];
    }
    quick QuickCommands {
        NEW "quick-commands.new" "New" [ctrl('n')];
        EDIT "quick-commands.edit" "Edit" [ctrl('e')];
        DELETE "quick-commands.delete" "Delete" [ctrl('x')];
        UP "quick-commands.up" "Move up" [alt('k')];
        DOWN "quick-commands.down" "Move down" [alt('j')];
    }
    quick_form QuickForm {
        SAVE "quick-form.save" "Save" [ctrl('s')];
        RUNS "quick-form.runs" "What it does" [other(Key::F(2))];
        HERE "quick-form.here" "In this project or everywhere" [other(Key::F(3))];
    }
    open_file OpenFile {
        IGNORED "open-file.ignored" "Ignored files" [alt('i')];
    }
    folders Folders {
        ADD "folders.add" "Add this folder, or select all" [char('a')];
        NEW "folders.new" "New folder" [char('n')];
        SCAN "folders.scan" "Find repositories" [char('s')];
        HOME "folders.home" "Home folder" [char('h')];
        HIDDEN "folders.hidden" "Hidden folders" [char('.')];
        PATH "folders.path" "Type a path" [other(Key::F(2))];
        UP "folders.up" "Folder above" [other(Key::Backspace)];
    }
    cleanup Cleanup {
        PICK "cleanup.pick" "Choose a worktree" [char(' ')];
        ALL "cleanup.all" "Choose all or none" [char('a')];
        ALONE "cleanup.alone" "Remove this one by itself" [char('d'), other(Key::Delete)];
    }
    new_worktree NewWorktree {
        EXISTING "new-worktree.existing" "New or existing branch" [other(Key::F(2))];
    }
    switch SwitchBranch {
        NEW "switch-branch.new" "New branch" [ctrl('n')];
    }
    before Before {
        CHOOSE "before.choose" "Select or deselect" [char(' ')];
        FORGET "before.forget" "Forget" [char('d'), char('D')];
        SCREEN "before.screen" "Its last screen" [char('s'), char('S')];
    }
    decision Decision {
        WRITE "decision.write" "Write an answer" [char('w')];
        REFUSE "decision.refuse" "Decline or deny" [char('x')];
        NEXT "decision.next" "Next question" [char('n')];
    }
    artifact Artifact {
        COPY "artifact.copy" "Copy" [char('c')];
        PARENT "artifact.parent" "The version before" [char('p')];
    }
    artifacts Artifacts {
        REFRESH "artifacts.refresh" "Refresh" [other(Key::F(5))];
    }
    editor Editor {
        SAVE "editor.save" "Save" [ctrl('s')];
        FIND "editor.find" "Find and replace" [ctrl('f')];
        NEXT "editor.next" "Next match" [other(Key::F(3))];
        PREVIOUS "editor.previous" "Previous match" [super::super::alt_key(Key::F(3), KeyModifiers::SHIFT)];
        CASE "editor.case" "Match upper and lower case" [alt('c')];
        WRAP "editor.wrap" "Wrap lines" [ctrl('g')];
        COMPARE "editor.compare" "Compare with the file" [other(Key::F(5)), ctrl('d')];
        MERGE "editor.merge" "Merge a file that changed on disk" [other(Key::F(6))];
        THEIRS "editor.theirs" "Take the text on disk" [other(Key::F(7))];
        MINE "editor.mine" "Keep this text" [other(Key::F(8))];
    }
    close_editor CloseEditor {
        SAVE "close-editor.save" "Save and close" [char('s')];
        DISCARD "close-editor.discard" "Close without saving" [char('d')];
    }
}
