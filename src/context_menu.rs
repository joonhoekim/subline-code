//! Menus borrow the workbench's hit targets. Recheck them before dispatch because
//! session exits, file watches and Git refreshes can move rows under a menu.
use crate::app::{
    AgentAction, BranchAction, ChangeAction, CommitAction, ExplorerAction, FileAction, ForgeAction,
    HistoryAction, ListingAction, ProjectAction, QuickAction, ReadAction, ResourceAction,
    ReviewAction, RoomAction, SearchAction, SelectionAction, SessionAction, TabAction, ToolAction,
    ViewAction, WorktreeAction, command, explorer::Verb,
};
use crate::{Action, App, Page, Panel, Worktree, files::Preview, theme};
use crate::{
    overlay::{Flow, Overlay},
    ui::{ClearOverlay, Layout},
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Style, Stylize},
    widgets::{Block, Paragraph},
};
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Close {
    Selected,
    Others,
    Right,
    All,
}

#[derive(PartialEq)]
enum Item {
    Run(Action),
    CloseTabs(usize, Close),
    Range(usize),
    /// A path of the tree of files, and whether it is a folder.
    Explore(Verb, PathBuf, bool),
    Shell(usize),
    Launch(usize),
    SearchBelow(PathBuf),
    Copy(PathBuf),
    Save(PathBuf),
}

#[derive(PartialEq)]
struct TabScope {
    visible: usize,
    indices: Vec<usize>,
    selected: BTreeSet<usize>,
    active: Option<usize>,
    anchor: Option<usize>,
}

impl TabScope {
    fn new(w: &Worktree, index: usize) -> Option<Self> {
        let visible = w.tabs.get(index)?.group;
        let indices = w.group_tabs(index);
        let selected = if w.marked.contains(&index) {
            indices
                .iter()
                .copied()
                .filter(|i| w.marked.contains(i))
                .collect()
        } else {
            BTreeSet::from([index])
        };
        Some(Self {
            visible,
            indices,
            selected,
            active: w.active,
            anchor: w.anchor,
        })
    }
}

#[derive(Default, PartialEq)]
struct Choices {
    root: PathBuf,
    pages: Vec<Page>,
    tabs: Option<TabScope>,
    /// Every item names its path. Rows that move under the menu do not matter.
    paths: bool,
    rows: Vec<(String, Item)>,
}

pub struct Menu {
    origin: Position,
    choices: Choices,
    area: Rect,
    hover: Option<usize>,
    /// The first item on screen, where the window is too low for all.
    first: usize,
}

impl Menu {
    fn row(&self, p: Position) -> Option<usize> {
        let inner = self.area.inner(ratatui::layout::Margin::new(1, 1));
        inner
            .contains(p)
            .then(|| self.first + (p.y - inner.y) as usize)
    }

    fn height(&self) -> usize {
        usize::from(self.area.height.saturating_sub(2)).max(1)
    }

    fn scroll(&mut self, delta: isize) {
        let last = self.choices.rows.len().saturating_sub(self.height());
        self.first = self.first.saturating_add_signed(delta).min(last);
    }

    fn step(&mut self, next: usize) {
        self.hover = Some(next);
        let least = (next + 1).saturating_sub(self.height());
        self.first = self.first.clamp(least, next);
    }

    fn render(&self, f: &mut Frame) {
        let t = theme::get();
        f.render_widget(ClearOverlay, self.area);
        f.render_widget(
            Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::new().fg(t.muted))
                .bg(t.side),
            self.area,
        );
        let inner = self.area.inner(ratatui::layout::Margin::new(1, 1));
        let rows = self.choices.rows.iter().enumerate().skip(self.first);
        for (r, (i, (label, _))) in inner.rows().zip(rows) {
            let style = if self.hover == Some(i) {
                Style::new().bg(t.selected).fg(t.mint).bold()
            } else {
                Style::new().fg(t.text)
            };
            f.render_widget(Paragraph::new(format!(" {label}")).style(style), r);
        }
        let (count, end) = (self.choices.rows.len(), self.first + self.height());
        let corner = |y| Rect::new(self.area.right().saturating_sub(3), y, 1, 1);
        for (more, mark, y) in [
            (self.first > 0, "↑", self.area.y),
            (end < count, "↓", self.area.bottom().saturating_sub(1)),
        ] {
            if more {
                f.render_widget(ratatui::text::Span::from(mark).fg(t.mint), corner(y));
            }
        }
    }
}

impl App {
    pub fn mark_tab(&mut self, index: usize, range: bool) -> Result<(), String> {
        self.remember();
        self.focus_right = false;
        self.current_mut().mark(index, range);
        self.load()
    }

    pub fn close_tabs(&mut self, index: usize, how: Close) -> Result<(), String> {
        self.remember();
        let w = self.current_mut();
        let Some(scope) = TabScope::new(w, index) else {
            return Ok(());
        };
        let mut closing = scope.indices;
        closing.retain(|i| match how {
            Close::Selected => scope.selected.contains(i),
            Close::Others => !scope.selected.contains(i),
            Close::Right => *i > index,
            Close::All => true,
        });
        let count = closing.len();
        closing.retain(|&i| !w.tabs[i].pinned);
        if closing.is_empty() && count > 0 {
            return Err(match count {
                1 => "This tab is pinned. Unpin it in its menu to close it.".into(),
                _ => "These tabs are pinned. Unpin them in their menus to close them.".into(),
            });
        }
        let changes_active = w.active.is_some_and(|i| closing.contains(&i));
        let mut regroup = false;
        for i in closing.into_iter().rev() {
            regroup |= matches!(w.tabs[i].page, Page::Terminal(_));
            w.put_away(i);
        }
        if regroup {
            self.regroup();
        }
        if changes_active {
            self.load()
        } else {
            self.prepare_panes();
            Ok(())
        }
    }

    /// What both lists of sessions offer for a running one.
    fn session_menu(&self, id: u64) -> Vec<(&'static str, Action)> {
        let mut rows = vec![("Open session", Action::Sessions(SessionAction::Open(id)))];
        // These find the record by its row in the list of agents.
        let sessions = &self.trees[self.selected].sessions;
        if let Some(i) = sessions.iter().position(|s| s.id == id)
            && let Some(record) = sessions[i].record()
            && record.readable().is_some()
        {
            use command::transcript::{HAND_OFF, READ};
            rows.push((READ.name, Action::Read(ReadAction::OpenRow(i))));
            rows.push((HAND_OFF.name, Action::Read(ReadAction::HandOffRow(i))));
        }
        let end = Action::Sessions(SessionAction::End(id));
        rows.push((command::sessions::END.name, end));
        rows
    }

    fn choices(&self, at: Position) -> Option<Choices> {
        let w = self.trees.get(self.selected)?;
        let mut pages = vec![];
        let mut tabs = None;
        let mut paths = false;
        let mut rows = vec![];
        let mut add = |label: &str, item| rows.push((label.to_owned(), item));
        use Item::*;
        match self.layout.hit(at) {
            Some(
                action @ (Action::Tabs(TabAction::Select(_))
                | Action::Tabs(TabAction::Close(_))
                | Action::Tabs(TabAction::CloseActive)),
            ) => {
                let i = match action {
                    Action::Tabs(TabAction::Select(i)) | Action::Tabs(TabAction::Close(i)) => i,
                    _ => w.active?,
                };
                let scope = TabScope::new(w, i)?;
                let count = scope.selected.len();
                if count > 1 {
                    add(
                        &format!("Close {count} selected tabs"),
                        CloseTabs(i, Close::Selected),
                    );
                } else {
                    add(command::tabs::CLOSE.name, CloseTabs(i, Close::Selected));
                }
                if count < scope.indices.len() {
                    add("Close other tabs", CloseTabs(i, Close::Others));
                }
                if scope.indices.last() != Some(&i) {
                    add("Close tabs to the right", CloseTabs(i, Close::Right));
                }
                if scope.indices.len() > 1 {
                    add("Close all tabs", CloseTabs(i, Close::All));
                }
                let pin = if w.tabs[i].pinned {
                    "Unpin tab"
                } else {
                    command::tabs::PIN.name
                };
                add(pin, Run(Action::Tabs(TabAction::Pin(i))));
                add(
                    command::tabs::NAME.name,
                    Run(Action::Tabs(TabAction::Name(i))),
                );
                if w.has_closed() {
                    add(
                        command::tabs::REOPEN.name,
                        Run(Action::Tabs(TabAction::Reopen)),
                    );
                }
                if scope.visible != i {
                    add("Select range to here", Range(i));
                }
                tabs = Some(scope);
                if let Page::Terminal(id) = w.tabs[i].page {
                    if command::room::can(self, id) {
                        add(
                            command::room::title(self, id),
                            Run(Action::Room(RoomAction::Continue(id))),
                        );
                    }
                    let end = Action::Sessions(SessionAction::End(id));
                    add(command::sessions::END.name, Run(end));
                }
                if let Page::File(path) = &w.tabs[i].page {
                    add(
                        command::files::EDIT.name,
                        Run(Action::Files(FileAction::Edit(i))),
                    );
                    let picture = |file: &Preview| file.picture().is_some();
                    if !self.file_preview(i).is_some_and(picture) {
                        add(
                            command::review::NOTE.name,
                            Run(Action::Review(ReviewAction::Note(i))),
                        );
                    }
                    add("Save snapshot", Save(path.clone()));
                    add("Copy path", Copy(path.clone()));
                    add(
                        command::explorer::COPY_RELATIVE.name,
                        Explore(Verb::CopyRelative, path.clone(), false),
                    );
                    if self.file_preview(i).is_none_or(Preview::has_lines) {
                        add(
                            command::files::COPY_PLACE.name,
                            Run(Action::Files(FileAction::CopyPlace(i))),
                        );
                    }
                    add(
                        command::explorer::REVEAL.name,
                        Run(Action::Explorer(ExplorerAction::Reveal(i))),
                    );
                }
            }
            Some(Action::View(ViewAction::Open(i))) => match w.panel {
                Panel::Files => {
                    let (path, directory, _) = w.files.entry_at(i)?;
                    paths = true;
                    for (label, verb) in self.explorer_menu(path, directory) {
                        add(label, Explore(verb, path.into(), directory));
                    }
                    if directory {
                        add("Search in folder", SearchBelow(path.into()));
                    } else {
                        add("Save snapshot", Save(path.into()));
                    }
                }
                Panel::Changes => {
                    let key = &w.changes.items.get(i)?.key;
                    pages.push(Page::Diff(key.clone()));
                    add("Open diff", Run(Action::View(ViewAction::Open(i))));
                    if key.kind == crate::changes::Kind::Conflicts {
                        add(
                            "Resolve conflict",
                            Run(Action::Branch(BranchAction::Conflict(i))),
                        );
                    }
                    let line = w.change_rows().selected(i)?;
                    for (label, action) in self.staging_menu(line) {
                        add(&label, Run(action));
                    }
                    let history = Action::History(HistoryAction::Changed(i));
                    add(command::history::FILE.name, Run(history));
                    add("Copy path", Copy(w.tree.root.join(&key.path)));
                    add(
                        if w.change_tree {
                            "Show list"
                        } else {
                            "Show tree"
                        },
                        Run(Action::Changes(ChangeAction::Tree(!w.change_tree))),
                    );
                }
                Panel::Agents => {
                    pages.push(w.agent_page(i)?);
                    match w.agent_page(i)? {
                        Page::Terminal(id) => {
                            for (label, action) in self.session_menu(id) {
                                add(label, Run(action));
                            }
                        }
                        Page::Conversation(record) => {
                            add("Open conversation", Run(Action::View(ViewAction::Open(i))));
                            if record.readable().is_some() {
                                add(
                                    command::transcript::HAND_OFF.name,
                                    Run(Action::Read(ReadAction::HandOffRow(i))),
                                );
                            }
                        }
                        _ => {}
                    }
                    if let Some(Page::Conversation(record)) = w.agent_page(i) {
                        add(
                            match self.resumes_unasked(&record) {
                                true => "Resume · NEVER ASKS PERMISSION",
                                false => command::agents::RESUME.name,
                            },
                            Run(Action::Agents(AgentAction::ResumeRow(i))),
                        );
                    }
                    add(
                        command::sessions::NEW.name,
                        Run(Action::Sessions(SessionAction::New)),
                    );
                    add(
                        command::resources::SHOW.name,
                        Run(Action::Resources(ResourceAction::Show)),
                    );
                }
            },
            Some(Action::Read(
                ReadAction::Row(tab, key)
                | ReadAction::Fold(tab, key)
                | ReadAction::Copy(Some((tab, key, _)))
                | ReadAction::Edits(Some((tab, key, _))),
            )) => {
                let page = &w.tabs.get(tab)?.page;
                let Page::Conversation(record) = page else {
                    return None;
                };
                let view = self.transcripts.get(&record.readable()?.0)?;
                pages.push(page.clone());
                for (label, action) in view.menu(tab, key) {
                    add(label, Run(Action::Read(action)));
                }
            }
            Some(Action::Review(action)) => {
                let (tab, row) = match action {
                    ReviewAction::Point(tab, row, _) => (tab, Some(row)),
                    ReviewAction::Menu(tab) => (tab, None),
                    _ => return None,
                };
                pages.push(w.tabs.get(tab)?.page.clone());
                for (label, action) in self.diff_menu(tab, row) {
                    add(label, Run(action));
                }
            }
            Some(Action::History(HistoryAction::Row(_))) => {
                for (label, action) in [
                    ("Show changes", HistoryAction::Open),
                    ("Show message", HistoryAction::Message),
                    ("Copy commit ID", HistoryAction::Copy),
                    ("New worktree from here…", HistoryAction::Worktree),
                ] {
                    add(label, Run(Action::History(action)));
                }
            }
            Some(Action::Changes(ChangeAction::Fold(line))) => {
                let row = w.change_rows().lines.get(line)?;
                if self.section(line).is_some() {
                    add(
                        "Review all",
                        Run(Action::Review(ReviewAction::Section(line))),
                    );
                }
                pages.push(Page::Diff(w.changes.items.get(row.index)?.key.clone()));
                add(
                    if row.folded { "Expand" } else { "Collapse" },
                    Run(Action::Changes(ChangeAction::Fold(line))),
                );
                for (label, action) in self.staging_menu(line) {
                    add(&label, Run(action));
                }
                let filter = Action::Changes(ChangeAction::Filter);
                add("Filter files…", Run(filter));
                if let Some(group) = w.change_rows().repo(line) {
                    let open = CommitAction::Open(Some(group));
                    add("Write a commit", Run(Action::Commit(open)));
                }
                if command::branch::has_branch(w) {
                    let group = w.change_rows().repo(line);
                    let open = BranchAction::Open(group);
                    add(command::branch::OPEN.name, Run(Action::Branch(open)));
                }
                add(
                    if w.change_tree {
                        "Show list"
                    } else {
                        "Show tree"
                    },
                    Run(Action::Changes(ChangeAction::Tree(!w.change_tree))),
                );
                add(
                    command::worktrees::REFRESH.name,
                    Run(Action::Worktrees(WorktreeAction::Refresh)),
                );
            }
            Some(Action::Projects(ProjectAction::Fold(i))) => {
                let tree = &self.trees.get(i)?.tree;
                add(
                    if self.collapsed.contains(&tree.project) {
                        "Expand project"
                    } else {
                        "Collapse project"
                    },
                    Run(Action::Projects(ProjectAction::Fold(i))),
                );
                if tree.git {
                    add(
                        command::worktrees::ADD.name,
                        Run(Action::Worktrees(WorktreeAction::Add(i))),
                    );
                }
                if tree.git {
                    add(
                        command::projects::SETTINGS.name,
                        Run(Action::Projects(ProjectAction::Settings(i))),
                    );
                }
                for (label, delta) in [("Move up", -1), ("Move down", 1)] {
                    let first = tree.folder.is_none() && self.own_order();
                    if first && self.beside_row(i, delta, true).is_some() {
                        let action = ListingAction::MoveProject(i, delta);
                        add(label, Run(Action::Listing(action)));
                    }
                }
                add(command::automations::OPEN.name, Run(Action::Automations));
                add("Copy path", Copy(tree.project.clone()));
                if self.shared && self.paths.contains(&tree.project) {
                    add(
                        command::projects::REMOVE.name,
                        Run(Action::Projects(ProjectAction::Remove(i))),
                    );
                }
            }
            Some(Action::Worktrees(WorktreeAction::Switch(i)))
                if self.listing.marked.len() > 1
                    && self.listing.marked.contains(self.roots.get(i)?) =>
            {
                for (label, action) in self.marked_menu() {
                    add(&label, Run(action));
                }
            }
            Some(Action::Worktrees(WorktreeAction::Switch(i))) => {
                let tree = &self.trees.get(i)?.tree;
                add(
                    "Open worktree",
                    Run(Action::Worktrees(WorktreeAction::Switch(i))),
                );
                add("New session here", Launch(i));
                add("New shell here", Shell(i));
                if tree.git {
                    add(
                        command::worktrees::ADD.name,
                        Run(Action::Worktrees(WorktreeAction::Add(i))),
                    );
                    add(
                        command::forge::PULL.name,
                        Run(Action::Forge(ForgeAction::PullOf(i))),
                    );
                    if i == self.selected {
                        add(
                            crate::app::requests::LIST.name,
                            Run(Action::Request(crate::app::RequestAction::List)),
                        );
                    }
                }
                if tree.git {
                    add(
                        command::worktrees::SETUP.name,
                        Run(Action::Worktrees(WorktreeAction::Setup(i))),
                    );
                }
                add(
                    command::worktrees::NAME.name,
                    Run(Action::Worktrees(WorktreeAction::Name(i))),
                );
                let unread = self.need(i) == crate::listing::Need::New;
                let label = if unread {
                    "Mark as read"
                } else {
                    command::listing::UNREAD.name
                };
                let action = ListingAction::Unread(i, !unread);
                add(label, Run(Action::Listing(action)));
                add(
                    command::listing::MARK.name,
                    Run(Action::Listing(ListingAction::Mark(i))),
                );
                for (label, delta) in [("Move up", -1), ("Move down", 1)] {
                    if self.own_order() && self.beside_row(i, delta, false).is_some() {
                        let action = ListingAction::Move(i, delta);
                        add(label, Run(Action::Listing(action)));
                    }
                }
                add("Copy path", Copy(tree.root.clone()));
                if command::worktrees::linked(tree) {
                    add(
                        command::worktrees::REMOVE.name,
                        Run(Action::Worktrees(WorktreeAction::Remove(i))),
                    );
                }
            }
            Some(Action::Sessions(SessionAction::Open(id))) => {
                let owner = self.trees.iter().position(|w| w.session(id).is_some())?;
                for (label, action) in self.session_menu(id) {
                    add(label, Run(action));
                }
                add("New shell here", Shell(owner));
            }
            None if let Some(tab) = self.file_at(at) => {
                pages.push(w.tabs.get(tab)?.page.clone());
                if self.selection(tab).is_some() {
                    use SelectionAction::{Copy, Send};
                    for (name, action) in [
                        (command::selection::COPY.name, Copy(tab)),
                        (command::selection::SEND.name, Send(tab)),
                    ] {
                        add(name, Run(Action::Selection(action)));
                    }
                }
                add(
                    command::review::NOTE.name,
                    Run(Action::Review(ReviewAction::Note(tab))),
                );
                add(
                    command::files::EDIT.name,
                    Run(Action::Files(FileAction::Edit(tab))),
                );
                if self.file_preview(tab).is_some_and(Preview::has_lines) {
                    let place = Action::Files(FileAction::CopyPlace(tab));
                    add(command::files::COPY_PLACE.name, Run(place));
                }
                let reveal = Action::Explorer(ExplorerAction::Reveal(tab));
                add(command::explorer::REVEAL.name, Run(reveal));
            }
            None | Some(Action::Explorer(ExplorerAction::New)) if self.in_explorer(at) => {
                paths = true;
                let root = w.files.root();
                for (label, verb) in self.explorer_menu(root, true) {
                    add(label, Explore(verb, root.into(), true));
                }
            }
            _ => {
                let pane = self.layout.tab_strip(at)?;
                add(
                    command::agents::LAUNCH.name,
                    Run(pane.map_or(Action::Agents(AgentAction::Launch), |i| {
                        Action::Agents(AgentAction::LaunchIn(i))
                    })),
                );
                add(
                    command::sessions::NEW.name,
                    Run(pane.map_or(Action::Sessions(SessionAction::New), |i| {
                        Action::Sessions(SessionAction::NewIn(i))
                    })),
                );
                add(
                    command::quick::QUICK.name,
                    Run(Action::Quick(QuickAction::Open)),
                );
                add(
                    command::files::OPEN.name,
                    Run(Action::Files(FileAction::Open)),
                );
                add(
                    command::search::SHOW.name,
                    Run(Action::Search(SearchAction::Show)),
                );
                add(command::general::SAVED.name, Run(Action::Saved));
                for (i, tool) in self.tools.list.iter().enumerate() {
                    add(
                        &format!("Open {}", tool.name),
                        Run(Action::Tools(ToolAction::Launch(i))),
                    );
                }
                // In the overview, a combined strip identifies a pane only if there is one.
                let target = pane.or(w.active).or_else(|| {
                    let group = w.tabs.first()?.group;
                    w.tabs.iter().all(|t| t.group == group).then_some(group)
                });
                if let Some(i) = target {
                    tabs = Some(TabScope::new(w, i)?);
                    add("Close all tabs", CloseTabs(i, Close::All));
                }
            }
        }
        if let Some(scope) = &tabs {
            pages.extend(scope.indices.iter().map(|&i| w.tabs[i].page.clone()));
        }
        Some(Choices {
            root: w.tree.root.clone(),
            pages,
            tabs,
            paths,
            rows,
        })
    }

    /// The tab whose file is drawn at a position.
    pub fn file_at(&self, at: Position) -> Option<usize> {
        let pane = self.layout.geometry.at(at)?;
        let inside = pane.body().contains(at);
        (inside && self.file_preview(pane.tab).is_some()).then_some(pane.tab)
    }

    pub fn open_menu(&mut self, origin: Position) {
        let Some(choices) = self.choices(origin) else {
            return;
        };
        self.show_menu(origin, choices);
    }

    /// What can be chosen for the list of worktrees, below its button.
    pub fn open_arrange_menu(&mut self) {
        let Some(w) = self.trees.get(self.selected) else {
            return;
        };
        let rows = self.arrange_menu().into_iter();
        let choices = Choices {
            root: w.tree.root.clone(),
            paths: true,
            rows: rows
                .map(|(name, action)| (name, Item::Run(action)))
                .collect(),
            ..Choices::default()
        };
        let button = |action: &Action| *action == Action::Listing(ListingAction::Menu);
        let mut targets = self.layout.targets.iter();
        let origin = targets.find(|(_, action)| button(action));
        let origin = origin.map_or(Position::new(0, 1), |(area, _)| {
            Position::new(area.x, area.y + 1)
        });
        self.show_menu(origin, choices);
    }

    fn show_menu(&mut self, origin: Position, choices: Choices) {
        let a = self.layout.screen;
        let width = (choices
            .rows
            .iter()
            .map(|(s, _)| s.chars().count())
            .max()
            .unwrap_or(0) as u16
            + 4)
        .min(a.width);
        let height = (choices.rows.len() as u16 + 2).min(a.height);
        let area = Rect::new(
            origin.x.min(a.right() - width),
            origin.y.min(a.bottom() - height),
            width,
            height,
        );
        self.overlay.open(Menu {
            origin,
            choices,
            area,
            hover: None,
            first: 0,
        });
    }

    fn choose(&mut self, origin: Position, mut choices: Choices, i: usize) -> Result<bool, String> {
        let same = if choices.paths {
            // The menu of one worktree must not act on another.
            self.current().tree.root == choices.root
        } else {
            self.choices(origin).as_ref() == Some(&choices)
        };
        if !same {
            return Ok(true);
        }
        match choices.rows.remove(i).1 {
            Item::Run(action) => return self.act(action),
            Item::CloseTabs(i, how) => self.close_tabs(i, how)?,
            Item::Range(i) => self.mark_tab(i, true)?,
            Item::Explore(verb, path, directory) => {
                self.leave_terminal();
                self.explore(verb, &path, directory)?;
            }
            Item::Shell(i) => {
                self.switch(i)?;
                return self.act(Action::Sessions(SessionAction::New));
            }
            Item::Launch(i) => {
                self.switch(i)?;
                return self.act(Action::Agents(AgentAction::Launch));
            }
            Item::Save(path) => self.overlay.open(
                crate::saved::Browser::capture(&self.current().tree, &path)
                    .map_err(|e| crate::sessions::clean(&e.to_string()))?,
            ),
            Item::SearchBelow(path) => self.search_below(&path)?,
            Item::Copy(path) => copy_path(&path)?,
        }
        Ok(true)
    }
}

impl Overlay for Menu {
    fn draw(&self, f: &mut Frame, _: &mut Layout, _: &App) {
        self.render(f);
    }

    fn event(&mut self, _: &mut App, event: Event) -> Result<Flow, String> {
        let n = self.choices.rows.len();
        let selected = match event {
            Event::Mouse(m) => {
                let p = Position::new(m.column, m.row);
                match m.kind {
                    MouseEventKind::Down(MouseButton::Right) => {
                        return Ok(Flow::then(move |app| {
                            app.open_menu(p);
                            Ok(true)
                        }));
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        let Some(i) = self.row(p) else {
                            return Ok(Flow::Close);
                        };
                        Some(i)
                    }
                    MouseEventKind::Moved => {
                        self.hover = self.row(p);
                        None
                    }
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                        let up = m.kind == MouseEventKind::ScrollUp;
                        self.scroll(if up { -1 } else { 1 });
                        self.hover = self.row(p);
                        None
                    }
                    _ => None,
                }
            }
            Event::Key(k) => match k.code {
                Key::Esc => return Ok(Flow::Close),
                Key::Down => {
                    self.step(self.hover.map_or(0, |i| (i + 1) % n));
                    None
                }
                Key::Up => {
                    self.step((self.hover.unwrap_or(0) + n - 1) % n);
                    None
                }
                Key::Enter => self.hover,
                _ => None,
            },
            _ => None,
        };
        let Some(i) = selected else {
            return Ok(Flow::Stay);
        };
        let origin = self.origin;
        let choices = std::mem::take(&mut self.choices);
        Ok(Flow::then(move |app| app.choose(origin, choices, i)))
    }

    fn resized(&mut self, _: &mut App) -> Flow {
        Flow::Close
    }

    fn follows_pointer(&self) -> bool {
        true
    }

    fn hides_feedback(&self) -> bool {
        true
    }
}

fn copy_path(path: &Path) -> Result<(), String> {
    copy_bytes(path.as_os_str().as_encoded_bytes())
}

pub(crate) fn copy_bytes(bytes: &[u8]) -> Result<(), String> {
    let (cmd, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("pbcopy", &[])
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        ("wl-copy", &[])
    } else {
        ("xclip", &["-selection", "clipboard"])
    };
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{cmd} · {e}"))?;
    let result = child.stdin.take().unwrap().write_all(bytes);
    let status = child.wait().map_err(|e| e.to_string())?;
    if result.is_err() || !status.success() {
        return Err(format!("{cmd} could not copy to the clipboard"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
