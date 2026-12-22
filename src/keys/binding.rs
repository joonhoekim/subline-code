//! One key with its modifiers: how it is matched, written and read, and which
//! keys no command can have.
use super::Place;
use crossterm::event::{KeyCode as Key, KeyEvent, KeyModifiers as Mod};
use std::fmt;

/// Modifiers a binding does not name are ignored in the window, and a binding
/// that names one is preferred: Alt+N is still N. Only Ctrl with a letter is a
/// key of its own, so Ctrl+F without a file to search does not become F.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub(super) code: Key,
    pub(super) modifiers: Mod,
    /// Ignore the repeats of a held key.
    pub once: bool,
}

pub const fn alt_key(code: Key, modifiers: Mod) -> Binding {
    Binding {
        code,
        modifiers,
        once: false,
    }
}

pub const fn char(c: char) -> Binding {
    Binding::new(Key::Char(c))
}

/// Terminals send Ctrl+Shift with a letter as Ctrl with it.
pub const fn ctrl(c: char) -> Binding {
    alt_key(Key::Char(c), Mod::CONTROL)
}

/// Why a key cannot be used.
pub type Refusal = String;

const NAMES: &[(&str, Key)] = &[
    ("Space", Key::Char(' ')),
    ("Enter", Key::Enter),
    ("Esc", Key::Esc),
    ("Tab", Key::Tab),
    ("Backspace", Key::Backspace),
    ("Delete", Key::Delete),
    ("Insert", Key::Insert),
    ("Menu", Key::Menu),
    ("Home", Key::Home),
    ("End", Key::End),
    ("PgUp", Key::PageUp),
    ("PgDn", Key::PageDown),
    ("↑", Key::Up),
    ("↓", Key::Down),
    ("←", Key::Left),
    ("→", Key::Right),
    // Other names that are read.
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("Up", Key::Up),
    ("Down", Key::Down),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Escape", Key::Esc),
    ("Plus", Key::Char('+')),
];

impl Binding {
    pub const fn new(code: Key) -> Self {
        alt_key(code, Mod::NONE)
    }

    pub const fn once(self) -> Self {
        Self { once: true, ..self }
    }

    pub fn is_named(&self) -> bool {
        !self.modifiers.is_empty()
    }

    pub fn is_function(&self) -> bool {
        matches!(self.code, Key::F(_))
    }

    pub fn same(&self, other: &Self) -> bool {
        (self.code, self.modifiers) == (other.code, other.modifiers)
    }

    /// The key a person pressed, as it would be written.
    pub fn pressed(key: &KeyEvent) -> Self {
        let mut modifiers = key.modifiers & (Mod::CONTROL | Mod::ALT | Mod::SHIFT);
        let mut code = key.code;
        if let Key::Char(c) = code {
            // The character says it already.
            modifiers -= Mod::SHIFT;
            if modifiers.contains(Mod::CONTROL) {
                code = Key::Char(c.to_ascii_lowercase());
            }
        }
        if code == Key::BackTab {
            code = Key::Tab;
            modifiers |= Mod::SHIFT;
        }
        alt_key(code, modifiers)
    }

    #[cfg(test)]
    pub fn event(&self) -> KeyEvent {
        KeyEvent::new(self.code, self.modifiers)
    }

    /// For the window, which forgives modifiers that nothing uses.
    pub fn hears(&self, key: &KeyEvent) -> bool {
        let pressed = Self::pressed(key);
        if self.code == Key::BackTab {
            return key.code == Key::BackTab;
        }
        self.code == pressed.code
            && match self.code {
                Key::Char(c)
                    if c.is_ascii_alphabetic() && pressed.modifiers.contains(Mod::CONTROL) =>
                {
                    self.modifiers.contains(Mod::CONTROL)
                        && pressed.modifiers.contains(self.modifiers)
                }
                // Terminals differ in what they report beside a letter.
                Key::Char(_) | Key::F(_) => key.modifiers.contains(self.modifiers),
                _ => self.modifiers.is_empty() || pressed.modifiers == self.modifiers,
            }
    }

    /// For a page or dialog, where other keys may go into a text.
    pub fn is(&self, key: &KeyEvent) -> bool {
        self.same(&Self::pressed(key))
    }

    /// Moving, confirming and leaving work the same everywhere, so nobody can
    /// lock themselves out.
    pub fn is_fixed(&self) -> bool {
        match self.code {
            Key::Enter | Key::Esc | Key::Tab | Key::BackTab => true,
            Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown => Mod::SHIFT.contains(self.modifiers),
            Key::Char('c') => self.modifiers == Mod::CONTROL,
            Key::F(6) => self.modifiers.is_empty(),
            _ => false,
        }
    }

    /// Why no command of this place can have the key.
    pub fn refused(&self, place: Place) -> Option<Refusal> {
        let control = self.modifiers.contains(Mod::CONTROL);
        let alt = self.modifiers.contains(Mod::ALT);
        let why = match self.code {
            Key::Tab | Key::BackTab => "always moves on. A terminal sends Ctrl+I as the same key",
            Key::Enter => "always confirms. A terminal sends Ctrl+M as the same key",
            Key::Esc => "always goes back. A terminal sends Ctrl+[ as the same key",
            Key::F(6) if self.is_fixed() => "always leaves a terminal",
            Key::Char('c') if self.is_fixed() => "always cancels or quits",
            _ if self.is_fixed() => "always moves or selects",
            Key::Char('i') if control => "is Tab to a terminal",
            Key::Char('m') if control => "is Enter to a terminal",
            Key::Char('[') if control => "is Esc to a terminal",
            Key::Char(c) if control && c != ' ' && !c.is_ascii_alphabetic() => {
                "is not sent by a terminal, or as another key"
            }
            Key::Char('[' | 'O') if alt => "begins other keys in a terminal",
            Key::Char(c) if c.is_control() => "is not a key",
            Key::Backspace if self.modifiers.intersects(Mod::CONTROL | Mod::SHIFT) => {
                "is Backspace to most terminals"
            }
            Key::Char(_) | Key::Backspace | Key::Delete | Key::Insert
                if place.typing() && !control && !alt =>
            {
                "is for the text here. Add Ctrl or Alt, or use a function key"
            }
            Key::Char('a' | 'u' | 'y' | 'z') if place.typing() && control && !alt => {
                "edits the text here"
            }
            Key::Char('h' | 'k' | 'v' | 'w' | 'x') if place == Place::Editor && control && !alt => {
                "edits the text here"
            }
            Key::Backspace | Key::Delete if place == Place::Editor => "edits the text here",
            Key::Char('1'..='9') if place == Place::Decision && !alt => {
                "chooses one of the answers here"
            }
            Key::Char(' ') if matches!(place, Place::Folders | Place::Settings) => {
                "chooses the row here"
            }
            Key::F(1..=24)
            | Key::Char(_)
            | Key::Backspace
            | Key::Delete
            | Key::Insert
            | Key::Menu
            | Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown => return None,
            _ => "cannot be used",
        };
        Some(format!("{self} {why}"))
    }

    /// Who may take the key before it gets here.
    pub fn remark(&self) -> Option<&'static str> {
        let control = self.modifiers.contains(Mod::CONTROL);
        let alt = self.modifiers.contains(Mod::ALT);
        let shift = self.modifiers.contains(Mod::SHIFT);
        Some(match self.code {
            Key::Char('h') if control => "Some terminals send Backspace as this key",
            Key::Char(' ') if control => "Input methods often switch languages with it",
            Key::Char(' ') if alt => "Many desktops open the window menu with it",
            Key::Insert if control || shift => "slt and other terminals copy and paste with it",
            Key::F(_) if alt => "Many desktops use Alt with function keys, such as Alt+F4",
            Key::F(1) => "Some terminals open their help with it",
            Key::F(10) => "Some terminals open their menu with it",
            Key::F(11) => "Many terminals switch to full screen with it",
            Key::F(13..) => "Few keyboards and terminals have it",
            Key::PageUp | Key::PageDown if control => "Many terminals switch their tabs with it",
            Key::Up | Key::Down | Key::Left | Key::Right if control && alt => {
                "Many desktops switch workspaces with it"
            }
            Key::Up | Key::Down | Key::Left | Key::Right if control && shift => {
                "slt goes to another pane with it"
            }
            Key::Up | Key::Down | Key::Left | Key::Right
                if control && cfg!(target_os = "macos") =>
            {
                "macOS switches spaces with it"
            }
            Key::Char(_) if alt && cfg!(target_os = "macos") => {
                "Many terminals type another character with Option"
            }
            _ => return None,
        })
    }

    /// `Ctrl+W`, `Shift+F7`, `Alt+Shift+O`, `?`, `Space`.
    pub fn parse(text: &str) -> Result<Self, Refusal> {
        let text = text.trim();
        let (held, name) = match text.strip_suffix('+') {
            Some("") => ("", "+"),
            Some(rest) => (rest.strip_suffix('+').unwrap_or(rest), "+"),
            None => text.rsplit_once('+').unwrap_or(("", text)),
        };
        let mut modifiers = Mod::NONE;
        for word in held.split('+').map(str::trim).filter(|w| !w.is_empty()) {
            modifiers |= match word.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => Mod::CONTROL,
                "alt" | "option" => Mod::ALT,
                "shift" => Mod::SHIFT,
                "super" | "cmd" | "command" | "win" | "meta" => {
                    return Err(format!(
                        "The desktop and the terminal keep {word} to themselves"
                    ));
                }
                _ => return Err(format!("There is no modifier {word:?}")),
            };
        }
        let mut chars = name.chars();
        let single = chars.next().filter(|_| chars.next().is_none());
        let function = name
            .strip_prefix(['F', 'f'])
            .and_then(|n| n.parse().ok())
            .filter(|n| (1..=24).contains(n));
        let listed = NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        let mut code = match (listed, single, function) {
            (Some((_, code)), ..) => *code,
            (_, Some(c), _) => Key::Char(c),
            (_, _, Some(n)) => Key::F(n),
            _ => return Err(format!("There is no key {name:?}")),
        };
        if let Key::Char(c) = code {
            let shift = modifiers.contains(Mod::SHIFT);
            if shift && modifiers.contains(Mod::CONTROL) {
                return Err(format!(
                    "Terminals use Ctrl+Shift+{} themselves or send it as Ctrl+{0}",
                    c.to_uppercase()
                ));
            }
            if shift && !c.is_alphabetic() {
                return Err("Write the character that Shift gives, such as ?".into());
            }
            // Beside a modifier the letter is written large, as on the key.
            if shift {
                code = Key::Char(c.to_uppercase().next().unwrap_or(c));
            } else if !modifiers.is_empty() {
                code = Key::Char(c.to_lowercase().next().unwrap_or(c));
            }
            modifiers -= Mod::SHIFT;
        }
        Ok(alt_key(code, modifiers))
    }
}

impl fmt::Display for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = |m| self.modifiers.contains(m);
        let large = matches!(self.code, Key::Char(c) if c.is_uppercase());
        for (on, name) in [
            (held(Mod::CONTROL), "Ctrl+"),
            (held(Mod::ALT), "Alt+"),
            (
                held(Mod::SHIFT) || self.code == Key::BackTab || held(Mod::ALT) && large,
                "Shift+",
            ),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        match self.code {
            Key::BackTab => f.write_str("Tab"),
            Key::F(n) => write!(f, "F{n}"),
            code => match (NAMES.iter().find(|(_, k)| *k == code), code) {
                (Some(("Plus", _)), _) => f.write_str("+"),
                (Some((name, _)), _) => f.write_str(name),
                (None, Key::Char(c)) if !self.modifiers.is_empty() => {
                    write!(f, "{}", c.to_uppercase())
                }
                (None, Key::Char(c)) => write!(f, "{c}"),
                (None, code) => write!(f, "{code}"),
            },
        }
    }
}
