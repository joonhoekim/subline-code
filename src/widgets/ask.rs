//! Show a text and offer named choices. No choice is on Enter, so that a key
//! meant for the dialog before cannot answer a question nobody has read.
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    ui::{self, Layout},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::Frame;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// Long enough to notice that something appeared.
const NOTICE: Duration = Duration::from_millis(500);

pub struct Ask {
    pub title: String,
    pub note: String,
    /// Shown in full, wrapped and scrolled where it does not fit.
    pub text: Vec<String>,
    /// The key and the label of each button after Back.
    pub choices: Vec<(char, &'static str)>,
    pub first: usize,
    /// The furthest the last frame could scroll, and the lines it showed.
    pub last: Cell<usize>,
    pub page: Cell<usize>,
    /// The end of the text was on the screen.
    read: bool,
    /// It opens while the user does something else. The time is that of its
    /// first frame.
    unexpected: Option<Cell<Option<Instant>>>,
    /// Receives the position in `choices`, or None for Back.
    pub answer: Option<Answer>,
}

type Answer = Box<dyn FnOnce(&mut App, Option<usize>) -> Result<bool, String>>;

impl Ask {
    pub fn new(
        title: impl Into<String>,
        note: impl Into<String>,
        text: Vec<String>,
        choices: Vec<(char, &'static str)>,
        answer: impl FnOnce(&mut App, Option<usize>) -> Result<bool, String> + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            note: note.into(),
            text,
            choices,
            first: 0,
            last: Cell::new(0),
            page: Cell::new(1),
            read: false,
            unexpected: None,
            answer: Some(Box::new(answer)),
        }
    }

    /// Take no answer for a moment, since a key or click that was already on
    /// its way is not one.
    pub fn unexpected(self) -> Self {
        Self {
            unexpected: Some(Cell::default()),
            ..self
        }
    }

    pub fn ready(&self) -> bool {
        let seen = self.unexpected.as_ref().map(Cell::get);
        seen.is_none_or(|at| at.is_some_and(|at| at.elapsed() >= NOTICE))
    }

    fn scroll(&mut self, delta: isize) {
        let first = self.first.min(self.last.get());
        self.first = first.saturating_add_signed(delta).min(self.last.get());
        self.read |= self.first == self.last.get();
    }
}

impl Overlay for Ask {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        if let Some(at) = &self.unexpected {
            at.set(at.get().or_else(|| Some(Instant::now())));
        }
        ui::ask::draw(f, layout, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let choice = match event {
            Event::Key(k) => match k.code {
                Key::Esc => None,
                Key::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => None,
                Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                    let page = self.page.get() as isize;
                    self.scroll(match k.code {
                        Key::Up => -1,
                        Key::Down => 1,
                        Key::PageUp => -page,
                        _ => page,
                    });
                    return Ok(Flow::Stay);
                }
                // A window too small for the text offers only the way back.
                Key::Char(c) if !app.layout.targets.is_empty() => {
                    let Some(i) = self.choices.iter().position(|(key, _)| *key == c) else {
                        return Ok(Flow::Stay);
                    };
                    Some(i)
                }
                _ => return Ok(Flow::Stay),
            },
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                    self.scroll(if m.kind == MouseEventKind::ScrollUp {
                        -3
                    } else {
                        3
                    });
                    return Ok(Flow::Stay);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Cancel) => None,
                        Some(Action::Choice(i)) => Some(i),
                        _ => return Ok(Flow::Stay),
                    }
                }
                _ => return Ok(Flow::Stay),
            },
            _ => return Ok(Flow::Stay),
        };
        if choice.is_some() && !self.ready() {
            return Ok(Flow::Stay);
        }
        if choice.is_some() && !self.read && self.first < self.last.get() {
            // Nobody can agree to lines they have not seen.
            self.scroll(self.page.get() as isize);
            return Ok(Flow::Stay);
        }
        app.error = None;
        let Some(answer) = self.answer.take() else {
            return Ok(Flow::Close);
        };
        Ok(Flow::then(move |app| answer(app, choice)))
    }

    fn outlives_session(&self) -> bool {
        true
    }

    fn holds_projects(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{draw, key};

    #[test]
    fn a_key_on_its_way_does_not_answer_a_question_that_just_appeared() {
        let mut app = App::new(vec![]).unwrap();
        let ask = Ask::new("Title", "", vec![], vec![('a', "Agree")], |app, _| {
            app.wide = true;
            Ok(true)
        });
        app.overlay.open(ask.unexpected());
        for _ in 0..2 {
            // Before the first frame, and right after it.
            key(&mut app, Key::Char('a'));
            assert!(app.overlay.is_open() && !app.wide);
            draw(&mut app, 44, 10);
        }
        while !app.overlay.get::<Ask>().unwrap().ready() {
            std::thread::yield_now();
        }
        key(&mut app, Key::Char('a'));
        assert!(app.wide);
    }

    #[test]
    fn a_choice_waits_until_the_whole_text_was_shown() {
        let mut app = App::new(vec![]).unwrap();
        let text = (0..7).map(|i| format!("line {i}")).collect();
        let choices = vec![('a', "Agree")];
        app.overlay
            .open(Ask::new("Title", "", text, choices, |app, choice| {
                app.wide = choice == Some(0);
                Ok(true)
            }));
        draw(&mut app, 44, 10);
        for first in [3, 4] {
            key(&mut app, Key::Char('a'));
            draw(&mut app, 44, 10);
            assert_eq!(app.overlay.get::<Ask>().unwrap().first, first);
        }
        key(&mut app, Key::Enter);
        assert!(app.overlay.is_open());
        key(&mut app, Key::Char('a'));
        assert!(!app.overlay.is_open() && app.wide);
    }
}
