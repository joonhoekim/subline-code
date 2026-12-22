//! Window-local previews. Only Apply writes the defaults for future windows.
use crate::{
    Action, App, clean, config_dir, keys,
    overlay::{Flow, Overlay},
    setting,
    state_file::{Directory, StateFile},
    theme,
    ui::{self, Layout},
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::Frame;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};
use subline_terminal_proto::activity::{MotionStyle, State, TextEffect};

mod declared;

pub use declared::{DECLARED, Kind, Setting};

const FILE: StateFile = StateFile {
    name: "settings.json",
    label: "Settings",
    limit: 1024 * 1024,
};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalColors {
    #[default]
    Workspace,
    Original,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub theme: Theme,
    pub terminal_colors: TerminalColors,
    pub terminal_theme: Theme,
    pub shortcuts: bool,
    pub tree_guides: bool,
    pub usage: bool,
    pub motion: bool,
    pub activity_style: MotionStyle,
    pub text_effect: TextEffect,
    pub waiting_effect: TextEffect,
    /// Settings the areas declare, stored under their own keys.
    #[serde(skip)]
    pub declared: declared::Choices,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: Theme::Auto,
            terminal_colors: TerminalColors::Workspace,
            terminal_theme: Theme::Default,
            shortcuts: false,
            tree_guides: true,
            usage: true,
            motion: true,
            activity_style: MotionStyle::default(),
            text_effect: TextEffect::Highlight,
            waiting_effect: TextEffect::Breathe,
            declared: Default::default(),
        }
    }
}

impl Preferences {
    pub fn load() -> Result<Self, String> {
        setting(FILE.name)?.map_or(Ok(Self::default()), |text| Self::parse(&text))
    }

    fn parse(text: &str) -> Result<Self, String> {
        Self::from_json(text).map_err(|e| format!("slc/{} · {e}", FILE.name))
    }

    fn save(self, dir: &Path, original: Self) -> Result<(), String> {
        let failed = |e: std::io::Error| format!("Cannot save settings · {e}");
        let dir = Directory::config(dir)
            .and_then(Directory::lock)
            .map_err(failed)?;
        let on_disk = match fs::read_to_string(dir.path().join(FILE.name)) {
            Ok(text) => Self::parse(&text)?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => return Err(format!("Cannot read settings · {err}")),
        };
        if on_disk != original && on_disk != self {
            return Err("Settings changed in another window. Reopen slc to reload.".into());
        }
        let text = self.to_json().map_err(|e| failed(e.into()))?;
        FILE.write(&dir, text.as_bytes()).map_err(failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Theme,
    TerminalColors,
    TerminalTheme,
    Shortcuts,
    Guides,
    Usage,
    Motion,
    ActivityStyle,
    TextEffect,
    WaitingEffect,
    Declared(&'static Setting),
}

impl Field {
    const GENERAL: [Self; 10] = [
        Self::Theme,
        Self::TerminalColors,
        Self::TerminalTheme,
        Self::Shortcuts,
        Self::Guides,
        Self::Usage,
        Self::Motion,
        Self::ActivityStyle,
        Self::TextEffect,
        Self::WaitingEffect,
    ];

    pub fn last() -> Self {
        DECLARED
            .last()
            .map_or(Self::WaitingEffect, |s| Self::Declared(s))
    }

    pub fn visible(p: &Preferences) -> impl Iterator<Item = Self> {
        let custom = p.terminal_colors == TerminalColors::Custom;
        Self::GENERAL
            .into_iter()
            .chain(DECLARED.iter().map(|s| Self::Declared(s)))
            .filter(move |f| *f != Self::TerminalTheme || custom)
    }

    pub fn effect_state(self) -> Option<State> {
        match self {
            Self::TextEffect => Some(State::Working),
            Self::WaitingEffect => Some(State::Waiting),
            _ => None,
        }
    }

    pub fn options(self) -> &'static [&'static str] {
        match self {
            Self::Theme | Self::TerminalTheme => &[
                "Auto", "SLT", "Dark", "ANSI", "Midnight", "Glacier", "Ember", "Paper", "Orchid",
                "Sage",
            ],
            Self::TerminalColors => &["Follow workspace", "Original", "Custom"],
            Self::ActivityStyle | Self::TextEffect | Self::WaitingEffect => &["‹", "›"],
            Self::Declared(s) => s.options(),
            Self::Motion => &["Off", "On"],
            _ => &["Hide", "Show"],
        }
    }

    pub fn selected(self, p: &Preferences) -> usize {
        match self {
            Self::Theme => p.theme as usize,
            Self::TerminalColors => p.terminal_colors as usize,
            Self::TerminalTheme => p.terminal_theme as usize,
            Self::Shortcuts => p.shortcuts as usize,
            Self::Guides => p.tree_guides as usize,
            Self::Usage => p.usage as usize,
            Self::Motion => p.motion as usize,
            Self::ActivityStyle => p.activity_style as usize,
            Self::TextEffect => p.text_effect as usize,
            Self::WaitingEffect => p.waiting_effect as usize,
            Self::Declared(s) => p.choice(s),
        }
    }

    fn set(self, p: &mut Preferences, index: usize) {
        let cycle = |len: usize| (self.selected(p) + if index == 0 { len - 1 } else { 1 }) % len;
        match self {
            Self::Theme => p.theme = Theme::ALL[index],
            Self::TerminalColors => {
                p.terminal_colors = [
                    TerminalColors::Workspace,
                    TerminalColors::Original,
                    TerminalColors::Custom,
                ][index]
            }
            Self::TerminalTheme => p.terminal_theme = Theme::ALL[index],
            Self::Shortcuts => p.shortcuts = index != 0,
            Self::Guides => p.tree_guides = index != 0,
            Self::Usage => p.usage = index != 0,
            Self::Motion => p.motion = index != 0,
            Self::ActivityStyle => {
                p.activity_style = MotionStyle::ALL[cycle(MotionStyle::ALL.len())]
            }
            Self::TextEffect => p.text_effect = TextEffect::ALL[cycle(TextEffect::ALL.len())],
            Self::WaitingEffect => p.waiting_effect = TextEffect::ALL[cycle(TextEffect::ALL.len())],
            Self::Declared(s) => p.choose(s, index),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Choose(Field, usize),
    Themes,
    TerminalThemes,
    Jump(Field),
    Styles,
    Style(MotionStyle),
    Effects(Field),
    Effect(TextEffect),
    Back,
    Defaults,
    Setup,
    /// Open the page of keys. It comes back here.
    Keys,
    Cancel,
    Apply,
}

pub struct Dialog {
    original: Preferences,
    palette: theme::Palettes,
    pub focus: Field,
    pub scrolled: bool,
    pub error: Option<String>,
    pub picker: Option<ThemePicker>,
    pub styles: Option<usize>,
    pub keys: Option<keys::Page>,
}

impl Dialog {
    fn focus(&mut self, field: Field) {
        self.focus = field;
        if field == Field::Theme {
            self.scrolled = false;
        } else if field == Field::last() {
            self.scrolled = true;
        }
    }
}

pub struct ThemePicker {
    pub index: usize,
    pub field: Field,
    pub previews: Vec<Result<theme::Palettes, String>>,
    before: theme::Palettes,
    previous_terminal: Theme,
}

fn navigate_grid(key: Key, index: usize, count: usize) -> Option<usize> {
    let step = match key {
        Key::Up => count - 2,
        Key::Down => 2,
        Key::Left | Key::BackTab => count - 1,
        Key::Right | Key::Tab => 1,
        _ => return None,
    };
    Some((index + step) % count)
}

impl ThemePicker {
    fn navigate(&mut self, key: Key, prefs: &mut Preferences) -> Option<Control> {
        let count = self.previews.len();
        match key {
            Key::Esc => return Some(Control::Back),
            Key::Enter | Key::Char(' ') => return Some(Control::Choose(self.field, self.index)),
            _ => self.index = navigate_grid(key, self.index, count)?,
        }
        if let Ok(sample) = self.previews[self.index] {
            if self.field == Field::TerminalTheme {
                prefs.terminal_theme = Theme::ALL[self.index];
            } else {
                theme::restore(sample);
            }
        }
        None
    }
}

impl Layout {
    /// Where the More button of the page leads, or the last setting.
    fn next_settings(&self) -> Field {
        self.targets
            .iter()
            .find_map(|&(_, action)| match action {
                Action::Preference(Control::Jump(field)) if field != Field::Theme => Some(field),
                _ => None,
            })
            .unwrap_or_else(Field::last)
    }
}

impl App {
    pub fn show_keys(&self) -> bool {
        self.preferences.shortcuts && !self.attached
    }

    pub fn open_settings(&mut self) {
        self.drag = None;
        self.overlay.open(Dialog {
            original: self.preferences,
            palette: theme::snapshot(),
            focus: Field::Theme,
            scrolled: false,
            error: None,
            picker: None,
            styles: None,
            keys: None,
        });
    }
}

impl Dialog {
    fn handle(&mut self, app: &mut App, event: Event) -> Flow {
        use Control::*;
        let field = self.focus;
        let control = match event {
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                let Some(Action::Preference(c)) = app.layout.hit((m.column, m.row).into()) else {
                    return Flow::Stay;
                };
                c
            }
            Event::Mouse(m)
                if self.picker.is_none()
                    && self.styles.is_none()
                    && app.layout.screen.height
                        < Field::visible(&app.preferences).count() as u16 + 2 =>
            {
                match m.kind {
                    MouseEventKind::ScrollUp => Jump(Field::Theme),
                    MouseEventKind::ScrollDown => Jump(app.layout.next_settings()),
                    _ => return Flow::Stay,
                }
            }
            Event::Key(k) if let Some(picker) = &mut self.picker => {
                let Some(action) = picker.navigate(k.code, &mut app.preferences) else {
                    return Flow::Stay;
                };
                action
            }
            Event::Key(k)
                if let Some(index) = self.styles
                    && field.effect_state().is_some() =>
            {
                match k.code {
                    Key::Esc => Back,
                    Key::Enter | Key::Char(' ') => Effect(TextEffect::ALL[index]),
                    key => {
                        let len = TextEffect::ALL.len();
                        let step = match key {
                            Key::Up | Key::Left | Key::BackTab => len - 1,
                            Key::Down | Key::Right | Key::Tab => 1,
                            _ => return Flow::Stay,
                        };
                        self.styles = Some((index + step) % len);
                        return Flow::Stay;
                    }
                }
            }
            Event::Key(k) if let Some(index) = self.styles => match k.code {
                Key::Esc => Back,
                Key::Enter | Key::Char(' ') => Style(MotionStyle::ALL[index]),
                _ => {
                    if let Some(i) = navigate_grid(k.code, index, MotionStyle::ALL.len()) {
                        self.styles = Some(i);
                    }
                    return Flow::Stay;
                }
            },
            Event::Key(k) => match k.code {
                Key::Char(' ') if field == Field::ActivityStyle => Styles,
                Key::Char(' ') if field.effect_state().is_some() => Effects(field),
                Key::Char(' ') if field == Field::Theme => Themes,
                Key::Char(' ') if field == Field::TerminalTheme => TerminalThemes,
                Key::Home | Key::PageUp => Jump(Field::Theme),
                Key::PageDown => Jump(app.layout.next_settings()),
                Key::End => Jump(Field::last()),
                Key::Esc => Cancel,
                Key::Enter => Apply,
                _ if keys::settings::DEFAULTS.pressed(&k) => Defaults,
                _ if keys::settings::KEYS.pressed(&k) => Keys,
                _ if keys::settings::SETUP.pressed(&k) => Setup,
                Key::Up | Key::Down | Key::Tab | Key::BackTab => {
                    let fields: Vec<_> = Field::visible(&app.preferences).collect();
                    let len = fields.len();
                    let step = if matches!(k.code, Key::Up | Key::BackTab) {
                        len - 1
                    } else {
                        1
                    };
                    let index = fields.iter().position(|&f| f == field).unwrap_or_default();
                    self.focus(fields[(index + step) % len]);
                    return Flow::Stay;
                }
                Key::Left | Key::Right | Key::Char(' ') => {
                    if field == Field::ActivityStyle || field.effect_state().is_some() {
                        Choose(field, usize::from(k.code != Key::Left))
                    } else {
                        let len = field.options().len();
                        let step = if k.code == Key::Left { len - 1 } else { 1 };
                        Choose(field, (field.selected(&app.preferences) + step) % len)
                    }
                }
                _ => return Flow::Stay,
            },
            _ => return Flow::Stay,
        };
        let mut next = app.preferences;
        match control {
            Jump(field) => {
                self.focus(field);
                return Flow::Stay;
            }
            Effects(field) => {
                self.focus(field);
                self.styles = Some(field.selected(&next));
                return Flow::Stay;
            }
            Effect(effect) => {
                match field {
                    Field::TextEffect => next.text_effect = effect,
                    Field::WaitingEffect => next.waiting_effect = effect,
                    _ => return Flow::Stay,
                }
                self.styles = None;
            }
            Styles => {
                self.focus(Field::ActivityStyle);
                self.styles = Some(self.focus.selected(&next));
                return Flow::Stay;
            }
            Style(style) => {
                next.activity_style = style;
                self.styles = None;
            }
            Themes | TerminalThemes => {
                self.focus(if control == TerminalThemes {
                    Field::TerminalTheme
                } else {
                    Field::Theme
                });
                self.error = None;
                self.picker = Some(ThemePicker {
                    index: self.focus.selected(&next),
                    field: self.focus,
                    previous_terminal: next.terminal_theme,
                    before: theme::snapshot(),
                    previews: theme::previews(Theme::ALL.into_iter().map(Theme::preset)),
                });
                return Flow::Stay;
            }
            Back => {
                self.styles = None;
                if let Some(picker) = self.picker.take() {
                    theme::restore(picker.before);
                    app.preferences.terminal_theme = picker.previous_terminal;
                }
                return Flow::Stay;
            }
            Keys => {
                self.keys = Some(keys::Page::new());
                return Flow::Stay;
            }
            Cancel => {
                self.dismissed(app);
                return Flow::Close;
            }
            Setup => {
                self.dismissed(app);
                return Flow::then(|app| {
                    app.overlay.open(crate::doctor::page::Page::open());
                    Ok(true)
                });
            }
            Apply => {
                let saved = config_dir()
                    .ok_or_else(|| "No settings directory".to_owned())
                    .and_then(|dir| next.save(&dir, self.original));
                match saved {
                    Ok(()) => return Flow::Close,
                    Err(e) => self.error = Some(clean(&e)),
                }
                return Flow::Stay;
            }
            Defaults => {
                next = Preferences::default();
                if self.focus == Field::TerminalTheme {
                    self.focus(Field::TerminalColors);
                }
            }
            Choose(field, index) => {
                if let Some(picker) = self.picker.take() {
                    theme::restore(picker.before);
                }
                self.focus(field);
                field.set(&mut next, index);
            }
        }
        self.error = None;
        if next.theme != app.preferences.theme {
            if next.theme == self.original.theme {
                theme::restore(self.palette);
            } else if let Err(e) = theme::init(next.theme.preset()) {
                self.error = Some(clean(&e));
                return Flow::Stay;
            }
        }
        app.preferences = next;
        Flow::Stay
    }
}

impl Overlay for Dialog {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        match &self.keys {
            Some(page) => page.paint(f, layout),
            None => ui::settings::draw(f, layout, app, self),
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let screen = app.layout.screen;
        // Too small to draw the page. Only leaving it makes sense.
        if (screen.width < 44 || screen.height < 10)
            && !matches!(&event, Event::Key(k) if k.code == Key::Esc)
        {
            return Ok(Flow::Stay);
        }
        if let Some(page) = &mut self.keys {
            if page.handle(&app.layout, &event) {
                self.keys = None;
            }
            return Ok(Flow::Stay);
        }
        Ok(self.handle(app, event))
    }

    fn resized(&mut self, app: &mut App) -> Flow {
        // The old positions no longer match the page.
        app.layout = Layout::default();
        Flow::Stay
    }

    fn dismissed(&mut self, app: &mut App) {
        app.preferences = self.original;
        theme::restore(self.palette);
    }
}

#[cfg(test)]
mod window_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_preferences_round_trip_without_overwriting_external_edits() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("slc");
        let path = dir.join(FILE.name);
        let initial = Preferences::default();
        let mut prefs = Preferences {
            theme: Theme::Terminal,
            terminal_colors: TerminalColors::Custom,
            terminal_theme: Theme::Glacier,
            shortcuts: true,
            motion: false,
            activity_style: MotionStyle::ALL[1],
            text_effect: TextEffect::Aurora,
            waiting_effect: TextEffect::Off,
            ..initial
        };
        prefs.choose(&crate::files::WRAP, 1);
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

    #[test]
    fn old_settings_keep_their_values_and_enable_motion() {
        let prefs = Preferences::parse(r#"{"theme":"sage","usage":false}"#).unwrap();
        assert_eq!(prefs.theme, Theme::Sage);
        assert_eq!(prefs.terminal_colors, TerminalColors::Workspace);
        assert_eq!(prefs.terminal_theme, Theme::Default);
        assert!(!prefs.usage);
        assert!(prefs.motion);
        assert_eq!(prefs.activity_style, MotionStyle::default());
        assert_eq!(prefs.text_effect, TextEffect::Highlight);
        assert_eq!(prefs.waiting_effect, TextEffect::Breathe);
    }
}
