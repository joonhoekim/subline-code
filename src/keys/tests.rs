//! What the table promises: every key is in it, no two commands of one place
//! share a key, and a file with mistakes still gives a window its keys.
use super::{file::load_from, file::resolve, *};
use crate::{Action, App, testing::git};
use crossterm::event::{Event, KeyModifiers as Mod};
use std::{collections::BTreeSet, fs, path::Path, path::PathBuf};

fn press(code: Key, modifiers: Mod) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn chosen(text: &str) -> Chosen {
    resolve(&serde_json::from_str(text).unwrap())
}

fn sources(dir: &Path, found: &mut Vec<(PathBuf, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs")
            && !path.to_string_lossy().ends_with("tests.rs")
        {
            let text = fs::read_to_string(&path).unwrap();
            // Tests at the end of a file press keys as a user does.
            let end = text.find("\nmod tests {").unwrap_or(text.len());
            found.push((path, text[..end].to_owned()));
        }
    }
}

/// The code of the program without its tests.
fn code() -> Vec<(PathBuf, String)> {
    let mut found = vec![];
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(found.len() > 100);
    found
}

#[test]
fn the_defaults_have_no_conflict_and_every_key_is_one_a_terminal_sends() {
    let table: Vec<_> = all().collect();
    let ids: BTreeSet<_> = table.iter().map(|s| s.id).collect();
    assert_eq!(ids.len(), table.len(), "an id is used twice");
    for (i, one) in table.iter().enumerate() {
        for binding in one.bindings {
            if !binding.is_fixed() {
                assert_eq!(binding.refused(one.place), None, "{}", one.id);
            }
            let text = binding.to_string();
            if binding.code != Key::BackTab {
                let read = Binding::parse(&text).unwrap();
                assert!(read.same(binding), "{text} of {}", one.id);
            }
            for other in &table[i + 1..] {
                let shared = other.bindings.iter().any(|b| b.same(binding));
                // Esc and the arrows do what the state of the place asks for.
                let both = one.place.shares(other.place) && shared && !binding.is_fixed();
                assert!(!both, "{text}: {} and {}", one.id, other.id);
            }
        }
    }
}

#[test]
fn every_command_in_the_code_is_in_the_table() {
    let ids: BTreeSet<_> = all().map(|s| s.id).collect();
    let mut names = 0;
    for (path, text) in code() {
        // Commands are written with their id, or through a small function or
        // macro that takes it first.
        let app = path.components().any(|c| c.as_os_str() == "app") || path.ends_with("jump.rs");
        if !app {
            continue;
        }
        for part in text.split("pub const ").skip(1) {
            let Some((head, body)) = part.split_once('=') else {
                continue;
            };
            if !head.trim_end().ends_with(": Command") {
                continue;
            }
            let body = body.split("pub const ").next().unwrap();
            let id = body.split('"').nth(1).unwrap_or_default();
            assert!(
                ids.contains(id) || body.contains("gesture(") || body.contains("row("),
                "{head} of {} is not in the table",
                path.display()
            );
            names += 1;
        }
    }
    assert!(names > 80, "{names}");
}

#[test]
fn every_key_of_a_dialog_is_heard_somewhere() {
    let table = include_str!("dialogs.rs");
    let code = code();
    let mut module = "";
    let mut count = 0;
    for line in table.split("\ndialogs! {").nth(1).unwrap().lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        match words[..] {
            [name, _, "{"] => module = name,
            [name, id, ..] if id.starts_with('"') => {
                let heard = code.iter().any(|(path, text)| {
                    !path.ends_with("keys/dialogs.rs")
                        && (text.contains(&format!("{module} as keys"))
                            || text.contains(&format!("{module} as own"))
                            || text.contains(&format!("{module}::{name}"))
                            || path.ends_with("history.rs"))
                        && [format!("::{name}.pressed("), format!("::{name}, ")]
                            .iter()
                            .any(|used| text.contains(used))
                });
                assert!(heard, "nothing hears {id}");
                count += 1;
            }
            _ => {}
        }
    }
    assert_eq!(count, DIALOGS.len());
}

#[test]
fn no_key_is_written_beside_the_table() {
    // These edit text, or pass keys on to a program.
    let free = [
        "src/live.rs",
        "src/live/",
        "src/widgets/text.rs",
        "src/browser/",
        "src/keys",
    ];
    let mut wrong = vec![];
    for (path, text) in code() {
        let path = path.to_string_lossy();
        if free.iter().any(|f| path.contains(f)) {
            continue;
        }
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            // A command names its keys where it is declared, which the table reads.
            let declares =
                line.contains("bindings") || line.starts_with("&[") || line.starts_with("alt_key(");
            let hears = [
                "Key::Char('",
                "KeyPress::Char('",
                "KeyCode::Char('",
                "Key::F(",
                "KeyPress::F(",
            ]
            .iter()
            .any(|k| line.contains(k));
            // Ctrl+C cancels and Space presses what is selected, everywhere.
            let fixed = line.contains("Char('c')") || line.contains("Char(' ')");
            // Function keys leave the message for the window.
            let edits = path.ends_with("editor/input.rs") && line.contains("if ctrl")
                || line.contains("Key::F(_)")
                || path.ends_with("app/commit.rs") && line.contains("area.");
            if hears && !fixed && !edits && !declares && !line.starts_with("//") {
                wrong.push(format!("{path}:{} {line}", n + 1));
            }
            let mut quoted = line.split('"').skip(1).step_by(2);
            let names = |t: &str| {
                let mut words = t.split(|c: char| c.is_whitespace() || "·.,()".contains(c));
                words.any(|w| {
                    let w = w.trim_start_matches('^');
                    let held = ["Ctrl+", "Alt+"].iter().any(|m| {
                        w.strip_prefix(m)
                            .is_some_and(|k| k.len() == 1 && k != "Z" && k != "C")
                    });
                    let function = w.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
                    held || function && w != "F6"
                })
            };
            let label = quoted.any(names)
                || line.contains("keycap(\"")
                    && line.split("keycap(\"").skip(1).any(|k| {
                        let key = k.split('"').next().unwrap_or_default();
                        key.len() == 1 && key.is_ascii()
                    });
            if label && !line.starts_with("//") {
                wrong.push(format!("{path}:{} {line}", n + 1));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn keys_are_written_and_read_the_same_way() {
    for (text, shown) in [
        ("ctrl+w", "Ctrl+W"),
        ("Alt+Shift+o", "Alt+Shift+O"),
        ("F5", "F5"),
        ("shift+f7", "Shift+F7"),
        ("Shift+x", "X"),
        ("+", "+"),
        ("Alt++", "Alt++"),
        ("Plus", "+"),
        ("space", "Space"),
        ("ctrl+pagedown", "Ctrl+PgDn"),
        ("한", "한"),
    ] {
        let binding = Binding::parse(text).unwrap();
        assert_eq!(binding.to_string(), shown);
        assert!(Binding::parse(shown).unwrap().same(&binding), "{text}");
    }
    for text in [
        "",
        "Ctrl+",
        "Hyper+x",
        "Super+x",
        "F25",
        "Ctrl+Shift+K",
        "Shift+1",
        "word",
    ] {
        let refused = Binding::parse(text).map(|b| b.refused(Place::Window));
        assert!(!matches!(refused, Ok(None)), "{text}");
    }
}

#[test]
fn keys_that_must_always_work_or_that_a_terminal_mixes_up_are_refused() {
    let window = |text: &str| Binding::parse(text).unwrap().refused(Place::Window);
    for text in [
        "Enter",
        "Esc",
        "Tab",
        "Shift+Tab",
        "Up",
        "Shift+Down",
        "PgDn",
        "Ctrl+C",
        "F6",
        "Ctrl+I",
        "Ctrl+M",
        "Ctrl+[",
        "Ctrl+1",
        "Alt+[",
        "Alt+O",
    ] {
        // Shift+O and [ begin the keys that a terminal sends with Escape.
        let text = if text == "Alt+O" { "Alt+Shift+O" } else { text };
        assert!(window(text).is_some(), "{text}");
    }
    for text in ["x", "Ctrl+Up", "Ctrl+W", "Alt+Enter+x", "F5", "Shift+F6"] {
        if let Ok(binding) = Binding::parse(text) {
            assert_eq!(binding.refused(Place::Window), None, "{text}");
        }
    }
    let typing = |text: &str| Binding::parse(text).unwrap().refused(Place::NoteForm);
    for text in ["x", "Space", "Delete", "Backspace", "Ctrl+U", "Ctrl+Z"] {
        assert!(typing(text).is_some(), "{text}");
    }
    assert_eq!(typing("Alt+X"), None);
    assert!(Binding::parse("F11").unwrap().remark().is_some());
    assert!(Binding::parse("Ctrl+H").unwrap().remark().is_some());
}

#[test]
fn a_wrong_entry_leaves_its_command_with_the_defaults_and_is_named() {
    let chosen = chosen(
        r#"{
            "tabs.close": ["Ctrl+W", "Alt+W"],
            "window.usage": "Hyper+Q",
            "window.settings": 5,
            "window.help": ["F1"],
            "worktrees.add": "Esc",
            "no.such": "x",
            "projects.open": "q",
            "window.saved": []
        }"#,
    );
    let named: Vec<_> = chosen.problems.iter().map(|p| p.id.as_str()).collect();
    for id in [
        "no.such",
        "window.usage",
        "window.settings",
        "worktrees.add",
        "projects.open",
    ] {
        assert!(named.contains(&id), "{id} in {named:?}");
        assert!(!chosen.keys.contains_key(id));
    }
    assert_eq!(named.len(), 5, "{:?}", chosen.problems);
    assert_eq!(chosen.keys["tabs.close"].len(), 2);
    assert!(chosen.keys["window.saved"].is_empty());
    install(chosen);
    // Its other default keys stay, as they cannot be changed.
    assert!(named_keys("window.help").contains("F1"));
    assert_eq!(crate::app::command::general::SAVED.key(), "");
    install(Chosen::default());
}

fn named_keys(id: &str) -> String {
    named(id).unwrap().keys().unwrap_or_default()
}

#[test]
fn entries_that_take_each_others_keys_are_no_conflict_but_two_of_one_key_are() {
    let up = named("view.up").unwrap();
    let swapped = chosen(r#"{"window.saved": "?", "window.help": "i"}"#);
    assert_eq!(swapped.problems, [], "{}", up.id);
    let twice = chosen(r#"{"window.saved": "F9", "window.help": "F9"}"#);
    assert_eq!(twice.problems.len(), 1);
    assert_eq!(twice.keys.len(), 1);
    // A dialog and the window never hear a key together.
    let apart = chosen(r#"{"notes.send": "q", "notes.close": "s"}"#);
    assert_eq!(apart.problems, []);
}

#[test]
fn a_file_that_cannot_be_read_still_gives_the_defaults() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_from(dir.path()), Chosen::default());
    for text in ["{", "[]", "\"x\"", ""] {
        fs::write(dir.path().join("keys.json"), text).unwrap();
        let chosen = load_from(dir.path());
        assert!(
            chosen.keys.is_empty() && chosen.problems.len() == 1,
            "{text}"
        );
        // Nothing writes over what a person may want to repair.
        assert!(save(Some(dir.path()), vec![]).is_err(), "{text}");
        assert_eq!(
            fs::read_to_string(dir.path().join("keys.json")).unwrap(),
            text
        );
    }
    fs::write(dir.path().join("keys.json"), vec![b' '; 300 * 1024]).unwrap();
    assert_eq!(load_from(dir.path()).problems.len(), 1);
    // The way back to the defaults is open all the same.
    reset(Some(dir.path())).unwrap();
    assert_eq!(load_from(dir.path()), Chosen::default());
}

#[test]
fn a_change_keeps_the_other_entries_of_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("keys.json");
    fs::write(&file, r#"{"later.version": ["F9"], "tabs.close": "Alt+W"}"#).unwrap();
    let keys = vec![Binding::parse("Alt+Q").unwrap()];
    save(Some(dir.path()), vec![("window.saved", Some(keys))]).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    for part in ["later.version", "F9", "Alt+W", "Alt+Q"] {
        assert!(text.contains(part), "{part} in {text}");
    }
    save(Some(dir.path()), vec![("window.saved", None)]).unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains("Alt+Q"));
}

fn app() -> (tempfile::TempDir, App) {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    let app = App::new(vec![root.path().into()]).unwrap();
    (root, app)
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|f| app.layout = crate::ui::draw(f, app))
        .unwrap();
    let buffer = terminal.backend().buffer().clone();
    let rows = buffer.content().chunks(width.into());
    rows.map(|r| r.iter().map(|c| c.symbol()).collect::<String>() + "\n")
        .collect()
}

#[test]
fn a_changed_key_acts_and_the_help_page_and_the_buttons_name_it() {
    let (_root, mut app) = app();
    app.preferences.shortcuts = true;
    assert!(screen(&mut app, 120, 40).contains("?  Keys"));
    install(chosen(r#"{"window.help": "F9", "window.quit": "Alt+Q"}"#));
    let shown = screen(&mut app, 120, 40);
    assert!(
        shown.contains("F9  Keys") && shown.contains("Alt+Q"),
        "{shown}"
    );
    let help = |app: &App, code| crate::app::commands::find(app, &press(code, Mod::NONE));
    assert_eq!(help(&app, Key::Char('?')), None);
    assert_eq!(help(&app, Key::F(9)), Some(Action::Help));
    // Ctrl+C is a way out that nobody can lose.
    let end = crate::app::commands::find(&app, &press(Key::Char('c'), Mod::CONTROL));
    assert_eq!(end, Some(Action::Quit));
    let rows: Vec<_> = crate::app::commands::help(&app).collect();
    assert!(rows.iter().any(|(k, _)| k == "Esc / Alt+Q"));
    install(Chosen::default());
}

/// The page over a window, with its own folder.
fn page(dir: &Path) -> Page {
    let mut page = Page::new();
    page.dir = Some(dir.into());
    page
}

fn at(page: &mut Page, app: &App, id: &str) {
    for c in id.chars() {
        page.handle(&app.layout, &Event::Key(press(Key::Char(c), Mod::NONE)));
    }
    page.select(id);
    assert_eq!(page.selected().unwrap().id, id);
}

#[test]
fn the_page_changes_a_key_asks_about_a_conflict_and_goes_back() {
    let dir = tempfile::tempdir().unwrap();
    let (_root, app) = app();
    let mut page = page(dir.path());
    let send = |page: &mut Page, code, modifiers| {
        assert!(!page.handle(&app.layout, &Event::Key(press(code, modifiers))));
    };
    at(&mut page, &app, "window.saved");
    // Tab is refused, and the page still waits for a key.
    send(&mut page, Key::Enter, Mod::NONE);
    send(&mut page, Key::Tab, Mod::NONE);
    send(&mut page, Key::F(9), Mod::NONE);
    assert_eq!(named_keys("window.saved"), "F9");
    assert_eq!(load_from(dir.path()).keys.len(), 1);
    // Quit has q. Esc keeps it, Enter moves it.
    send(&mut page, Key::Enter, Mod::NONE);
    send(&mut page, Key::Char('q'), Mod::NONE);
    send(&mut page, Key::Esc, Mod::NONE);
    assert_eq!(named_keys("window.saved"), "F9");
    send(&mut page, Key::Enter, Mod::NONE);
    send(&mut page, Key::Char('q'), Mod::NONE);
    send(&mut page, Key::Enter, Mod::NONE);
    assert_eq!(named_keys("window.saved"), "q");
    assert_eq!(named_keys("window.quit"), "Ctrl+C");
    // A second key, none at all, and the default.
    send(&mut page, Key::Char('a'), Mod::ALT);
    send(&mut page, Key::F(8), Mod::ALT);
    assert_eq!(named_keys("window.saved"), "q / Alt+F8");
    send(&mut page, Key::Char('x'), Mod::ALT);
    assert_eq!(named_keys("window.saved"), "");
    send(&mut page, Key::Char('d'), Mod::ALT);
    assert_eq!(named_keys("window.saved"), "i");
    assert_eq!(load_from(dir.path()).keys.len(), 1, "quit is still changed");
    assert!(page.handle(&app.layout, &Event::Key(press(Key::Esc, Mod::NONE))));
    install(Chosen::default());
}

#[test]
fn a_failed_save_changes_nothing_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("keys.json"), "{ my notes").unwrap();
    let (_root, mut app) = app();
    let mut page = page(dir.path());
    at(&mut page, &app, "window.saved");
    for code in [Key::Enter, Key::F(9)] {
        page.handle(&app.layout, &Event::Key(press(code, Mod::NONE)));
    }
    assert_eq!(named_keys("window.saved"), "i");
    app.overlay.open(page);
    assert!(screen(&mut app, 100, 30).contains("keys.json"));
}

#[test]
fn the_page_is_usable_in_a_small_window_and_with_the_mouse() {
    let dir = tempfile::tempdir().unwrap();
    let (_root, mut app) = app();
    app.overlay.open(page(dir.path()));
    for (width, height) in [(44, 10), (80, 24), (160, 50)] {
        let shown = screen(&mut app, width, height);
        for text in ["Keys", "All defaults", "Back", "Change", "Window"] {
            assert!(shown.contains(text), "{text} at {width}x{height}\n{shown}");
        }
    }
    screen(&mut app, 44, 10);
    // The first row comes back with the name of its place.
    for code in [
        Key::PageDown,
        Key::PageDown,
        Key::PageUp,
        Key::PageUp,
        Key::PageUp,
    ] {
        app.handle(Event::Key(press(code, Mod::NONE))).unwrap();
        screen(&mut app, 44, 10);
    }
    let shown = screen(&mut app, 44, 10);
    assert!(
        shown.contains("│ Window") && shown.contains("Open project"),
        "{shown}"
    );
    let targets = app.layout.targets.clone();
    assert!(targets.iter().any(|(r, _)| r.height == 1 && r.width > 30));
    // Every place and its commands are listed, also those without a key.
    let mut page = Page::new();
    for c in "hide white".chars() {
        page.handle(&app.layout, &Event::Key(press(Key::Char(c), Mod::NONE)));
    }
    assert_eq!(
        page.selected().unwrap().id,
        "review.space".replace("review", "diff")
    );
}

#[test]
fn a_terminal_gives_up_only_f6_and_function_keys() {
    let f = |n| press(Key::F(n), Mod::NONE);
    assert!(leaves_terminal(&f(6)) && !leaves_terminal(&f(5)));
    assert!(passes_terminal(&f(12)) && !passes_terminal(&press(Key::Char('p'), Mod::CONTROL)));
}
