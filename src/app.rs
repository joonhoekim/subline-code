//! The window's state, divided into areas. Each area has a file with its
//! actions, its commands and what they do.
pub mod agents;
pub mod automations;
pub mod before;
pub mod blame;
pub mod branch;
mod changes;
pub mod commands;
pub mod commit;
pub mod decisions;
pub mod explorer;
pub mod files;
pub mod forge;
pub mod history;
pub mod incoming;
mod input;
pub mod instructions;
pub mod links;
pub mod listing;
pub mod past;
pub mod projects;
pub mod quick;
pub mod requests;
pub mod resources;
pub mod review;
pub mod room;
mod run;
pub mod search;
pub mod selection;
pub mod sessions;
pub mod staging;
pub mod tabs;
pub mod tools;
pub mod transcript;
pub mod view;
pub mod worktrees;

pub use crate::jump::JumpAction;
pub use agents::AgentAction;
pub use before::BeforeAction;
pub use blame::BlameAction;
pub use branch::BranchAction;
pub use changes::ChangeAction;
pub use commands::{Command, HelpRow, help};
pub use commit::CommitAction;
pub use decisions::DecisionAction;
pub use explorer::ExplorerAction;
pub use files::FileAction;
pub use forge::ForgeAction;
pub use history::HistoryAction;
pub use incoming::IncomingAction;
pub use instructions::HandAction;
pub use listing::ListingAction;
pub use past::PastAction;
pub use projects::ProjectAction;
pub use quick::QuickAction;
pub use requests::RequestAction;
pub use resources::ResourceAction;
pub use review::ReviewAction;
pub use room::RoomAction;
pub use run::run;
pub use search::SearchAction;
pub use selection::SelectionAction;
pub use sessions::SessionAction;
pub use staging::StagingAction;
pub use tabs::{TabAction, tab_name};
pub use tools::ToolAction;
pub use transcript::{Part, ReadAction};
pub use view::ViewAction;
pub use worktrees::WorktreeAction;

/// The commands of each area, for menus, buttons and the help page.
pub mod command {
    pub use super::commands::general;
    pub use super::{
        agents, automations, before, blame, branch, commit, explorer, files, forge, history,
        instructions, listing, projects, quick, resources, review, room, search, selection,
        sessions, tabs, tools, transcript, view, worktrees,
    };
}

use crate::keys::{Binding, Place, alt_key, char, ctrl};
use crate::{
    add, catalog, context_menu, diff, dock, editor, find, keys,
    live::{self, Live},
    notes, overlay, panes, picker, pointer,
    project_settings::Stores,
    quick_open, registry, saved,
    sessions::{Session, clean},
    settings, theme, ui, usage, viewport,
    workspace::{self, Page, Panel, Worktree},
};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers, MouseButton, MouseEventKind};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

/// What a click, a key or a menu can ask for. An area adds one variant with
/// its own actions and one line in each match below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Projects(ProjectAction),
    Worktrees(WorktreeAction),
    Listing(ListingAction),
    Sessions(SessionAction),
    Agents(AgentAction),
    Before(BeforeAction),
    Quick(QuickAction),
    Read(ReadAction),
    Past(PastAction),
    Files(FileAction),
    Explorer(ExplorerAction),
    Changes(ChangeAction),
    Review(ReviewAction),
    Selection(SelectionAction),
    Staging(StagingAction),
    Commit(CommitAction),
    Hand(HandAction),
    Branch(BranchAction),
    Search(SearchAction),
    History(HistoryAction),
    Blame(BlameAction),
    Tabs(TabAction),
    View(ViewAction),
    Tools(ToolAction),
    Incoming(IncomingAction),
    Jump(JumpAction),
    Forge(ForgeAction),
    Request(RequestAction),
    Decisions(DecisionAction),
    Resources(ResourceAction),
    Usage,
    Settings,
    Setup,
    Room(RoomAction),
    Keys,
    Automations,
    Saved,
    Help,
    Theme,
    Quit,
    // The dialogs that offer these handle them.
    Preference(settings::Control),
    Browse(saved::Choice),
    Picker(picker::Command),
    QuickOpen(quick_open::Choice),
    Input(add::Field),
    Existing(bool),
    /// One of the choices a dialog offers, by position.
    Choice(usize),
    Submit,
    Cancel,
}

impl Action {
    /// Whether a focused terminal keeps the keyboard and a shell that is
    /// starting still opens. Other actions take the focus away first.
    fn keeps_terminal(self) -> bool {
        match self {
            Action::Projects(a) => a.keeps_terminal(),
            Action::Listing(a) => a.keeps_terminal(),
            Action::Sessions(a) => a.keeps_terminal(),
            Action::Agents(a) => a.keeps_terminal(),
            Action::Files(a) => a.keeps_terminal(),
            Action::Explorer(a) => a.keeps_terminal(),
            Action::Changes(a) => a.keeps_terminal(),
            Action::Review(a) => a.keeps_terminal(),
            Action::Staging(a) => a.keeps_terminal(),
            Action::Commit(a) => a.keeps_terminal(),
            Action::Hand(a) => matches!(a, HandAction::DraftMessage(_)),
            Action::Branch(a) => a.keeps_terminal(),
            Action::Tabs(a) => a.keeps_terminal(),
            Action::View(a) => a.keeps_terminal(),
            Action::Incoming(a) => a == IncomingAction::Dismiss,
            // Esc returns to the terminal that had the keyboard.
            Action::Jump(_) => true,
            Action::Forge(a) => a.keeps_terminal(),
            Action::Request(a) => a.keeps_terminal(),
            Action::Tools(_)
            | Action::Decisions(_)
            | Action::Quick(_)
            | Action::Usage
            | Action::Settings
            | Action::Setup
            | Action::Room(_)
            | Action::Keys
            | Action::Automations
            | Action::Saved
            | Action::Theme
            | Action::Preference(_) => true,
            _ => false,
        }
    }
}

pub struct App {
    pub motion_start: Instant,
    pub preferences: settings::Preferences,
    pub usage: usage::Usage,
    pub edit: Option<editor::Request>,
    pub find: Option<find::Find>,
    pub shared: bool,
    pub stores: Stores,
    pub interrupted: bool,
    pub interrupted_session: Option<u64>,
    pub focus_session: Option<u64>,
    pub collapsed: HashSet<PathBuf>,
    pub paths: Vec<PathBuf>,
    pub reports: Vec<Session>,
    pub workers: Vec<crate::sessions::Worker>,
    pub expanded_teams: HashSet<u64>,
    pub roots: Vec<PathBuf>,
    pub trees: Vec<Worktree>,
    pub selected: usize,
    pub workspace_view: viewport::Viewport,
    pub focus_right: bool,
    pub wide: bool,
    pub overlay: overlay::Slot,
    pub reply: sessions::Reply,
    pub error: Option<String>,
    pub offline: bool,
    /// Why, when the service runs and speaks another protocol.
    pub wrong_version: Option<Vec<String>>,
    pub live: Live,
    pub attached: bool,
    pub pending: Option<(u64, Instant)>,
    pub launches: agents::Launches,
    pub before: crate::before::Before,
    pub before_failed: bool,
    pub reopening: Option<before::Reopening>,
    /// Sessions of this daemon that ended by themselves.
    pub closed: HashSet<u64>,
    /// The loaded parts of the records in open tabs.
    pub transcripts: HashMap<PathBuf, crate::transcript::view::View>,
    pub past: crate::past::state::Past,
    /// Text on its way into a session.
    pub sending: Option<Receiver<Result<(), String>>>,
    /// Opens as a tab before the pending one does.
    pub beside: Option<u64>,
    pub starting: Option<Receiver<Result<u64, String>>>,
    pub preview_at: Instant,
    pub diffs: diff::Diffs,
    pub notes: notes::state::Notes,
    pub layout: ui::Layout,
    pub feedback: ui::Feedback,
    pub drag: Option<pointer::Drag>,
    pub tools: tools::Tools,
    pub incoming: incoming::Incoming,
    pub links: links::Links,
    pub jump: crate::jump::History,
    /// Names and notes of the worktrees, which all windows share.
    pub labels: crate::labels::Labels,
    pub listing: crate::listing::Listing,
    pub facts: crate::facts::Known,
    pub forge: crate::forge::Forge,
    pub explorer: explorer::Explorer,
    pub pictures: crate::pictures::Pictures,
    pub board: crate::decisions::Board,
    pub resources: resources::Resources,
    pub room: room::Room,
    /// The session that got the last selection.
    pub sent_to: Option<String>,
    pub staging: staging::Staging,
    pub commits: commit::Commits,
    pub hands: instructions::Hands,
    pub branches: branch::Branches,
    pub passive: HashMap<usize, panes::Passive>,
    pub widths: [Option<u16>; 2],
}

impl App {
    #[cfg(test)]
    pub fn new(paths: Vec<PathBuf>) -> io::Result<Self> {
        Self::from_paths(paths, false)
    }

    pub fn from_paths(paths: Vec<PathBuf>, shared: bool) -> io::Result<Self> {
        let trees: Vec<_> = if shared {
            crate::projects::registered(&paths)
        } else {
            crate::projects::discover(&paths)
        }
        .into_iter()
        .map(Worktree::new)
        .collect();
        let roots: Vec<_> = trees.iter().map(|w| w.tree.root.clone()).collect();
        let selected = roots
            .iter()
            .enumerate()
            .filter(|(_, p)| paths[0].starts_with(p))
            .max_by_key(|(_, p)| p.components().count())
            .map_or(0, |(i, _)| i);
        Ok(Self {
            motion_start: Instant::now(),
            usage: usage::Usage::default(),
            preferences: Default::default(),
            edit: None,
            find: None,
            shared,
            stores: Stores::user(),
            interrupted: false,
            interrupted_session: None,
            focus_session: None,
            collapsed: Default::default(),
            paths,
            reports: vec![],
            workers: vec![],
            expanded_teams: Default::default(),
            roots,
            trees,
            selected,
            workspace_view: Default::default(),
            focus_right: false,
            wide: false,
            overlay: Default::default(),
            reply: Default::default(),
            error: None,
            offline: true,
            wrong_version: None,
            live: Live::default(),
            attached: false,
            pending: None,
            launches: Default::default(),
            before: Default::default(),
            before_failed: false,
            reopening: None,
            closed: Default::default(),
            transcripts: Default::default(),
            past: Default::default(),
            sending: None,
            beside: None,
            starting: None,
            preview_at: Instant::now(),
            diffs: Default::default(),
            notes: Default::default(),
            layout: ui::Layout::default(),
            feedback: Default::default(),
            drag: None,
            tools: tools::Tools::load(),
            incoming: Default::default(),
            links: Default::default(),
            jump: Default::default(),
            labels: Default::default(),
            listing: Default::default(),
            facts: Default::default(),
            forge: Default::default(),
            explorer: Default::default(),
            pictures: Default::default(),
            board: Default::default(),
            resources: Default::default(),
            room: Default::default(),
            sent_to: None,
            staging: Default::default(),
            commits: Default::default(),
            hands: Default::default(),
            branches: Default::default(),
            passive: Default::default(),
            widths: [None; 2],
        })
    }

    pub fn current(&self) -> &Worktree {
        &self.trees[self.selected]
    }

    pub fn current_mut(&mut self) -> &mut Worktree {
        &mut self.trees[self.selected]
    }

    /// False ends the program.
    pub fn act(&mut self, action: Action) -> Result<bool, String> {
        if action.starts_shell() && (self.starting.is_some() || self.pending.is_some()) {
            return Ok(true);
        }
        if !action.keeps_terminal() {
            self.leave_terminal();
        }
        if !matches!(action, Action::Listing(_)) {
            self.listing.typing = false;
        }
        match action {
            Action::Projects(a) => a.run(self)?,
            Action::Worktrees(a) => a.run(self)?,
            Action::Listing(a) => a.run(self)?,
            Action::Sessions(a) => a.run(self)?,
            Action::Agents(a) => a.run(self)?,
            Action::Before(a) => a.run(self)?,
            Action::Quick(a) => a.run(self)?,
            Action::Read(a) => a.run(self)?,
            Action::Past(a) => a.run(self)?,
            Action::Files(a) => a.run(self)?,
            Action::Explorer(a) => a.run(self)?,
            Action::Changes(a) => a.run(self),
            Action::Review(a) => a.run(self)?,
            Action::Selection(a) => a.run(self)?,
            Action::Staging(a) => a.run(self)?,
            Action::Commit(a) => a.run(self)?,
            Action::Hand(a) => a.run(self)?,
            Action::Branch(a) => a.run(self)?,
            Action::Search(a) => a.run(self)?,
            Action::History(a) => a.run(self)?,
            Action::Blame(a) => a.run(self)?,
            Action::Tabs(a) => a.run(self)?,
            Action::View(a) => a.run(self)?,
            Action::Tools(a) => a.run(self)?,
            Action::Incoming(a) => a.run(self)?,
            Action::Jump(a) => a.run(self)?,
            Action::Forge(a) => a.run(self)?,
            Action::Request(a) => a.run(self)?,
            Action::Decisions(a) => a.run(self),
            Action::Resources(a) => a.run(self)?,
            Action::Usage => self.overlay.open(usage::Details),
            Action::Settings => self.open_settings(),
            Action::Room(action) => action.run(self)?,
            Action::Setup => self.overlay.open(crate::doctor::page::Page::open()),
            Action::Keys => self.overlay.open(keys::Page::new()),
            Action::Automations => self.open_automations()?,
            Action::Saved => {
                let project = &self.current().tree.project;
                let browser = saved::Browser::open(project).map_err(|e| clean(&e.to_string()))?;
                self.overlay.open(browser);
            }
            Action::Help => self.overlay.open(ui::Help::default()),
            Action::Theme => theme::toggle(),
            Action::Quit => return Ok(self.quit()),
            Action::Preference(_)
            | Action::Browse(_)
            | Action::Picker(_)
            | Action::QuickOpen(_)
            | Action::Input(_)
            | Action::Existing(_)
            | Action::Choice(_)
            | Action::Submit
            | Action::Cancel => {}
        }
        Ok(true)
    }

    /// Whether a thread is about to answer something the user asked for.
    pub fn waits(&self) -> bool {
        self.overlay.has(|o| o.waits())
            || self.staging.busy()
            || self.explorer.progress().is_some()
            || self.pictures.waiting()
            || self.find_waits()
            || self.links.waiting()
            || self.forge.requests.busy()
            || crate::sync::reads(self)
            || self.is_waiting()
            || (self.trees.get(self.selected)).is_some_and(|w| w.search.running())
            || self.reads_past()
    }

    pub fn tick(&mut self) -> bool {
        let searched = self.poll_search() | self.poll_histories() | self.poll_blames();
        self.poll_past();
        self.note_place();
        self.note_visit();
        self.note_looked();
        let arranged = self.poll_listing();
        let asked = self.poll_incoming() | self.poll_links() | self.poll_changes();
        self.poll_tools()
            || self.poll_requests()
            || self.poll_sending()
            || self.poll_reopening()
            || self.poll_notes()
            || self.poll_staging()
            || self.poll_explorer()
            || self.poll_pictures()
            || self.poll_commits()
            || self.poll_hands()
            || self.poll_branches()
            || self.poll_resources()
            || self.poll_overlay()
            || !self.trees.is_empty()
                && (self.poll_start() || self.poll_reply() || self.poll_terminal())
            || searched
            || asked
            || arranged
    }
}
