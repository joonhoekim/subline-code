//! The dialog behind "New": a shell or an installed agent, and an optional
//! first prompt. Each project keeps its last choice.
use super::catalog::{self, Agent, Prompt};
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    projects::Tree,
    sessions::{self, Start, clean},
    state_file::{Directory, StateFile},
    theme,
    tree::fit,
    ui::{ClearOverlay, Layout, cut, inset, label, paint, row, strip},
    widgets::List,
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, BorderType},
};
use ratatui_textarea::TextArea;
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::mpsc,
};

const SHELL: &str = "shell";
const PROMPT_LIMIT: usize = 64 * 1024;
const LAST: StateFile = StateFile {
    name: "last-agent.json",
    label: "Last agent",
    limit: 1024 * 1024,
};

/// Project folder to the choice made there. Paths that are not UTF-8 are not
/// kept.
type Choices = BTreeMap<String, String>;

fn read_choices(dir: &Path) -> io::Result<Choices> {
    Ok(match LAST.read(dir)? {
        Some(bytes) => serde_json::from_slice(&bytes)?,
        None => Choices::new(),
    })
}

fn remember_in(dir: &Path, project: &Path, choice: &str) -> io::Result<()> {
    let Some(project) = project.to_str() else {
        return Ok(());
    };
    let dir = Directory::private(dir)?.lock()?;
    // A damaged file only holds a convenience, so start it again.
    let mut choices = read_choices(dir.path()).unwrap_or_default();
    if choices.get(project).map(String::as_str) == Some(choice) {
        return Ok(());
    }
    choices.insert(project.into(), choice.into());
    choices.retain(|path, _| path == project || Path::new(path).is_dir());
    LAST.write(&dir, &serde_json::to_vec(&choices)?)
}

pub fn remember(project: &Path, choice: &str) {
    if let Ok(dir) = crate::tasks::state_dir() {
        let _ = remember_in(&dir, project, choice);
    }
}

fn last(project: &Path) -> Option<String> {
    let choices = read_choices(&crate::tasks::state_dir().ok()?).ok()?;
    choices.get(project.to_str()?).cloned()
}

struct Found {
    agents: Vec<Agent>,
    last: Option<String>,
    problem: Option<String>,
}

pub struct Launcher {
    root: PathBuf,
    project: PathBuf,
    search: Option<mpsc::Receiver<Found>>,
    agents: Vec<Agent>,
    list: List,
    prompt: TextArea<'static>,
    /// About the user's file, or why the last attempt was refused.
    message: Option<String>,
}

/// Start `agent` in `root`. Called away from the input thread.
pub fn start(
    agent: &Agent,
    project: &Path,
    root: &Path,
    command: Vec<String>,
) -> Result<u64, String> {
    if !agent.installed() {
        return Err(agent.missing());
    }
    let start = Start {
        name: Some(agent.id.clone()),
        command,
        vars: &crate::project_settings::environment(project),
    };
    sessions::start(root, start).map_err(|e| e.to_string())
}

/// A command as a person would type it, cut to one line.
pub fn shown(command: &[String]) -> String {
    let mut text = String::new();
    for word in command {
        if !text.is_empty() {
            text.push(' ');
        }
        text += &crate::shell::quote(word);
        if text.len() > 300 {
            break;
        }
    }
    clean(&text.replace('\n', " "))
}

impl Launcher {
    pub fn open(tree: &Tree) -> Self {
        let (tx, rx) = mpsc::channel();
        let project = tree.project.clone();
        std::thread::spawn(move || {
            let (agents, problem) = catalog::all();
            let _ = tx.send(Found {
                agents: agents.into_iter().filter(Agent::installed).collect(),
                last: last(&project),
                problem,
            });
        });
        Self {
            search: Some(rx),
            ..Self::with(tree, vec![])
        }
    }

    fn with(tree: &Tree, agents: Vec<Agent>) -> Self {
        Self {
            root: tree.root.clone(),
            project: tree.project.clone(),
            search: None,
            agents,
            list: List::default(),
            prompt: TextArea::default(),
            message: None,
        }
    }

    fn found(&mut self, found: Found) {
        // The user may have moved the selection or typed already.
        let untouched = self.list.index == 0;
        self.agents = found.agents;
        self.message = found.problem;
        self.search = None;
        if untouched
            && let Some(last) = found.last
            && let Some(i) = self.agents.iter().position(|a| a.id == last)
        {
            self.list.select(i + 1);
        }
    }

    fn agent(&self) -> Option<&Agent> {
        self.agents.get(self.list.index.checked_sub(1)?)
    }

    fn text(&self) -> String {
        self.prompt.lines().join("\n")
    }

    fn submit(&mut self) -> Flow {
        let text = self.text();
        let root = self.root.clone();
        let project = self.project.clone();
        let Some(agent) = self.agent().cloned() else {
            if !text.trim().is_empty() {
                self.message = Some("A shell takes no prompt. Choose an agent".into());
                return Flow::Stay;
            }
            return Flow::then(move |app| {
                app.start_session(String::new(), move || {
                    remember(&project, SHELL);
                    sessions::start(&root, Start::default()).map_err(|e| e.to_string())
                });
                Ok(true)
            });
        };
        let command = match agent.start(&text) {
            Ok(command) => command,
            Err(e) => {
                self.message = Some(e);
                return Flow::Stay;
            }
        };
        Flow::then(move |app| {
            app.start_session(shown(&command), move || {
                remember(&project, &agent.id);
                start(&agent, &project, &root, command)
            });
            Ok(true)
        })
    }

    fn insert(&mut self, text: &str) {
        let text: String = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        if self.text().len() + text.len() > PROMPT_LIMIT {
            self.message = Some("Use a prompt of up to 64 KB".into());
        } else {
            self.prompt.insert_str(text);
            self.message = None;
        }
    }

    fn key(&mut self, k: crossterm::event::KeyEvent, page: usize) -> Flow {
        let ctrl = k.modifiers.contains(Mod::CONTROL);
        match k.code {
            Key::Esc => return Flow::Close,
            Key::Char('c') if ctrl => return Flow::Close,
            Key::Enter if k.modifiers.intersects(Mod::SHIFT | Mod::ALT) => {
                self.prompt.insert_newline();
            }
            Key::Enter => return self.submit(),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                self.list.key(&k, self.agents.len() + 1, page);
                self.message = None;
            }
            Key::Char(c) if !ctrl && !k.modifiers.contains(Mod::ALT) => {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            Key::Tab | Key::BackTab => {}
            _ => {
                self.prompt.input(Event::Key(k));
                self.message = None;
            }
        }
        Flow::Stay
    }

    fn hint(&self) -> String {
        match self.agent() {
            None => "Opens your shell in this worktree.".into(),
            Some(agent) if agent.prompt == Prompt::None => {
                format!("{} takes its first prompt once it runs.", agent.name)
            }
            Some(_) => "The prompt is optional. Alt+Enter starts a new line.".into(),
        }
    }
}

impl Overlay for Launcher {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let p = theme::get();
        let a = f.area();
        layout.targets.clear();
        let count = self.agents.len() + 1;
        let roomy = a.height >= 16;
        let field = if roomy { 3 } else { 1 };
        let around = if roomy { 7 } else { 4 };
        let w = a.width.min(70);
        let h = (count.max(3) as u16 + field + around + 2).min(a.height);
        let area = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        f.render_widget(ClearOverlay, area);
        f.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(p.rule))
                .bg(p.side),
            area,
        );
        let r = inset(area, 2, 1);
        row(
            f,
            r,
            0,
            Line::from(vec![
                "New session".bold().fg(p.mint),
                "   /   ".fg(p.rule),
                fit(&label(&self.root), r.width.saturating_sub(18)).fg(p.text),
            ]),
        );
        let gap = u16::from(roomy);
        let list = Rect {
            y: r.y + 1 + gap,
            height: r.height - field - around + if roomy { 0 } else { 1 },
            ..r
        };
        layout.picker_list = list;
        let first = self.list.first(count, list.height.into());
        for (i, line) in (first..count).zip(list.rows()) {
            let selected = i == self.list.index;
            if selected {
                paint(f, line, p.selected);
            }
            let ink = if selected { p.mint } else { p.text };
            let mark = if selected { "› " } else { "  " };
            let (name, detail) = match i.checked_sub(1).map(|i| &self.agents[i]) {
                None => ("Shell".to_owned(), String::new()),
                Some(agent) => (agent.name.clone(), shown(&agent.command)),
            };
            let name = fit(&name, line.width - 2);
            let left = Line::from(vec![mark.fg(p.mint), name.clone().fg(ink)]);
            let used = left.width() as u16 + 2;
            row(f, line, 0, left);
            let detail = fit(&detail, line.width.saturating_sub(used));
            row(f, line, 0, Line::from(detail.fg(p.muted)).right_aligned());
            layout.add(line, Action::Choice(i));
        }
        if self.agents.is_empty() && list.height > 1 {
            let note = if self.search.is_some() {
                "  Looking for agents…"
            } else {
                "  No known agent on PATH. Add one in slc/agents.json"
            };
            row(f, list, 1, fit(note, list.width).fg(p.muted));
        }
        let top = list.bottom() - r.y + gap;
        let box_area = Rect {
            y: r.y + top,
            height: field,
            ..r
        };
        let takes = self.agent().is_some_and(|a| a.prompt != Prompt::None);
        paint(f, box_area, if takes { p.rule } else { p.base });
        let inner = inset(box_area, 1, 0);
        if self.prompt.is_empty() {
            let hint = if takes {
                "First prompt"
            } else {
                "No first prompt"
            };
            row(f, inner, 0, hint.fg(p.muted));
            if takes {
                f.set_cursor_position((inner.x, inner.y));
            }
        } else {
            let mut area = self.prompt.clone();
            area.set_style(Style::new().fg(p.text));
            area.set_cursor_line_style(Style::new());
            area.set_cursor_style(Style::new().fg(p.base).bg(p.mint));
            f.render_widget(&area, inner);
        }
        let bar = strip(r, r.height - 1);
        let (note, ink) = match &self.message {
            Some(message) => (clean(message), p.red),
            None => (self.hint(), p.muted),
        };
        row(f, strip(r, r.height - 2), 0, fit(&note, r.width).fg(ink));
        layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
        let start = cut(bar, bar.width.saturating_sub(15), 15);
        layout.shortcut(f, start, "Enter", "Start", true, Action::Submit);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        app.error = None;
        let page = app.layout.picker_list.height.into();
        Ok(match event {
            Event::Key(k) => self.key(k, page),
            Event::Paste(text) => {
                self.insert(&text);
                Flow::Stay
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => {
                    self.list.scroll(-3);
                    Flow::Stay
                }
                MouseEventKind::ScrollDown => {
                    self.list.scroll(3);
                    Flow::Stay
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Choice(i)) => {
                            self.list.select(i);
                            self.message = None;
                            Flow::Stay
                        }
                        Some(Action::Submit) => self.submit(),
                        Some(Action::Cancel) => Flow::Close,
                        _ => Flow::Stay,
                    }
                }
                _ => Flow::Stay,
            },
            _ => Flow::Stay,
        })
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        match self.search.as_ref()?.try_recv() {
            Ok(found) => self.found(found),
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => self.search = None,
        }
        Some(Flow::Stay)
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
