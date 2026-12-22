//! Ask before something is lost, and name it. Enter goes ahead, Esc leaves
//! everything as it was, and a click outside does nothing.
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    ui::{self, Layout},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Frame;

pub struct Confirm {
    /// The question, such as "Remove project from all windows?"
    pub title: String,
    /// What stays, or why it matters.
    pub note: String,
    /// What the action affects: folders, branches, files.
    pub items: Vec<String>,
    /// The verb on the button.
    pub button: &'static str,
    /// Runs on Enter. An error keeps the question open and appears in it.
    pub run: Run,
}

pub type Run = Box<dyn FnMut(&mut App) -> Result<Flow, String>>;

impl Overlay for Confirm {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        ui::confirm::draw(f, layout, app, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let action = match event {
            Event::Key(k) => {
                app.error = None;
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Esc => Some(Action::Cancel),
                    Key::Char('c') if ctrl => Some(Action::Cancel),
                    Key::Enter => Some(Action::Submit),
                    _ => None,
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        match action {
            Some(Action::Cancel) => Ok(Flow::Close),
            Some(Action::Submit) => {
                app.error = None;
                (self.run)(app)
            }
            _ => Ok(Flow::Stay),
        }
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}
