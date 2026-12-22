//! Past conversations of this machine: finding one, opening it at the words
//! and counting tokens.
use super::*;

use crate::{
    past::{
        query::Conversation,
        state::{By, Part},
    },
    transcript::Kind,
    widgets::Edit,
};
use crossterm::event::KeyEvent;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PastAction {
    /// Show the page, ready for words.
    Search,
    Tokens,
    /// Give the field or the list the keyboard.
    Field,
    Change(Part),
    By(By),
    /// Open a match or a conversation of the list.
    Row(usize),
}

fn has_tree(app: &App) -> bool {
    app.trees.get(app.selected).is_some()
}

pub const SEARCH: Command = Command {
    id: "past.search",
    name: "Search past conversations",
    place: crate::keys::Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |_| Some(Action::Past(PastAction::Search)),
    available: has_tree,
};
pub const TOKENS: Command = Command {
    id: "past.tokens",
    name: "Tokens and cost",
    place: crate::keys::Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |_| Some(Action::Past(PastAction::Tokens)),
    available: has_tree,
};

impl PastAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        if !has_tree(app) {
            return Ok(());
        }
        app.past.ask();
        match self {
            Self::Search => {
                app.past.in_list = false;
                app.past.query.move_to_end();
                app.show_past(Page::Past)?;
            }
            Self::Tokens => app.show_past(Page::Tokens)?,
            Self::Field => {
                app.past.in_list = false;
                app.show_past(Page::Past)?;
            }
            Self::Change(part) => {
                app.past.narrow.change(part);
                app.past.change();
                app.past.tokens_top = 0;
            }
            Self::By(by) => {
                app.past.by = by;
                app.past.tokens_top = 0;
            }
            Self::Row(i) => {
                app.show_past(Page::Past)?;
                app.past.in_list = true;
                app.past.index = i;
                return app.open_past();
            }
        }
        Ok(())
    }
}

/// The command line an agent reports for a conversation. Nothing runs it: it
/// says which agent and which conversation the record belongs to.
fn resume(of: &Conversation) -> Option<String> {
    let id = of.id.as_ref()?;
    Some(match of.kind {
        Kind::Claude => format!("claude --resume {id}"),
        Kind::Codex => format!("codex resume {id}"),
        Kind::Gemini => format!("gemini --resume {id}"),
        Kind::OpenCode => format!("opencode --session {id}"),
    })
}

impl App {
    fn show_past(&mut self, page: Page) -> Result<(), String> {
        self.focus_right = false;
        if self.current().page() == Some(&page) {
            return Ok(());
        }
        self.remember();
        self.current_mut().open(page);
        self.load()
    }

    fn open_past(&mut self) -> Result<(), String> {
        let Some(Ok(found)) = self.past.found() else {
            return Ok(());
        };
        let hit = found.hits.get(self.past.index).cloned();
        let at = hit.as_ref().map_or(self.past.index, |h| h.conversation);
        let Some(of) = found.conversations.get(at).cloned() else {
            return Ok(());
        };
        let path = of
            .path
            .to_str()
            .ok_or("The name of this record is not text")?;
        let title = of.title.as_deref().unwrap_or("Conversation");
        self.read(crate::workspace::Record {
            session: clean(title).chars().take(40).collect(),
            transcript: Some(path.to_owned()),
            resume: resume(&of),
            cwd: of.folder.clone(),
            at: of.updated,
        })?;
        if let Some(hit) = hit {
            let view = self.transcripts.entry(of.path).or_default();
            view.go(hit.at, &hit.matched);
        }
        Ok(())
    }

    /// Keys for the pages of past conversations. None leaves the event to the
    /// window.
    pub fn past_input(&mut self, event: &Event) -> Option<Result<bool, String>> {
        let page = self.trees.get(self.selected)?.page().cloned();
        if self.focus_right {
            return None;
        }
        let used = match page {
            Some(Page::Past) => self.search_past(event)?,
            Some(Page::Tokens) => match event {
                Event::Key(k) => self.tokens_key(k)?,
                _ => return None,
            },
            _ => return None,
        };
        self.past.ask();
        self.error = None;
        Some(used.map(|()| true))
    }

    fn narrow_key(&mut self, key: &KeyEvent) -> bool {
        let parts = [
            (keys::past::PROJECT, Part::Project),
            (keys::past::AGENT, Part::Agent),
            (keys::past::TIME, Part::Time),
        ];
        let Some((_, part)) = parts.into_iter().find(|(s, _)| s.pressed(key)) else {
            return false;
        };
        self.past.narrow.change(part);
        self.past.change();
        self.past.tokens_top = 0;
        true
    }

    fn tokens_key(&mut self, key: &KeyEvent) -> Option<Result<(), String>> {
        if self.narrow_key(key) {
            return Some(Ok(()));
        }
        let by = By::ALL.iter().position(|b| *b == self.past.by).unwrap_or(0);
        match key.code {
            _ if !key.modifiers.is_empty() => return None,
            Key::Left => self.past.by = By::ALL[(by + 3) % 4],
            Key::Right => self.past.by = By::ALL[(by + 1) % 4],
            Key::Up => self.past.tokens_top = self.past.tokens_top.saturating_sub(1),
            // Drawing knows where the end is.
            Key::Down => self.past.tokens_top += 1,
            _ => return None,
        }
        Some(Ok(()))
    }

    fn search_past(&mut self, event: &Event) -> Option<Result<(), String>> {
        let key = match event {
            Event::Paste(text) if !self.past.in_list => {
                let line = text.lines().find(|l| !l.trim().is_empty());
                self.past
                    .query
                    .insert_clipped(line.unwrap_or_default(), 1000);
                self.past.change();
                return Some(Ok(()));
            }
            Event::Key(key) => key,
            _ => return None,
        };
        if self.narrow_key(key) {
            return Some(Ok(()));
        }
        let past = &mut self.past;
        let last = past.count().saturating_sub(1);
        if !past.in_list {
            match key.code {
                Key::Down | Key::Tab | Key::Esc => past.in_list = true,
                Key::Up => {}
                Key::Enter if past.answers() && past.count() > 0 => {
                    past.in_list = true;
                    return Some(self.open_past());
                }
                Key::Enter => past.in_list = true,
                _ => match past.query.key(key) {
                    Ok(Edit::Ignored) => return None,
                    Ok(Edit::Changed) => past.change(),
                    _ => {}
                },
            }
            return Some(Ok(()));
        }
        let index = past.index;
        let up = keys::lists::UP.pressed(key);
        let down = keys::lists::DOWN.pressed(key);
        let field = keys::past_list::FIELD.pressed(key);
        past.index = match key.code {
            _ if !key.modifiers.is_empty() && !(up || down || field) => return None,
            Key::Enter => return Some(self.open_past()),
            _ if (up || key.code == Key::Up) && index == 0 => {
                past.in_list = false;
                0
            }
            _ if field || key.code == Key::BackTab => {
                past.in_list = false;
                index
            }
            _ if up || key.code == Key::Up => index - 1,
            _ if down || key.code == Key::Down => (index + 1).min(last),
            Key::PageUp => index.saturating_sub(10),
            Key::PageDown => (index + 10).min(last),
            Key::Home => 0,
            Key::End => last,
            _ => return None,
        };
        past.view.follow();
        Some(Ok(()))
    }
}
