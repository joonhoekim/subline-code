//! The card on which the user decides. It opens only on request and sends
//! nothing before a choice was made and confirmed.
use super::{Item, Part, Verdict};
use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    ui::{self, Layout},
    widgets::TextField,
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyModifiers, MouseButton, MouseEventKind,
};
use ratatui::Frame;
use std::{
    cell::Cell,
    collections::BTreeSet,
    sync::mpsc::{Receiver, TryRecvError, channel},
};

/// Buttons among the positions of `Action::Choice`. Options come after.
pub const WRITE: usize = 0;
pub const REFUSE: usize = 1;
pub const NEXT: usize = 2;
pub const OPTION: usize = 10;

const LONG: &str = "Use a single line of up to 4096 bytes";

#[derive(Clone, Copy, PartialEq)]
pub enum Writing {
    Answer,
    Reason,
}

pub struct Card {
    pub item: Item,
    pub parts: Vec<Part>,
    /// The part on screen.
    pub at: usize,
    answers: Vec<Vec<String>>,
    pub picked: BTreeSet<usize>,
    pub field: TextField,
    pub writing: Option<Writing>,
    /// What the text in the field was written for.
    draft: Option<Writing>,
    pub first: usize,
    /// The furthest the last frame could scroll, and the lines it showed.
    pub last: Cell<usize>,
    pub page: Cell<usize>,
    /// The end of the text was on the screen.
    pub read: Cell<bool>,
    sending: Option<Receiver<Result<(), String>>>,
    /// Why it is over, when somebody else ended it.
    pub over: Option<&'static str>,
}

impl Card {
    pub fn new(item: Item) -> Self {
        Self {
            parts: item.parts(),
            item,
            at: 0,
            answers: vec![],
            picked: Default::default(),
            field: TextField::default(),
            writing: None,
            draft: None,
            first: 0,
            last: Cell::new(0),
            page: Cell::new(1),
            read: Cell::new(false),
            sending: None,
            over: None,
        }
    }

    pub fn part(&self) -> &Part {
        &self.parts[self.at]
    }

    pub fn busy(&self) -> bool {
        self.sending.is_some()
    }

    /// Whether there is something to send for the part on screen.
    pub fn ready(&self) -> bool {
        match self.writing {
            Some(Writing::Answer) => !self.field.trim().is_empty(),
            Some(Writing::Reason) => true,
            None => !self.picked.is_empty(),
        }
    }

    fn scroll(&mut self, delta: isize) {
        let first = self.first.min(self.last.get());
        self.first = first.saturating_add_signed(delta).min(self.last.get());
    }

    fn write(&mut self, what: Writing) {
        // The text stays for a user who went back to look at the options.
        if self.draft != Some(what) {
            self.field = TextField::default();
        }
        self.draft = Some(what);
        self.writing = Some(what);
    }

    fn submit(&mut self, app: &App) -> Result<(), String> {
        if self.busy() || self.over.is_some() || !self.ready() {
            return Ok(());
        }
        if !self.read.get() && self.writing != Some(Writing::Reason) {
            // Nobody can agree to lines they have not seen.
            self.scroll(self.page.get() as isize);
            return Ok(());
        }
        let verdict = match self.writing {
            Some(Writing::Reason) => Verdict::Refuse(self.field.trim().into()),
            written => {
                let answer = match written {
                    Some(_) => vec![self.field.trim().to_owned()],
                    None => {
                        let options = &self.part().options;
                        self.picked.iter().map(|i| options[*i].0.clone()).collect()
                    }
                };
                self.answers.truncate(self.at);
                self.answers.push(answer);
                if self.at + 1 < self.parts.len() {
                    self.at += 1;
                    self.picked.clear();
                    self.writing = None;
                    self.draft = None;
                    self.first = 0;
                    self.read.set(false);
                    return Ok(());
                }
                Verdict::Answers(self.answers.clone())
            }
        };
        self.send(app, verdict)
    }

    fn send(&mut self, app: &App, verdict: Verdict) -> Result<(), String> {
        let store = app
            .board
            .store
            .clone()
            .ok_or("No folder for private files")?;
        let item = self.item.clone();
        let (send, receive) = channel();
        std::thread::spawn(move || {
            let _ = send.send(item.settle(&store, verdict));
        });
        self.sending = Some(receive);
        Ok(())
    }

    fn key(&mut self, k: KeyEvent) -> Result<Option<Action>, String> {
        let page = self.page.get() as isize;
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            Key::Char('c') if ctrl => return Ok(Some(Action::Cancel)),
            Key::Up => self.scroll(-1),
            Key::Down => self.scroll(1),
            Key::PageUp => self.scroll(-page),
            Key::PageDown => self.scroll(page),
            Key::Enter => return Ok(Some(Action::Submit)),
            Key::Esc if self.writing.is_some() => self.writing = None,
            Key::Esc => return Ok(Some(Action::Cancel)),
            _ if self.writing.is_some() => {
                self.field.key(&k).map_err(|_| LONG)?;
            }
            Key::Char(c @ '1'..='9') => {
                return Ok(Some(Action::Choice(OPTION + c as usize - '1' as usize)));
            }
            Key::Char('w') => return Ok(Some(Action::Choice(WRITE))),
            Key::Char('x') => return Ok(Some(Action::Choice(REFUSE))),
            Key::Char('n') | Key::Tab => return Ok(Some(Action::Choice(NEXT))),
            _ => {}
        }
        Ok(None)
    }

    fn choose(&mut self, i: usize) {
        if i >= self.part().options.len() {
            return;
        }
        self.writing = None;
        if self.part().several {
            if !self.picked.remove(&i) {
                self.picked.insert(i);
            }
        } else {
            self.picked = BTreeSet::from([i]);
        }
    }
}

impl Overlay for Card {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        ui::card::draw(f, layout, app, self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let action = match event {
            Event::Paste(text) if self.writing.is_some() => {
                let line = text.trim().replace(['\n', '\r'], " ");
                self.field.insert(&line).map_err(|_| LONG)?;
                None
            }
            Event::Key(k) => self.key(k)?,
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => {
                    self.scroll(-3);
                    None
                }
                MouseEventKind::ScrollDown => {
                    self.scroll(3);
                    None
                }
                MouseEventKind::Down(MouseButton::Left) => app.layout.hit((m.column, m.row).into()),
                _ => return Ok(Flow::Stay),
            },
            _ => return Ok(Flow::Stay),
        };
        app.error = None;
        match action {
            Some(Action::Cancel) => return Ok(Flow::Close),
            // A window too small for the text offers only the way back.
            _ if app.layout.targets.is_empty() || self.busy() => {}
            Some(Action::Choice(NEXT)) => {
                if let Some(next) = app.board.after(&self.item) {
                    return Ok(Flow::then(move |app| {
                        app.overlay.open(Card::new(next));
                        Ok(true)
                    }));
                }
            }
            _ if self.over.is_some() => {}
            Some(Action::Submit) => self.submit(app)?,
            Some(Action::Choice(WRITE)) if self.part().other => self.write(Writing::Answer),
            Some(Action::Choice(REFUSE)) => self.write(Writing::Reason),
            Some(Action::Choice(i)) if i >= OPTION => self.choose(i - OPTION),
            _ => {}
        }
        Ok(Flow::Stay)
    }

    fn poll(&mut self, app: &mut App) -> Option<Flow> {
        if let Some(sending) = &self.sending {
            let result = match sending.try_recv() {
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err("Nothing was sent".into()),
                Ok(result) => result,
            };
            self.sending = None;
            app.board.again = true;
            if let Err(error) = result {
                app.error = Some(crate::sessions::clean(&format!("Not sent · {error}")));
                return Some(Flow::Stay);
            }
            app.board.settled(&self.item);
            return Some(Flow::Close);
        }
        if self.over.is_none() && !app.board.waits(&self.item) {
            self.over = Some("No longer asked. Nothing was sent.");
            return Some(Flow::Stay);
        }
        None
    }

    fn waits(&self) -> bool {
        self.busy()
    }

    fn outlives_session(&self) -> bool {
        true
    }
}
