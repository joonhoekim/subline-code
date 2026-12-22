//! The page behind "Options" in the dialog for a new session: how the chosen
//! agent starts, and whether that is for this time or stays a default.
use crate::{
    Action,
    agents::{
        catalog::Agent,
        options::{self, Model, NAMES, Options, SKIP},
    },
    project_settings::{Place, Settings, Stores},
    sessions::clean,
    theme,
    tree::fit,
    ui::{Layout, cut, paint, row, strip},
    widgets::{Edit, Refused, TextField},
};
use crossterm::event::{KeyCode as Key, KeyEvent, KeyModifiers as Mod};
use ratatui::{Frame, layout::Rect, style::Stylize, text::Line};
use std::{collections::BTreeMap, path::Path, sync::mpsc, thread};
use subline_terminal_proto::program;

const LABELS: [&str; 6] = [
    "Model",
    "Effort",
    "Permissions",
    "Arguments",
    "Variables",
    "Keep for",
];
const MODEL: usize = 0;
const EFFORT: usize = 1;
const PERMISSIONS: usize = 2;
const VARIABLES: usize = 4;
const KEEP: usize = 5;
/// Values to click follow the rows among the positions of `Action::Choice`.
pub const VALUES: usize = 100;
const KEEPS: [(&str, Option<Place>); 3] = [
    ("This time only", None),
    ("This project", Some(Place::Private)),
    ("Every project", Some(Place::Everywhere)),
];

#[derive(Debug, PartialEq)]
pub enum Reply {
    Stay,
    Back,
    /// Start with these, and keep them in the place if there is one.
    Done(Options, Option<Place>),
}

pub struct Page {
    pub agent: Agent,
    before: Options,
    fields: [TextField; 5],
    sources: Vec<Option<Place>>,
    keep: usize,
    selected: usize,
    /// What the user typed, which the offered values have to contain.
    filter: String,
    models: Vec<Model>,
    asking: Option<mpsc::Receiver<Result<Vec<Model>, String>>>,
    note: Option<String>,
}

fn variables(options: &Options) -> String {
    let words = options.env.iter().map(|(k, v)| format!("{k}={v}"));
    program::line(&words.collect::<Vec<_>>())
}

fn read_variables(text: &str) -> Result<BTreeMap<String, String>, String> {
    let words = program::words(text);
    let pairs = words.iter().map(|word| {
        let (name, value) = word
            .split_once('=')
            .ok_or_else(|| format!("Write a variable as NAME=value, not {word}"))?;
        crate::project_settings::variable(name, value)?;
        Ok((name.to_owned(), value.to_owned()))
    });
    pairs.collect()
}

impl Page {
    /// Asks the program for its models on a thread.
    pub fn open(agent: Agent, options: Options, settings: Option<&Settings>) -> Self {
        let mut page = Self::with(agent, options, settings);
        if options::lists_models(&page.agent) {
            let (tx, rx) = mpsc::channel();
            let agent = page.agent.clone();
            thread::spawn(move || {
                if let Some(result) = options::models(&agent) {
                    let _ = tx.send(result);
                }
            });
            page.asking = Some(rx);
        }
        page
    }

    pub fn with(agent: Agent, options: Options, settings: Option<&Settings>) -> Self {
        let text = |name: &str| options.text(name).unwrap_or_default();
        let source = |name| settings.and_then(|s| s.agent_source(&agent.id, name));
        let mut fields = NAMES.map(|name| text(name).into()).to_vec();
        fields.push(variables(&options).into());
        Self {
            sources: NAMES.map(source).to_vec(),
            fields: fields.try_into().expect("one for each option"),
            before: options,
            agent,
            keep: 0,
            selected: 0,
            filter: String::new(),
            models: vec![],
            asking: None,
            note: None,
        }
    }

    /// Whether something arrived.
    pub fn poll(&mut self) -> bool {
        let Some(asking) = &self.asking else {
            return false;
        };
        match asking.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return false,
            Ok(Ok(models)) => self.models = models,
            Ok(Err(e)) => self.note = Some(format!("{e}. Type the model's name")),
            Err(_) => {}
        }
        self.asking = None;
        true
    }

    fn takes(&self, i: usize) -> bool {
        let name = NAMES.get(i);
        name.is_none_or(|name| options::abilities(&self.agent).takes(name))
    }

    /// The values to offer for the selected row. The empty one is the agent's
    /// own default.
    fn values(&self) -> Vec<String> {
        let abilities = options::abilities(&self.agent);
        let all: Vec<String> = match self.selected {
            _ if !self.takes(self.selected) => return vec![],
            MODEL => self.models.iter().map(|m| m.name.clone()).collect(),
            EFFORT => {
                let model = self.models.iter().find(|m| self.fields[MODEL] == *m.name);
                match model {
                    Some(model) if !model.efforts.is_empty() => model.efforts.clone(),
                    _ => abilities.efforts.iter().map(|e| (*e).into()).collect(),
                }
            }
            PERMISSIONS => abilities.modes.iter().map(|m| m.id.into()).collect(),
            _ => return vec![],
        };
        let filter = self.filter.to_lowercase();
        let found = all
            .into_iter()
            .filter(|v| v.to_lowercase().contains(&filter));
        let empty = filter.is_empty().then(String::new);
        empty.into_iter().chain(found).collect()
    }

    fn label(&self, value: &str) -> String {
        if value.is_empty() {
            return "The agent's default".into();
        }
        if self.selected == PERMISSIONS {
            return self.permission(value);
        }
        value.to_owned()
    }

    fn permission(&self, id: &str) -> String {
        let mode = options::abilities(&self.agent).mode(id);
        mode.map_or(id, |m| m.label()).to_owned()
    }

    fn step(&mut self, delta: isize) {
        self.note = None;
        if self.selected == KEEP {
            let count = KEEPS.len() as isize;
            self.keep = (self.keep as isize + delta).rem_euclid(count) as usize;
            return;
        }
        let values = self.values();
        if values.is_empty() {
            return;
        }
        let now = values
            .iter()
            .position(|v| self.fields[self.selected] == **v);
        let next = match now {
            Some(i) => (i as isize + delta).rem_euclid(values.len() as isize) as usize,
            None if delta > 0 => 0,
            None => values.len() - 1,
        };
        self.fields[self.selected] = values[next].clone().into();
    }

    fn select(&mut self, i: usize) {
        self.selected = i.min(KEEP);
        self.filter.clear();
        self.note = None;
    }

    pub fn click(&mut self, i: usize) {
        if let Some(value) = i.checked_sub(VALUES) {
            if let Some(value) = self.values().get(value) {
                self.fields[self.selected] = value.clone().into();
                self.note = None;
            }
        } else if i == KEEP && self.selected == KEEP {
            self.step(1);
        } else {
            self.select(i);
        }
    }

    /// What the page says now.
    fn options(&self) -> Result<Options, String> {
        let mut options = self.before.clone();
        for (i, name) in NAMES.into_iter().enumerate() {
            let text = self.fields[i].trim();
            if self.before.text(name).unwrap_or_default() == text {
                continue;
            }
            let words = match name {
                "args" => program::words(text),
                _ => vec![text.to_owned()],
            };
            options.set(name, Some(words))?;
        }
        options.env = read_variables(&self.fields[VARIABLES])?;
        options.check(&self.agent)?;
        Ok(options)
    }

    pub fn submit(&mut self) -> Reply {
        match self.options() {
            Ok(options) => Reply::Done(options, KEEPS[self.keep].1),
            Err(e) => {
                self.note = Some(e);
                Reply::Stay
            }
        }
    }

    pub fn insert(&mut self, text: &str) {
        if self.selected == KEEP || self.selected == PERMISSIONS {
            return;
        }
        if !self.takes(self.selected) {
            return self.refuse();
        }
        let result = self.fields[self.selected].insert(text.trim_end_matches(['\r', '\n']));
        self.edited(result.map(|()| Edit::Changed));
    }

    fn refuse(&mut self) {
        let what = LABELS[self.selected].to_lowercase();
        let name = &self.agent.name;
        self.note = Some(format!(
            "slc does not know how {name} takes this ({what}). Use Arguments"
        ));
    }

    fn edited(&mut self, result: Result<Edit, Refused>) {
        self.note = match result {
            Ok(Edit::Changed) => {
                self.filter = self.fields[self.selected].trim().to_owned();
                None
            }
            Ok(_) => return,
            Err(Refused::Control) => Some("Use one line of plain text".into()),
            Err(Refused::TooLong) => Some("This is too long".into()),
        };
    }

    pub fn key(&mut self, k: KeyEvent) -> Reply {
        let choice = self.selected == KEEP || self.selected == PERMISSIONS;
        match k.code {
            Key::Esc => return Reply::Back,
            Key::Char('c') if k.modifiers.contains(Mod::CONTROL) => return Reply::Back,
            Key::Enter => return self.submit(),
            Key::Up => self.select(self.selected.checked_sub(1).unwrap_or(KEEP)),
            Key::Down => self.select((self.selected + 1) % LABELS.len()),
            Key::Tab => self.step(1),
            Key::BackTab => self.step(-1),
            Key::Right | Key::Char(' ') if choice => self.step(1),
            Key::Left if choice => self.step(-1),
            _ if choice => {}
            _ if !self.takes(self.selected) => self.refuse(),
            _ => {
                let result = self.fields[self.selected].key(&k);
                self.edited(result);
            }
        }
        Reply::Stay
    }

    fn hint(&self) -> String {
        let offers = !self.values().is_empty();
        match self.selected {
            i if !self.takes(i) => format!("{} has no such option here.", self.agent.name),
            MODEL if self.asking.is_some() => {
                format!("Asking {} for its models…", self.agent.name)
            }
            MODEL if offers => "Type a name, or Tab for the next one below.".into(),
            MODEL => "Type a name as the agent knows it.".into(),
            EFFORT if offers => "Tab for the next level, or type one.".into(),
            PERMISSIONS => "← → or Tab changes it.".into(),
            3 => "Further arguments, quoted as in a shell.".into(),
            VARIABLES => "NAME=value, separated by spaces.".into(),
            KEEP if self.fields[PERMISSIONS] == SKIP && self.keep > 0 => {
                "New sessions will start without permission questions.".into()
            }
            _ => "← → changes how long these stay.".into(),
        }
    }

    pub fn draw(&self, f: &mut Frame, layout: &mut Layout, r: Rect) {
        let p = theme::get();
        let roomy = r.height >= 12;
        let mut y = 0;
        if roomy {
            let title = vec![
                "Options".bold().fg(p.mint),
                "   /   ".fg(p.rule),
                fit(&self.agent.name, r.width.saturating_sub(14)).fg(p.text),
            ];
            row(f, r, 0, Line::from(title));
            y = 2;
        }
        for (i, label) in LABELS.into_iter().enumerate() {
            let line = strip(r, y + i as u16);
            let selected = i == self.selected;
            if selected {
                paint(f, line, p.selected);
            }
            row(
                f,
                line,
                0,
                label.fg(if selected { p.mint } else { p.muted }),
            );
            let area = cut(line, 13, line.width.saturating_sub(13));
            self.value(f, area, i);
            layout.add(line, Action::Choice(i));
        }
        y += LABELS.len() as u16;
        let bar = strip(r, r.height - 1);
        let (note, bad) = match &self.note {
            Some(note) => (clean(note), true),
            None => (self.hint(), false),
        };
        let ink = if bad { p.red } else { p.muted };
        row(f, strip(r, r.height - 2), 0, fit(&note, r.width).fg(ink));
        let room = (r.height - 2).saturating_sub(y + 1);
        if roomy && room > 0 {
            self.offers(f, layout, cut_rows(r, y + 1, room));
        }
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Back", false, Action::Cancel);
        let done = cut(bar, bar.width.saturating_sub(14), 14);
        layout.shortcut(f, done, "Enter", "Use", true, Action::Submit);
    }

    fn value(&self, f: &mut Frame, area: Rect, i: usize) {
        let p = theme::get();
        if i == KEEP {
            row(f, area, 0, format!("‹ {} ›", KEEPS[self.keep].0).fg(p.text));
            return;
        }
        let source = match self.sources.get(i).copied().flatten() {
            Some(Place::Private) => "this project",
            Some(Place::Shared) => ".slc.toml",
            Some(Place::Everywhere) => "every project",
            None => "",
        };
        let changed = NAMES.get(i).is_none_or(|name| {
            self.fields[i] != *self.before.text(name).unwrap_or_default().as_str()
        });
        let source = if changed || area.width < 40 {
            ""
        } else {
            source
        };
        row(f, area, 0, Line::from(source.fg(p.muted)).right_aligned());
        let area = cut(area, 0, area.width.saturating_sub(source.len() as u16 + 1));
        let field = &self.fields[i];
        let focused = i == self.selected && i != PERMISSIONS && self.takes(i);
        if i == PERMISSIONS && !field.is_empty() {
            let ink = if *field == SKIP { p.red } else { p.text };
            row(f, area, 0, fit(&self.permission(field), area.width).fg(ink));
        } else if field.is_empty() {
            let empty = match i {
                3 | VARIABLES => "none",
                _ if !self.takes(i) => "not known for this agent",
                _ => "the agent's default",
            };
            row(f, area, 0, fit(empty, area.width).fg(p.muted));
            if focused {
                field.draw(f, area, true, p.text);
            }
        } else {
            field.draw(f, area, focused, p.text);
        }
    }

    /// The values of the selected row, to read and to click.
    fn offers(&self, f: &mut Frame, layout: &mut Layout, area: Rect) {
        let p = theme::get();
        let values = self.values();
        let now = values
            .iter()
            .position(|v| self.fields[self.selected] == **v);
        let height = usize::from(area.height);
        let first = now
            .map_or(0, |i| (i + 1).saturating_sub(height))
            .min(values.len().saturating_sub(height));
        for (line, (i, value)) in area.rows().zip(values.iter().enumerate().skip(first)) {
            let skips = self.selected == PERMISSIONS && value == SKIP;
            let ink = match (skips, Some(i) == now) {
                (true, _) => p.red,
                (_, true) => p.mint,
                _ => p.text,
            };
            let mark = if Some(i) == now { "› " } else { "  " };
            let text = fit(&clean(&self.label(value)), line.width.saturating_sub(2));
            row(f, line, 0, Line::from(vec![mark.fg(p.mint), text.fg(ink)]));
            layout.add(line, Action::Choice(VALUES + i));
        }
    }
}

fn cut_rows(r: Rect, y: u16, height: u16) -> Rect {
    Rect {
        y: r.y + y,
        height,
        ..r
    }
}

/// Keep what changed from `before` as a default. Returns the settings as they
/// are now, and a note when another file still decides something else.
pub fn keep(
    stores: &Stores,
    project: &Path,
    agent: &str,
    place: Place,
    before: &Options,
    now: &Options,
) -> Result<(Settings, Option<String>), String> {
    stores.change_agent(project, place, agent, |kept| {
        for name in NAMES {
            let value = now.text(name);
            if value == before.text(name) {
                continue;
            }
            // Nothing lies below the defaults for every project.
            let drop = place == Place::Everywhere && value.as_deref() == Some("");
            let words = match name {
                "args" => now.args.clone(),
                _ => value.map(|v| vec![v]),
            };
            kept.set(name, words.filter(|_| !drop))?;
        }
        for name in before.env.keys().filter(|n| !now.env.contains_key(*n)) {
            kept.env.remove(name);
        }
        for (name, value) in &now.env {
            if before.env.get(name) != Some(value) {
                kept.env.insert(name.clone(), value.clone());
            }
        }
        Ok(())
    })?;
    let settings = stores.load(project);
    let result = settings.agent(agent);
    let text = |options: &Options, name: &str| options.text(name).unwrap_or_default();
    let mut other: Vec<_> = NAMES
        .into_iter()
        .filter(|name| text(&result, name) != text(now, name))
        .collect();
    if result.env != now.env {
        other.push("variables");
    }
    let note = (!other.is_empty()).then(|| {
        let names = other.join(", ");
        format!("Kept, but another file also sets {names}. See slc agent defaults {agent}")
    });
    Ok((settings, note))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::agent_named;

    fn page(options: Options) -> Page {
        Page::with(agent_named("claude"), options, None)
    }

    fn press(page: &mut Page, codes: &[Key]) {
        for code in codes {
            assert_eq!(page.key((*code).into()), Reply::Stay);
        }
    }

    fn done(page: &mut Page) -> (Options, Option<Place>) {
        match page.key(Key::Enter.into()) {
            Reply::Done(options, place) => (options, place),
            other => panic!("{other:?} · {:?}", page.note),
        }
    }

    #[test]
    fn every_option_is_set_with_the_keyboard() {
        let mut p = page(Options::default());
        p.insert("opus");
        press(&mut p, &[Key::Down, Key::Tab, Key::Tab, Key::Down]);
        press(&mut p, &[Key::Right, Key::Down]);
        p.insert("--add-dir '/a b'");
        press(&mut p, &[Key::Down]);
        p.insert("A=1 'B=x y'");
        press(&mut p, &[Key::Down, Key::Right]);
        let (options, place) = done(&mut p);
        assert_eq!(options.model.as_deref(), Some("opus"));
        assert_eq!(options.effort.as_deref(), Some("medium"));
        assert_eq!(options.permissions.as_deref(), Some("plan"));
        assert_eq!(options.args.unwrap(), ["--add-dir", "/a b"]);
        assert_eq!(options.env["B"], "x y");
        assert_eq!(place, Some(Place::Private));
    }

    #[test]
    fn typing_narrows_the_programs_models_and_tab_takes_one() {
        let mut p = page(Options::default());
        let model = |name: &str, efforts: &[&str]| Model {
            name: name.into(),
            efforts: efforts.iter().map(|e| (*e).into()).collect(),
        };
        p.models = vec![model("a-big", &[]), model("a-small", &["tiny"])];
        assert_eq!(p.values(), ["", "a-big", "a-small"]);
        p.insert("SMA");
        assert_eq!(p.values(), ["a-small"]);
        press(&mut p, &[Key::Tab, Key::Down]);
        assert_eq!(p.values(), ["", "tiny"], "levels of that model");
        assert_eq!(done(&mut p).0.model.as_deref(), Some("a-small"));
    }

    #[test]
    fn a_mistake_stays_on_the_page_with_its_reason() {
        let mut p = page(Options::default());
        p.select(VARIABLES);
        p.insert("A");
        press(&mut p, &[Key::Enter]);
        assert!(p.note.as_deref().unwrap().contains("NAME=value"));
        let mut p = Page::with(agent_named("aider"), Options::default(), None);
        p.insert("x");
        assert!(p.note.as_deref().unwrap().contains("Use Arguments"));
        assert!(done(&mut p).0.is_empty());
    }

    #[test]
    fn what_changed_becomes_a_default_and_a_nearer_file_is_named() {
        let temp = tempfile::tempdir().unwrap();
        let stores = Stores::at(temp.path());
        let project = temp.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let load = || stores.load(&project).agent("claude");
        let keep = |place, now: &Options| {
            super::keep(&stores, &project, "claude", place, &load(), now).unwrap()
        };
        let mut now = Options {
            model: Some("a".into()),
            env: [("A".into(), "1".into())].into(),
            ..Options::default()
        };
        assert!(keep(Place::Everywhere, &now).1.is_none());
        now.model = Some("b".into());
        assert!(keep(Place::Private, &now).1.is_none());
        assert_eq!(load(), now);
        // The project still has its own model.
        now.model = Some("c".into());
        let note = keep(Place::Everywhere, &now).1.unwrap();
        assert!(note.contains("another file also sets model"), "{note}");
        now.model = Some(String::new());
        assert!(keep(Place::Private, &now).1.is_none());
        assert_eq!(load().text("model").as_deref(), Some(""));
    }
}
