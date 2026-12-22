//! The one place for the agent and the instruction of every kind of work: a
//! list, and an editor for one entry. It writes only the user's own files.
use super::{TABLE, Work, check, chosen, draft, key};
use crate::{
    Action, App,
    agents::{
        catalog::{Agent, Prompt},
        handoff::{area, seen},
    },
    keys::instructions as keys,
    overlay::{Flow, Overlay},
    project_settings::{Place, SHARED, Settings, Stores},
    sessions::clean,
    theme,
    tree::fit,
    ui::{ClearOverlay, Layout, cut, inset, label, paint, row, strip},
    widgets::{Ask, List},
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyModifiers as Mod, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, BorderType},
};
use ratatui_textarea::TextArea;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};
use unicode_width::UnicodeWidthStr;

/// Positions of the buttons in `Action::Choice`. Those of agents follow.
const BUILT_IN: usize = 0;
const PLACE: usize = 1;
const ROWS: usize = 2;

type Loaded = (Box<Settings>, Vec<Agent>);

pub struct Page {
    project: PathBuf,
    stores: Stores,
    /// Those a test wants to have. None looks on `PATH`.
    known: Option<Vec<Agent>>,
    settings: Option<Settings>,
    agents: Vec<Agent>,
    list: List,
    edit: Option<Edit>,
    message: Option<String>,
    work: Option<mpsc::Receiver<Result<Loaded, String>>>,
}

struct Edit {
    work: Work,
    /// The agents that can do it.
    agents: Vec<Agent>,
    /// Position in `agents`. None takes the first one there is.
    agent: Option<usize>,
    /// The one the settings name is not there.
    missing: Option<String>,
    text: TextArea<'static>,
    /// Agent and text as they were.
    before: (Option<usize>, String),
    everywhere: bool,
    leaving: bool,
}

impl Edit {
    fn text(&self) -> String {
        self.text.lines().join("\n").trim().to_owned()
    }

    fn changed(&self) -> bool {
        (self.agent, self.text()) != self.before
    }
}

/// Whether an agent can do this kind of work.
pub fn fits(work: Work, agent: &Agent) -> bool {
    match work.drafts() {
        true => draft::able(agent),
        false => agent.prompt != Prompt::None,
    }
}

impl Page {
    pub fn open(project: &Path, stores: Stores, known: Option<Vec<Agent>>) -> Self {
        let mut page = Self {
            project: project.to_owned(),
            stores,
            known,
            settings: None,
            agents: vec![],
            list: List::default(),
            edit: None,
            message: None,
            work: None,
        };
        page.work(|_, _| Ok(()));
        page
    }

    fn work(&mut self, change: impl FnOnce(&Stores, &Path) -> Result<(), String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let (stores, project) = (self.stores.clone(), self.project.clone());
        let known = self.known.clone();
        thread::spawn(move || {
            let result = change(&stores, &project).map(|()| {
                let agents = known.unwrap_or_else(draft::installed);
                (Box::new(stores.load(&project)), agents)
            });
            let _ = tx.send(result);
        });
        self.work = Some(rx);
    }

    fn open_row(&mut self, index: usize) -> Flow {
        let (Some(settings), Some(work)) = (&self.settings, Work::ALL.get(index).copied()) else {
            return Flow::Stay;
        };
        self.list.select(index);
        self.message = None;
        if let Some(text) = settings.unapproved(&key(work.id())) {
            return self.approve(work, text);
        }
        self.write(work);
        Flow::Stay
    }

    fn write(&mut self, work: Work) {
        let Some(settings) = &self.settings else {
            return;
        };
        let now = chosen(settings, work);
        let agents = self.agents.iter().filter(|a| fits(work, a));
        let agents: Vec<_> = agents.cloned().collect();
        let wanted = now.agent.as_deref();
        let agent = wanted.and_then(|id| agents.iter().position(|a| a.id == id));
        let text = area(&now.text);
        self.edit = Some(Edit {
            work,
            missing: wanted.filter(|_| agent.is_none()).map(str::to_owned),
            before: (agent, text.lines().join("\n").trim().to_owned()),
            agent,
            agents,
            text,
            everywhere: false,
            leaving: false,
        });
    }

    /// The text of the repository in full. Without a yes it is not used.
    fn approve(&self, work: Work, text: String) -> Flow {
        let (project, stores) = (self.project.clone(), self.stores.clone());
        let known = self.known.clone();
        Flow::then(move |app| {
            let title = format!("Use this instruction from {SHARED}?");
            let note = format!("{} · asked again when it changes", work.title());
            let lines = text.lines().map(str::to_owned).collect();
            let choices = vec![('a', "Approve"), ('w', "Write my own")];
            let ask = Ask::new(title, note, lines, choices, move |app, choice| {
                let mut page = Self::open(&project, stores, known);
                let at = Work::ALL.iter().position(|w| *w == work);
                page.list.select(at.unwrap_or(0));
                if choice == Some(0) {
                    page.work(move |stores, project| {
                        stores.approve(project, &key(work.id()), &text)
                    });
                }
                if choice == Some(1) {
                    // The settings are read before a frame could show the list.
                    if let Some(work) = page.work.take()
                        && let Ok(Ok(loaded)) = work.recv()
                    {
                        page.loaded(loaded);
                    }
                    page.write(work);
                }
                app.overlay.open(page);
                Ok(true)
            });
            app.overlay.open(ask);
            Ok(true)
        })
    }

    fn loaded(&mut self, (settings, agents): Loaded) {
        let about = |k: &String| k.starts_with(TABLE);
        let mut problems = settings.problems.iter();
        let problem = problems.find(|p| p.key.as_ref().is_none_or(about));
        self.message = problem.map(|p| clean(&p.short()));
        self.settings = Some(*settings);
        self.agents = agents;
    }

    fn save(&mut self) {
        let (Some(edit), Some(settings)) = (&self.edit, &self.settings) else {
            return;
        };
        let text = edit.text();
        if let Err(error) = check(&text) {
            self.message = Some(error);
            return;
        }
        let (id, everywhere) = (edit.work.id(), edit.everywhere);
        // What applies anyway is not worth an entry. A later built-in text or
        // one of the repository can then take its place.
        let below = match everywhere {
            true => Default::default(),
            false => settings.instruction_below(id),
        };
        let usual = below
            .text
            .unwrap_or_else(|| edit.work.built_in().to_owned());
        let text = Some(text).filter(|t| t.trim() != usual.trim());
        let agent = match (edit.agent, &edit.missing) {
            (Some(i), _) => Some(edit.agents[i].id.clone()),
            // Nobody changed the choice of an agent that is only on another machine.
            (None, Some(missing)) => Some(missing.clone()),
            // An empty name takes back a choice for every project.
            (None, None) => below.agent.is_some().then(String::new),
        };
        let agent = agent.filter(|a| below.agent.as_ref() != Some(a));
        self.edit = None;
        self.work(move |stores, project| {
            let set = |place, agent, text| {
                stores.change_instruction(project, place, id, |i| {
                    (i.agent, i.text) = (agent, text);
                })
            };
            if everywhere {
                set(Place::Everywhere, agent, text)?;
                // One for this project alone would hide it.
                return set(Place::Private, None, None);
            }
            set(Place::Private, agent, text)
        });
    }

    fn leave(&mut self) -> Flow {
        let Some(edit) = &mut self.edit else {
            return Flow::Close;
        };
        if edit.changed() && !edit.leaving {
            edit.leaving = true;
            return Flow::Stay;
        }
        self.edit = None;
        self.message = None;
        Flow::Stay
    }

    fn choose(&mut self, position: usize) -> Flow {
        let Some(edit) = &mut self.edit else {
            return match position.checked_sub(ROWS) {
                Some(row) => self.open_row(row),
                None => Flow::Stay,
            };
        };
        edit.leaving = false;
        self.message = None;
        match position {
            BUILT_IN => {
                edit.text = area(edit.work.built_in());
                (edit.agent, edit.missing) = (None, None);
            }
            PLACE => edit.everywhere = !edit.everywhere,
            _ => {
                edit.agent = (position - ROWS).checked_sub(1);
                edit.missing = None;
            }
        }
        Flow::Stay
    }

    fn insert(&mut self, text: &str) {
        let Some(edit) = &mut self.edit else { return };
        edit.leaving = false;
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let keep = |c: &char| seen(*c) || matches!(c, '\n' | '\t');
        let text: String = text.chars().filter(keep).collect();
        if edit.text().len() + text.len() > super::LIMIT {
            self.message = Some("Use an instruction of up to 16 KB".into());
            return;
        }
        self.message = None;
        edit.text.insert_str(text);
    }

    fn key(&mut self, key: KeyEvent) -> Flow {
        let ctrl = key.modifiers.contains(Mod::CONTROL);
        if key.code == Key::Esc || key.code == Key::Char('c') && ctrl {
            return self.leave();
        }
        if self.work.is_some() {
            return Flow::Stay;
        }
        let Some(edit) = &mut self.edit else {
            if key.code == Key::Enter {
                return self.open_row(self.list.index);
            }
            self.list.key(&key, Work::ALL.len(), 5);
            return Flow::Stay;
        };
        match key.code {
            _ if keys::SAVE.pressed(&key) => self.save(),
            _ if keys::BUILT_IN.pressed(&key) => return self.choose(BUILT_IN),
            _ if keys::PLACE.pressed(&key) => return self.choose(PLACE),
            Key::Tab | Key::BackTab => {
                let count = edit.agents.len() + 1;
                let now = edit.agent.map_or(0, |i| i + 1);
                let step = if key.code == Key::Tab { 1 } else { count - 1 };
                return self.choose(ROWS + (now + step) % count);
            }
            Key::Char(c) if !ctrl && !key.modifiers.contains(Mod::ALT) => {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            _ => {
                edit.leaving = false;
                self.message = None;
                edit.text.input(Event::Key(key));
            }
        }
        Flow::Stay
    }

    fn rows(&self, f: &mut Frame, layout: &mut Layout, r: Rect) {
        let p = theme::get();
        let Some(settings) = &self.settings else {
            return row(f, r, 0, "Reading…".fg(p.muted));
        };
        let first = self.list.first(Work::ALL.len(), usize::from(r.height));
        for (line, (i, work)) in r.rows().zip(Work::ALL.iter().enumerate().skip(first)) {
            let here = i == self.list.index;
            if here {
                paint(f, line, p.selected);
            }
            let now = chosen(settings, *work);
            let source = |place| settings.own_instruction(work.id(), place).text.is_some();
            let tag = match () {
                _ if now.waits => "approve",
                _ if source(Place::Private) => "yours, here",
                _ if now.text == work.built_in() => "",
                _ if source(Place::Shared) => "repository",
                _ => "yours",
            };
            let ink = if here { p.mint } else { p.text };
            let title = cut(line, 1, line.width.saturating_sub(tag.len() as u16 + 3));
            let agent = now.agent.map(|a| format!("  {}", clean(&a)));
            let text = format!("{}{}", work.title(), agent.unwrap_or_default());
            row(f, title, 0, fit(&text, title.width).fg(ink));
            let ink = if now.waits { p.gold } else { p.muted };
            let tag = Line::from(tag.fg(ink)).right_aligned();
            row(f, cut(line, 0, line.width.saturating_sub(1)), 0, tag);
            layout.add(line, Action::Choice(ROWS + i));
        }
    }

    fn editor(&self, f: &mut Frame, layout: &mut Layout, r: Rect, edit: &Edit) {
        let p = theme::get();
        let line = strip(r, 0);
        row(f, line, 0, "Agent ".fg(p.muted));
        let mut names = vec!["First there is"];
        names.extend(edit.agents.iter().map(|a| a.name.as_str()));
        let chosen = edit.agent.map_or(0, |i| i + 1);
        let width = |i: usize| names[i].width() as u16 + 3;
        // Start far enough on that the chosen one is on the line.
        let mut first = 0;
        while first < chosen && (first..=chosen).map(width).sum::<u16>() + 6 > line.width {
            first += 1;
        }
        let mut x = 6;
        for (i, name) in names.iter().enumerate().skip(first) {
            let button = cut(line, x, width(i) - 1);
            if button.width < 3 {
                break;
            }
            let name = fit(name, button.width - 2);
            let on = i == chosen && edit.missing.is_none();
            layout.button(f, button, &name, on, Action::Choice(ROWS + i));
            x += width(i);
        }
        let gap = u16::from(r.height >= 10);
        let field = Rect {
            y: r.y + 1 + gap,
            height: r.height.saturating_sub(2 + 2 * gap),
            ..r
        };
        let mut text = edit.text.clone();
        text.set_style(Style::new().fg(p.text).bg(p.base));
        text.set_cursor_style(Style::new().fg(p.base).bg(p.mint));
        f.render_widget(&text, field);
        let line = strip(r, r.height - 1);
        let hint = keys::PLACE.key();
        row(f, line, 0, "For   ".fg(p.muted));
        let every = edit.everywhere;
        let title = if every {
            "Every project"
        } else {
            "This project"
        };
        let size = (title.len() + hint.width()) as u16 + 5;
        let place = Action::Choice(PLACE);
        layout.shortcut(f, cut(line, 6, size), &hint, title, every, place);
        let hint = keys::BUILT_IN.key();
        let size = (hint.width() + 13) as u16;
        let button = cut(line, line.width.saturating_sub(size), size);
        layout.shortcut(
            f,
            button,
            &hint,
            "Built-in",
            false,
            Action::Choice(BUILT_IN),
        );
    }
}

impl Overlay for Page {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let most = if self.edit.is_some() { 26 } else { 15 };
        let (width, height) = (a.width.min(88), a.height.min(most));
        let outer = Rect::new(
            a.x + (a.width - width) / 2,
            a.y + (a.height - height) / 2,
            width,
            height,
        );
        f.render_widget(ClearOverlay, outer);
        let border = Block::bordered().border_type(BorderType::Rounded);
        f.render_widget(
            border.border_style(Style::new().fg(p.rule)).bg(p.side),
            outer,
        );
        let r = inset(outer, 2, 1);
        let (title, rest) = match &self.edit {
            Some(edit) => ("Instruction", edit.work.title().to_owned()),
            None => ("Instructions for agents", label(&self.project)),
        };
        let line = vec![
            title.bold().fg(p.mint),
            "   /   ".fg(p.rule),
            rest.fg(p.text),
        ];
        row(f, r, 0, Line::from(line));
        let gap = u16::from(r.height >= 12);
        let body = Rect {
            y: r.y + 1 + gap,
            height: r.height.saturating_sub(3 + 2 * gap),
            ..r
        };
        let (note, ink) = match (&self.edit, &self.message) {
            (Some(edit), _) if edit.leaving => ("Esc again discards the changes".into(), p.gold),
            (_, Some(message)) => (message.clone(), p.red),
            (Some(edit), _) if edit.missing.is_some() => {
                let name = clean(edit.missing.as_deref().unwrap_or_default());
                (
                    format!("{name} cannot do this here. Choose another agent"),
                    p.gold,
                )
            }
            (Some(edit), _) if edit.work.drafts() && edit.agents.is_empty() => {
                ("No agent here can be told to only read".into(), p.gold)
            }
            (Some(_), _) => (
                "slc adds the facts of the moment below this text".into(),
                p.muted,
            ),
            (None, _) => (
                "What an agent is told when you hand it something".into(),
                p.muted,
            ),
        };
        row(f, strip(r, r.height - 2), 0, fit(&note, r.width).fg(ink));
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 10), "Esc", "Back", false, Action::Cancel);
        let (key, name) = match &self.edit {
            Some(_) => (keys::SAVE.key(), "Save"),
            None => ("Enter".into(), "Open"),
        };
        let size = (key.width() + name.len()) as u16 + 5;
        let main = cut(bar, bar.width.saturating_sub(size), size);
        layout.shortcut(f, main, &key, name, true, Action::Submit);
        match &self.edit {
            Some(edit) => self.editor(f, layout, body, edit),
            None => self.rows(f, layout, body),
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        Ok(match event {
            Event::Key(key) => self.key(key),
            Event::Paste(text) => {
                self.insert(&text);
                Flow::Stay
            }
            Event::Mouse(m) => match (m.kind, &mut self.edit) {
                (MouseEventKind::ScrollUp, Some(edit)) => {
                    edit.text.scroll((-3, 0));
                    Flow::Stay
                }
                (MouseEventKind::ScrollDown, Some(edit)) => {
                    edit.text.scroll((3, 0));
                    Flow::Stay
                }
                (MouseEventKind::ScrollUp, None) => {
                    self.list.scroll(-1);
                    Flow::Stay
                }
                (MouseEventKind::ScrollDown, None) => {
                    self.list.scroll(1);
                    Flow::Stay
                }
                (MouseEventKind::Down(MouseButton::Left), edit) => {
                    let edits = edit.is_some();
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Cancel) => self.leave(),
                        _ if self.work.is_some() => Flow::Stay,
                        Some(Action::Submit) if edits => {
                            self.save();
                            Flow::Stay
                        }
                        Some(Action::Submit) => self.open_row(self.list.index),
                        Some(Action::Choice(i)) => self.choose(i),
                        _ => Flow::Stay,
                    }
                }
                _ => Flow::Stay,
            },
            _ => Flow::Stay,
        })
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        match self.work.as_ref()?.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return None,
            Ok(Ok(loaded)) => self.loaded(loaded),
            Ok(Err(error)) => self.message = Some(clean(&error.replace('\n', " "))),
            Err(_) => self.message = Some("Could not read the settings".into()),
        }
        self.work = None;
        Some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        self.work.is_some()
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
