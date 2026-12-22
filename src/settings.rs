//! Window-local previews. Only Apply writes the defaults for future windows.
use crate::{Action, App, clean, config_dir, setting, theme};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

const FILE: &str = "settings.json";

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Auto,
    Slt,
    Default,
    Terminal,
    Midnight,
    Glacier,
    Ember,
    Paper,
    Orchid,
    Sage,
}

impl Theme {
    pub const ALL: [Self; 10] = [
        Self::Auto,
        Self::Slt,
        Self::Default,
        Self::Terminal,
        Self::Midnight,
        Self::Glacier,
        Self::Ember,
        Self::Paper,
        Self::Orchid,
        Self::Sage,
    ];

    pub fn name(self) -> &'static str {
        Field::Theme.options()[self as usize]
    }

    pub fn preset(self) -> Option<&'static str> {
        match self {
            Self::Auto => None,
            Self::Slt => Some("slt"),
            Self::Default => Some("default"),
            Self::Terminal => Some("terminal"),
            Self::Midnight => Some("midnight"),
            Self::Glacier => Some("glacier"),
            Self::Ember => Some("ember"),
            Self::Paper => Some("paper"),
            Self::Orchid => Some("orchid"),
            Self::Sage => Some("sage"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub theme: Theme,
    pub shortcuts: bool,
    pub tree_guides: bool,
    pub usage: bool,
    pub wrap_files: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::Auto,
            shortcuts: false,
            tree_guides: true,
            usage: true,
            wrap_files: false,
        }
    }
}

impl Preferences {
    pub fn load() -> Result<Self, String> {
        setting(FILE)?.map_or(Ok(Self::default()), |text| Self::parse(&text))
    }

    fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("slc/{FILE} · {e}"))
    }

    fn save(self, dir: &Path, original: Self) -> Result<(), String> {
        let path = dir.join(FILE);
        let write = || -> std::io::Result<()> {
            fs::create_dir_all(dir)?;
            let mut temp = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer_pretty(&mut temp, &self)?;
            writeln!(temp)?;
            temp.persist(&path)?;
            Ok(())
        };
        let on_disk = match fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => return Err(format!("Cannot read settings · {err}")),
        };
        if on_disk != original && on_disk != self {
            return Err("Settings changed in another window. Reopen slc to reload.".into());
        }
        write().map_err(|e| format!("Cannot save settings · {e}"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Theme,
    Shortcuts,
    Guides,
    Usage,
    Wrap,
}

impl Field {
    pub const ALL: [Self; 5] = [
        Self::Theme,
        Self::Shortcuts,
        Self::Guides,
        Self::Usage,
        Self::Wrap,
    ];

    pub fn options(self) -> &'static [&'static str] {
        match self {
            Self::Theme => &[
                "Auto", "SLT", "Dark", "ANSI", "Midnight", "Glacier", "Ember", "Paper", "Orchid",
                "Sage",
            ],
            Self::Wrap => &["Off", "On"],
            _ => &["Hide", "Show"],
        }
    }

    pub fn selected(self, p: &Preferences) -> usize {
        match self {
            Self::Theme => p.theme as usize,
            Self::Shortcuts => p.shortcuts as usize,
            Self::Guides => p.tree_guides as usize,
            Self::Usage => p.usage as usize,
            Self::Wrap => p.wrap_files as usize,
        }
    }

    fn set(self, p: &mut Preferences, index: usize) {
        match self {
            Self::Theme => p.theme = Theme::ALL[index],
            Self::Shortcuts => p.shortcuts = index != 0,
            Self::Guides => p.tree_guides = index != 0,
            Self::Usage => p.usage = index != 0,
            Self::Wrap => p.wrap_files = index != 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Choose(Field, usize),
    Themes,
    Back,
    Defaults,
    Cancel,
    Apply,
}

pub struct Dialog {
    original: Preferences,
    palette: theme::Palettes,
    pub focus: Field,
    pub error: Option<String>,
    pub picker: Option<ThemePicker>,
}

pub struct ThemePicker {
    pub index: usize,
    pub previews: Vec<Result<theme::Palettes, String>>,
    before: theme::Palettes,
}

impl ThemePicker {
    fn navigate(&mut self, key: Key) -> Option<Control> {
        let count = self.previews.len();
        let step = match key {
            Key::Esc => return Some(Control::Back),
            Key::Enter | Key::Char(' ') => return Some(Control::Choose(Field::Theme, self.index)),
            Key::Up => count - 2,
            Key::Down => 2,
            Key::Left | Key::BackTab => count - 1,
            Key::Right | Key::Tab => 1,
            _ => return None,
        };
        self.index = (self.index + step) % count;
        if let Ok(sample) = self.previews[self.index] {
            theme::restore(sample);
        }
        None
    }
}

impl App {
    pub fn show_keys(&self) -> bool {
        self.preferences.shortcuts && !self.attached
    }

    pub fn open_settings(&mut self) {
        self.drag = None;
        self.settings = Some(Dialog {
            original: self.preferences,
            palette: theme::snapshot(),
            focus: Field::Theme,
            error: None,
            picker: None,
        });
    }

    pub fn cancel_settings(&mut self) {
        if let Some(dialog) = self.settings.take() {
            self.preferences = dialog.original;
            theme::restore(dialog.palette);
        }
    }

    pub fn settings_event(&mut self, event: Event) {
        use Control::*;
        let Some(dialog) = self.settings.as_mut() else {
            return;
        };
        let field = dialog.focus;
        let control = match event {
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                let Some(Action::Preference(c)) = self.layout.hit((m.column, m.row).into()) else {
                    return;
                };
                c
            }
            Event::Key(k) if let Some(picker) = &mut dialog.picker => {
                let Some(action) = picker.navigate(k.code) else {
                    return;
                };
                action
            }
            Event::Key(k) => match k.code {
                Key::Char(' ') if field == Field::Theme => Themes,
                Key::Esc => Cancel,
                Key::Enter => Apply,
                Key::Char('r') => Defaults,
                Key::Up | Key::Down | Key::Tab | Key::BackTab => {
                    let len = Field::ALL.len();
                    let step = if matches!(k.code, Key::Up | Key::BackTab) {
                        len - 1
                    } else {
                        1
                    };
                    dialog.focus = Field::ALL[(field as usize + step) % len];
                    return;
                }
                Key::Left | Key::Right | Key::Char(' ') => {
                    let len = field.options().len();
                    let step = if k.code == Key::Left { len - 1 } else { 1 };
                    Choose(field, (field.selected(&self.preferences) + step) % len)
                }
                _ => return,
            },
            _ => return,
        };
        let mut next = self.preferences;
        match control {
            Themes => {
                dialog.focus = Field::Theme;
                dialog.error = None;
                dialog.picker = Some(ThemePicker {
                    index: next.theme as usize,
                    before: theme::snapshot(),
                    previews: theme::previews(Theme::ALL.into_iter().map(Theme::preset)),
                });
                return;
            }
            Back => {
                if let Some(picker) = dialog.picker.take() {
                    theme::restore(picker.before);
                }
                return;
            }
            Cancel => return self.cancel_settings(),
            Apply => {
                let saved = config_dir()
                    .ok_or_else(|| "No settings directory".to_owned())
                    .and_then(|dir| next.save(&dir, dialog.original));
                match saved {
                    Ok(()) => self.settings = None,
                    Err(e) => dialog.error = Some(clean(&e)),
                }
                return;
            }
            Defaults => next = Preferences::default(),
            Choose(field, index) => {
                if let Some(picker) = dialog.picker.take() {
                    theme::restore(picker.before);
                }
                dialog.focus = field;
                field.set(&mut next, index);
            }
        }
        dialog.error = None;
        if next.theme != self.preferences.theme {
            if next.theme == dialog.original.theme {
                theme::restore(dialog.palette);
            } else if let Err(e) = theme::init(next.theme.preset()) {
                dialog.error = Some(clean(&e));
                return;
            }
        }
        self.preferences = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_preferences_round_trip_without_overwriting_external_edits() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("slc");
        let path = dir.join(FILE);
        let initial = Preferences::default();
        let prefs = Preferences {
            theme: Theme::Terminal,
            shortcuts: true,
            wrap_files: true,
            ..initial
        };
        prefs.save(&dir, initial).unwrap();
        let read = || fs::read_to_string(&path).unwrap();
        assert_eq!(Preferences::parse(&read()).unwrap(), prefs);
        assert!(initial.save(&dir, initial).is_err());
        assert_eq!(Preferences::parse(&read()).unwrap(), prefs);
        fs::write(&path, "invalid").unwrap();
        assert!(initial.save(&dir, prefs).is_err());
        assert_eq!(read(), "invalid");
        assert_eq!(Preferences::parse("{}").unwrap(), initial);
    }
}
