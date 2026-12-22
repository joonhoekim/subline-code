//! Ask for one line of text. Enter uses it, and an error keeps it open.
use super::{Edit, TextField};
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    ui::{self, Layout},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Frame;

pub struct Prompt {
    pub title: String,
    /// What to enter.
    pub note: String,
    pub field: TextField,
    /// The verb on the button.
    pub button: &'static str,
    pub run: Run,
}

type Run = Box<dyn FnMut(&mut App, &str) -> Result<Flow, String>>;

impl Overlay for Prompt {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        ui::prompt::draw(f, layout, app, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let long = |_| "Use a single line of up to 4096 bytes".to_owned();
        let action = match event {
            Event::Paste(text) => {
                app.error = None;
                self.field.insert(text.trim()).map_err(long)?;
                None
            }
            Event::Key(k) => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Esc => Some(Action::Cancel),
                    Key::Char('c') if ctrl => Some(Action::Cancel),
                    Key::Enter => Some(Action::Submit),
                    _ => {
                        if self.field.key(&k).map_err(long)? == Edit::Changed {
                            app.error = None;
                        }
                        None
                    }
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                app.layout.hit((m.column, m.row).into())
            }
            _ => None,
        };
        match action {
            Some(Action::Cancel) => {
                app.error = None;
                Ok(Flow::Close)
            }
            Some(Action::Submit) => {
                app.error = None;
                (self.run)(app, &self.field)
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
