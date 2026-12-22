//! Reading the record of a conversation.
use super::*;

use crate::transcript::{Kind, find::Find, view::View};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReadAction {
    /// The conversation of the open session.
    Open,
    /// The conversation of a session in the Agents list.
    OpenRow(usize),
    /// Open the search, or look upwards or downwards in it.
    Search,
    Find(bool),
    /// The user's message before or after the first row.
    User(bool),
    Copy,
    CopyTurn(usize, (u64, u32)),
    Fold(usize, (u64, u32)),
    FoldAll,
    Latest(usize),
}

fn reading(app: &App) -> bool {
    app.record().is_some()
}

fn conversation(app: &App) -> Option<crate::workspace::Record> {
    let w = app.current();
    let record = w.session(app.terminal()?)?.record()?;
    record.readable().is_some().then_some(record)
}

pub const READ: Command = Command {
    name: "Read conversation",
    key: "m",
    bindings: &[char('m')],
    help: HelpRow::Own,
    action: |app| conversation(app).map(|_| Action::Read(ReadAction::Open)),
    available: |app| conversation(app).is_some(),
};
pub const FIND: Command = Command {
    name: "Find in conversation",
    key: "Ctrl+F",
    bindings: &[ctrl('f')],
    help: HelpRow::Group(|_| {
        (
            "Ctrl+F { } y z",
            "Conversation: find / your messages / copy / unfold",
        )
    }),
    action: |app| reading(app).then_some(Action::Read(ReadAction::Search)),
    available: reading,
};
pub const PREVIOUS: Command = Command {
    name: "Your previous message",
    key: "{",
    bindings: &[char('{')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::User(true))),
    available: reading,
};
pub const NEXT: Command = Command {
    name: "Your next message",
    key: "}",
    bindings: &[char('}')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::User(false))),
    available: reading,
};
pub const COPY: Command = Command {
    name: "Copy turn",
    key: "y",
    bindings: &[char('y')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::Copy)),
    available: reading,
};
pub const UNFOLD: Command = Command {
    name: "Unfold tools and thinking",
    key: "z",
    bindings: &[char('z')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::FoldAll)),
    available: reading,
};

impl ReadAction {
    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Open => {
                let record = conversation(app).ok_or("This session reported no conversation")?;
                app.read(record)?;
            }
            Self::OpenRow(i) => {
                let session = app.current().sessions.get(i);
                let record = session.and_then(Session::record);
                app.read(record.ok_or("This session reported no conversation")?)?;
            }
            Self::Search => {
                if let Some(path) = app.record() {
                    let query = app.transcripts.get(&path).map_or("", |v| v.query.as_str());
                    let find = Find::new(path, query);
                    app.overlay.open(find);
                }
            }
            Self::Copy => app.copy_turn(app.current().active, None)?,
            Self::CopyTurn(i, key) => app.copy_turn(Some(i), Some(key))?,
            Self::User(back) => app.with_view(None, |view| view.user(back)),
            Self::FoldAll => app.with_view(None, View::fold_all),
            Self::Fold(i, key) => app.with_view(Some(i), |view| view.fold(key)),
            Self::Latest(i) => app.with_view(Some(i), View::latest),
            // The search line handles its buttons.
            Self::Find(_) => {}
        }
        Ok(())
    }
}

impl App {
    /// Open the record in the tab that already shows it, or in a new one.
    fn read(&mut self, record: crate::workspace::Record) -> Result<(), String> {
        self.remember();
        let w = self.current_mut();
        let path = &record.transcript;
        let open = w.tabs.iter().position(
            |tab| matches!(&tab.page, Page::Conversation(open) if open.transcript == *path),
        );
        match open {
            Some(i) => w.select(i),
            None => w.open(Page::Conversation(record)),
        }
        self.focus_right = false;
        self.load()
    }

    fn record_at(&self, index: usize) -> Option<PathBuf> {
        match &self.current().tabs.get(index)?.page {
            Page::Conversation(record) => Some(record.readable()?.0),
            _ => None,
        }
    }

    /// The file of the active tab when that is a readable conversation.
    fn record(&self) -> Option<PathBuf> {
        self.record_at(self.trees.get(self.selected)?.active?)
    }

    fn with_view(&mut self, index: Option<usize>, act: impl FnOnce(&mut View)) {
        let path = index.map_or_else(|| self.record(), |i| self.record_at(i));
        if let Some(view) = path.and_then(|path| self.transcripts.get_mut(&path)) {
            act(view);
        }
    }

    fn copy_turn(&mut self, index: Option<usize>, key: Option<(u64, u32)>) -> Result<(), String> {
        let path = index.and_then(|i| self.record_at(i));
        let Some(view) = path.and_then(|path| self.transcripts.get_mut(&path)) else {
            return Ok(());
        };
        let text = view.turn(key)?;
        crate::context_menu::copy_bytes(text.as_bytes())?;
        view.note = Some("Copied the turn".into());
        Ok(())
    }
}

impl Session {
    /// Its current conversation as the Agents list shows a past one.
    pub fn record(&self) -> Option<crate::workspace::Record> {
        let agent = self.agents.first()?;
        Some(crate::workspace::Record {
            session: self.name.clone(),
            transcript: agent.transcript.clone(),
            resume: agent.resume.clone(),
            cwd: agent.cwd.clone(),
            at: agent.at_ms,
        })
    }
}

impl crate::workspace::Record {
    /// The file and its format, when slc can show it.
    pub fn readable(&self) -> Option<(PathBuf, Kind)> {
        let path = self.transcript.as_deref()?;
        let kind = Kind::of(self.resume.as_deref(), Some(path))?;
        let path = PathBuf::from(path);
        path.is_absolute().then_some((path, kind))
    }
}
