//! Menus borrow the workbench's hit targets. Recheck them before dispatch because
//! session exits, file watches and Git refreshes can move rows under a menu.
use crate::app::{
    AgentAction, BranchAction, ChangeAction, CommitAction, FileAction, ForgeAction, HistoryAction,
    ProjectAction, QuickAction, ReadAction, ResourceAction, ReviewAction, SearchAction,
    SelectionAction, SessionAction, TabAction, ToolAction, ViewAction, WorktreeAction, command,
};
use crate::{Action, App, Page, Panel, Worktree, theme};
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
    EditFile(usize),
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
    rows: Vec<(String, Item)>,
}

pub struct Menu {
    origin: Position,
    choices: Choices,
    area: Rect,
    hover: Option<usize>,
}

impl Menu {
    fn row(&self, p: Position) -> Option<usize> {
        let inner = self.area.inner(ratatui::layout::Margin::new(1, 1));
        inner.contains(p).then(|| (p.y - inner.y) as usize)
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
        for (i, (r, (label, _))) in inner.rows().zip(&self.choices.rows).enumerate() {
            let style = if self.hover == Some(i) {
                Style::new().bg(t.selected).fg(t.mint).bold()
            } else {
                Style::new().fg(t.text)
            };
            f.render_widget(Paragraph::new(format!(" {label}")).style(style), r);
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
        let changes_active = w.active.is_some_and(|i| closing.contains(&i));
        let mut regroup = false;
        for i in closing.into_iter().rev() {
            regroup |= matches!(w.tabs[i].page, Page::Terminal(_));
            w.close_at(i);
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

    fn choices(&self, at: Position) -> Option<Choices> {
        let w = self.trees.get(self.selected)?;
        let mut pages = vec![];
        let mut tabs = None;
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
                if scope.visible != i {
                    add("Select range to here", Range(i));
                }
                tabs = Some(scope);
                if let Page::File(path) = &w.tabs[i].page {
                    add(
                        command::files::EDIT.name,
                        Run(Action::Files(FileAction::Edit(i))),
                    );
                    add(
                        command::review::NOTE.name,
                        Run(Action::Review(ReviewAction::Note(i))),
                    );
                    add("Save snapshot", Save(path.clone()));
                    add("Copy path", Copy(path.clone()));
                }
            }
            Some(Action::View(ViewAction::Open(i))) => match w.panel {
                Panel::Files => {
                    let (path, directory, expanded) = w.files.entry_at(i)?;
                    if directory {
                        add(
                            if expanded {
                                "Collapse folder"
                            } else {
                                "Expand folder"
                            },
                            Run(Action::View(ViewAction::Open(i))),
                        );
                        add("Search in folder", SearchBelow(path.into()));
                    } else {
                        add("Open file", Run(Action::View(ViewAction::Open(i))));
                        add(command::files::EDIT.name, EditFile(i));
                        let history = Action::History(HistoryAction::Listed(i));
                        add(command::history::FILE.name, Run(history));
                        add("Save snapshot", Save(path.into()));
                    }
                    add("Copy path", Copy(path.into()));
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
                    add("Open conversation", Run(Action::View(ViewAction::Open(i))));
                    let live = w.sessions.get(i).and_then(|s| s.record());
                    if live.as_ref().is_some_and(|r| r.readable().is_some()) {
                        add(
                            command::transcript::READ.name,
                            Run(Action::Read(ReadAction::OpenRow(i))),
                        );
                    }
                    let past = match w.agent_page(i) {
                        Some(Page::Conversation(record)) => record.readable(),
                        _ => live.and_then(|r| r.readable()),
                    };
                    if past.is_some() {
                        add(
                            command::transcript::HAND_OFF.name,
                            Run(Action::Read(ReadAction::HandOffRow(i))),
                        );
                    }
                    if matches!(w.agent_page(i), Some(Page::Conversation(_))) {
                        add(
                            command::agents::RESUME.name,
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
                add(command::automations::OPEN.name, Run(Action::Automations));
                add("Copy path", Copy(tree.project.clone()));
                if self.shared && self.paths.contains(&tree.project) {
                    add(
                        command::projects::REMOVE.name,
                        Run(Action::Projects(ProjectAction::Remove(i))),
                    );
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
                }
                if tree.git {
                    add(
                        command::worktrees::SETUP.name,
                        Run(Action::Worktrees(WorktreeAction::Setup(i))),
                    );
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
                add(
                    "Open session",
                    Run(Action::Sessions(SessionAction::Open(id))),
                );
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
            rows,
        })
    }

    /// The tab whose file is drawn at a position.
    fn file_at(&self, at: Position) -> Option<usize> {
        let pane = self.layout.geometry.at(at)?;
        let inside = pane.body().contains(at);
        (inside && self.file_preview(pane.tab).is_some()).then_some(pane.tab)
    }

    pub fn open_menu(&mut self, origin: Position) {
        let Some(choices) = self.choices(origin) else {
            return;
        };
        let a = self.layout.screen;
        let width = (choices
            .rows
            .iter()
            .map(|(s, _)| s.chars().count())
            .max()
            .unwrap_or(0) as u16
            + 4)
        .min(a.width);
        let height = choices.rows.len() as u16 + 2;
        if height > a.height {
            return;
        }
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
        });
    }

    fn choose(&mut self, origin: Position, mut choices: Choices, i: usize) -> Result<bool, String> {
        if self.choices(origin).as_ref() != Some(&choices) {
            return Ok(true);
        }
        match choices.rows.remove(i).1 {
            Item::Run(action) => return self.act(action),
            Item::CloseTabs(i, how) => self.close_tabs(i, how)?,
            Item::Range(i) => self.mark_tab(i, true)?,
            Item::EditFile(i) => {
                self.act(Action::View(ViewAction::Open(i)))?;
                if let Some(tab) = self.current().active {
                    return self.act(Action::Files(FileAction::Edit(tab)));
                }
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
                    _ => None,
                }
            }
            Event::Key(k) => match k.code {
                Key::Esc => return Ok(Flow::Close),
                Key::Down => {
                    self.hover = Some(self.hover.map_or(0, |i| (i + 1) % n));
                    None
                }
                Key::Up => {
                    self.hover = Some((self.hover.unwrap_or(0) + n - 1) % n);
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
