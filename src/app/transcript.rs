//! Reading the record of a conversation.
use super::*;

use crate::{
    agents::handoff::Handoff,
    changes::load::Target,
    diff::Go,
    transcript::{Kind, find::Find, view::View},
};
use std::path::PathBuf;

type Key = (u64, u32);

/// What of an entry is copied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part {
    Turn,
    Message,
    /// A block of code by its place in the message.
    Code(usize),
    Input,
    Output,
    Edit,
}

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
    /// A part of an entry of a tab, or the turn on screen.
    Copy(Option<(usize, Key, Part)>),
    Fold(usize, Key),
    /// The edits of a turn as a diff, perhaps at one of the files.
    Edits(Option<(usize, Key, Option<usize>)>),
    /// Nothing for a click. It says where a menu opens.
    Row(usize, Key),
    /// Give the work to another agent: of the open tab or a row in Agents.
    HandOff,
    HandOffRow(usize),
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
    id: "conversation.read",
    name: "Read conversation",
    place: Place::Window,
    bindings: &[char('m')],
    help: HelpRow::Own,
    action: |app| conversation(app).map(|_| Action::Read(ReadAction::Open)),
    available: |app| conversation(app).is_some(),
};
pub const FIND: Command = Command {
    id: "conversation.find",
    name: "Find in conversation",
    place: Place::Conversation,
    bindings: &[ctrl('f')],
    help: HelpRow::Row(
        &[
            "conversation.find",
            "conversation.copy",
            "conversation.unfold",
        ],
        "Conversation: find / copy / unfold",
    ),
    action: |app| reading(app).then_some(Action::Read(ReadAction::Search)),
    available: reading,
};
pub const PREVIOUS: Command = Command {
    id: "conversation.previous",
    name: "Your previous message",
    place: Place::Conversation,
    bindings: &[char('{')],
    help: HelpRow::Row(
        &["conversation.previous", "conversation.next"],
        "Conversation: your previous / next message",
    ),
    action: |app| reading(app).then_some(Action::Read(ReadAction::User(true))),
    available: reading,
};
pub const NEXT: Command = Command {
    id: "conversation.next",
    name: "Your next message",
    place: Place::Conversation,
    bindings: &[char('}')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::User(false))),
    available: reading,
};
pub const COPY: Command = Command {
    id: "conversation.copy",
    name: "Copy turn",
    place: Place::Conversation,
    bindings: &[char('y')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::Copy(None))),
    available: reading,
};
pub const UNFOLD: Command = Command {
    id: "conversation.unfold",
    name: "Unfold tools and thinking",
    place: Place::Conversation,
    bindings: &[char('z')],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::FoldAll)),
    available: reading,
};

pub const EDITS: Command = Command {
    id: "conversation.edits",
    name: "Changes of this turn",
    place: crate::keys::Place::Conversation,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| reading(app).then_some(Action::Read(ReadAction::Edits(None))),
    available: reading,
};
pub const HAND_OFF: Command = Command {
    id: "conversation.hand-off",
    name: "Hand off to another agent…",
    place: crate::keys::Place::Conversation,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| open(app).map(|_| Action::Read(ReadAction::HandOff)),
    available: |app| open(app).is_some(),
};

/// The conversation in the active tab, live or past.
fn open(app: &App) -> Option<crate::workspace::Record> {
    match app.current().page()? {
        Page::Conversation(record) => record.readable().is_some().then(|| record.clone()),
        _ => conversation(app),
    }
}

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
            Self::Copy(None) => app.copy_part(app.current().active, None)?,
            Self::Copy(Some((i, key, part))) => app.copy_part(Some(i), Some((key, part)))?,
            Self::Edits(None) => app.open_edits(app.current().active, None, None)?,
            Self::Edits(Some((i, key, file))) => app.open_edits(Some(i), Some(key), file)?,
            Self::HandOff => {
                let record = open(app).ok_or("There is no conversation that slc can read here")?;
                app.hand_off(&record)?;
            }
            Self::HandOffRow(i) => {
                let w = app.current();
                let record = match w.agent_page(i) {
                    Some(Page::Conversation(record)) => Some(record),
                    _ => w.sessions.get(i).and_then(Session::record),
                };
                app.hand_off(&record.ok_or("This session reported no conversation")?)?;
            }
            Self::User(back) => app.with_view(None, |view| view.user(back)),
            Self::FoldAll => app.with_view(None, View::fold_all),
            Self::Fold(i, key) => app.with_view(Some(i), |view| view.fold(key)),
            Self::Latest(i) => app.with_view(Some(i), View::latest),
            // The search line handles its buttons.
            Self::Find(_) | Self::Row(..) => {}
        }
        Ok(())
    }
}

impl App {
    /// Open the record in the tab that already shows it, or in a new one.
    pub fn read(&mut self, record: crate::workspace::Record) -> Result<(), String> {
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

    fn hand_off(&mut self, record: &crate::workspace::Record) -> Result<(), String> {
        let dialog = Handoff::open(&self.current().tree, record);
        self.overlay
            .open(dialog.ok_or("slc cannot read the record of this conversation")?);
        Ok(())
    }

    fn open_edits(
        &mut self,
        index: Option<usize>,
        key: Option<Key>,
        file: Option<usize>,
    ) -> Result<(), String> {
        let page = index.and_then(|i| self.current().tabs.get(i));
        let Some(Page::Conversation(record)) = page.map(|t| &t.page) else {
            return Ok(());
        };
        let from = record.readable();
        let from = from.ok_or("slc cannot read the record of this conversation")?;
        let Some(view) = self.transcripts.get(&from.0) else {
            return Ok(());
        };
        let (turn, file) = view.edits(key, file, from)?;
        if let Some(path) = file {
            let root = &self.current().tree.root;
            let path = path.strip_prefix(root).map(Into::into).unwrap_or(path);
            self.diffs.go = Some((Target::Turn(turn.clone()), Go::File(path)));
        }
        self.remember();
        self.open_page(Page::Turn(turn));
        self.focus_right = false;
        self.load()
    }

    fn copy_part(&mut self, index: Option<usize>, part: Option<(Key, Part)>) -> Result<(), String> {
        let path = index.and_then(|i| self.record_at(i));
        let Some(view) = path.and_then(|path| self.transcripts.get_mut(&path)) else {
            return Ok(());
        };
        let (text, name) = match part {
            Some((key, part)) => view.part(key, part)?,
            None => (view.turn(None)?, "the turn"),
        };
        crate::context_menu::copy_bytes(text.as_bytes())?;
        view.note = Some(format!("Copied {name}"));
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
        Kind::of(self.resume.as_deref(), self.transcript.as_deref())
    }
}
