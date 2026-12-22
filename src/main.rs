mod add;
mod agents;
mod artifacts;
mod background;
mod catalog;
mod changes;
mod cli;
mod context_menu;
mod create;
mod daemon;
mod discovery;
mod dock;
mod editor;
mod files;
mod launch;
mod layout_store;
mod live;
mod panes;
mod picker;
mod pointer;
mod ports;
mod projects;
mod registry;
mod saved;
mod sessions;
mod settings;
mod state_file;
mod sync;
mod tasks;
mod theme;
mod tools;
mod tree;
mod ui;
mod usage;
mod viewport;
mod workspace;

use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode as Key, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    execute,
};
use live::Live;
use sessions::{Feed, Session, clean};
use std::{
    env, io,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
use workspace::{Page, Panel, Worktree};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    Usage,
    Settings,
    Preference(settings::Control),
    Project,
    Saved,
    Browse(saved::Choice),
    Picker(picker::Command),
    RemoveProject(usize),
    Toggle(usize),
    ToggleTeam(u64),
    ToggleChanges(usize),
    ChangeTree(bool),
    Add(usize),
    Input(add::Field),
    Existing(bool),
    Submit,
    Cancel,
    Workspace,
    Switch(usize),
    Session(u64),
    Select(Panel),
    Open(usize),
    Edit(usize),
    Wrap(usize),
    Pan(usize, i32),
    Tab(usize),
    ShowTab(usize),
    CloseTab(usize),
    NewIn(usize),
    Close,
    Tool(usize),
    Split(dock::Edge),
    Unsplit,
    Theme,
    Cycle(i32),
    Connect,
    New,
    Wide,
    Home,
    Help,
    Refresh,
    Quit,
}

struct App {
    motion_start: Instant,
    usage_open: bool,
    preferences: settings::Preferences,
    settings: Option<settings::Dialog>,
    usage: usage::Usage,
    edit: Option<editor::Request>,
    shared: bool,
    project: Option<catalog::Prompt>,
    interrupted: bool,
    interrupted_session: Option<u64>,
    focus_session: Option<u64>,
    form: Option<add::Form>,
    collapsed: std::collections::HashSet<PathBuf>,
    paths: Vec<PathBuf>,
    reports: Vec<Session>,
    workers: Vec<sessions::Worker>,
    expanded_teams: std::collections::HashSet<u64>,
    roots: Vec<PathBuf>,
    trees: Vec<Worktree>,
    selected: usize,
    workspace_view: viewport::Viewport,
    focus_right: bool,
    wide: bool,
    help: bool,
    saved: Option<saved::Browser>,
    reply: Option<(u64, String)>,
    reply_at: Instant,
    error: Option<String>,
    offline: bool,
    live: Live,
    attached: bool,
    pending: Option<(u64, Instant)>,
    starting: Option<mpsc::Receiver<io::Result<u64>>>,
    preview_at: Instant,
    diff: Vec<String>,
    layout: ui::Layout,
    feedback: ui::Feedback,
    drag: Option<pointer::Drag>,
    menu: Option<context_menu::Menu>,
    tools: Vec<tools::Tool>,
    running_tools: tools::Running,
    passive: std::collections::HashMap<usize, panes::Passive>,
    widths: [Option<u16>; 2],
}

impl App {
    #[cfg(test)]
    fn new(paths: Vec<PathBuf>) -> io::Result<Self> {
        Self::from_paths(paths, false)
    }

    fn from_paths(paths: Vec<PathBuf>, shared: bool) -> io::Result<Self> {
        let trees: Vec<_> = if shared {
            projects::registered(&paths)
        } else {
            projects::discover(&paths)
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
            usage_open: false,
            usage: usage::Usage::default(),
            preferences: Default::default(),
            settings: None,
            edit: None,
            shared,
            project: None,
            interrupted: false,
            interrupted_session: None,
            focus_session: None,
            form: None,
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
            help: false,
            saved: None,
            reply: None,
            reply_at: Instant::now(),
            error: None,
            offline: true,
            live: Live::default(),
            attached: false,
            pending: None,
            starting: None,
            preview_at: Instant::now(),
            diff: vec![],
            layout: ui::Layout::default(),
            feedback: Default::default(),
            drag: None,
            menu: None,
            running_tools: tools::Running::default(),
            tools: config_dir()
                .map(|dir| tools::discover(&dir.join("tools")))
                .unwrap_or_default(),
            passive: Default::default(),
            widths: [None; 2],
        })
    }
    fn current(&self) -> &Worktree {
        &self.trees[self.selected]
    }
    fn current_mut(&mut self) -> &mut Worktree {
        &mut self.trees[self.selected]
    }
    fn terminal(&self) -> Option<u64> {
        match self.trees.get(self.selected)?.page() {
            Some(Page::Terminal(id)) => Some(*id),
            _ => None,
        }
    }
    fn detach(&mut self) {
        self.focus_session = None;
        self.attached = false;
        self.live.disconnect();
        self.preview_at = Instant::now();
    }
    fn remember(&mut self) {
        if self.trees.is_empty() {
            return;
        }
        let w = self.current_mut();
        if let Some(i) = w.active
            && matches!(w.tabs[i].page, Page::File(_))
            && let Some(file) = w.files.preview()
        {
            w.tabs[i].top = file.top();
            w.tabs[i].text_view = file.view();
        }
    }
    fn load(&mut self) -> Result<(), String> {
        self.drag = None;
        self.detach();
        self.diff.clear();
        self.prepare_panes();
        let w = self.current_mut();
        let file = match w.page() {
            Some(Page::File(path)) => Some(path.clone()),
            _ => None,
        };
        let top = w.active.map_or(0, |i| w.tabs[i].top);
        w.files.show(file.as_deref(), top)?;
        if let (Some(i), Some(preview)) = (w.active, w.files.preview()) {
            preview.set_view(w.tabs[i].text_view);
        }
        if let Some(Page::Diff(path)) = w.page() {
            self.diff = w
                .changes
                .diff(&w.tree.root, path)
                .unwrap_or_else(|e| vec![clean(&e)]);
        }
        Ok(())
    }
    fn switch(&mut self, index: usize) -> Result<(), String> {
        self.starting = None;
        self.remember();
        self.current_mut().files.show(None, 0)?;
        self.selected = index;
        self.workspace_view.follow();
        self.collapsed.remove(&self.trees[index].tree.project);
        if let Some(folder) = &self.trees[index].tree.folder {
            self.collapsed.remove(folder);
        }
        self.focus_right = false;
        self.wide = false;
        self.pending = None;
        let w = self.current_mut();
        w.files.refresh();
        if w.panel == Panel::Changes || w.tabs.iter().any(|t| matches!(t.page, Page::Diff(_))) {
            w.refresh_changes()
        }
        self.load()
    }
    fn rediscover(&mut self) -> Result<(), String> {
        let paths = if self.shared {
            registry::read().map_err(|e| clean(&e.to_string()))?
        } else {
            self.paths.clone()
        };
        let trees = if self.shared {
            projects::registered(&paths)
        } else {
            projects::discover(&paths)
        };
        self.replace_catalog(paths, trees)
    }
    fn refresh(&mut self) -> Result<(), String> {
        self.rediscover()?;
        if self.trees.is_empty() {
            return Ok(());
        }
        let w = self.current_mut();
        w.files.show(None, 0)?;
        w.files.refresh();
        if w.panel == Panel::Changes || w.tabs.iter().any(|t| matches!(t.page, Page::Diff(_))) {
            w.refresh_changes()
        }
        self.load()
    }
    fn regroup(&mut self) {
        if !self.offline {
            let rows = std::mem::take(&mut self.reports);
            self.update(Ok(rows));
        }
    }
    fn end_sessions(&mut self, ended: &std::collections::HashSet<u64>) -> bool {
        if ended.is_empty() {
            return false;
        }
        let mut changed = self.pending.is_some_and(|(id, _)| ended.contains(&id));
        if changed {
            self.pending = None;
        }
        let active = self.terminal().is_some_and(|id| ended.contains(&id));
        if active && self.interrupted_session == self.terminal() {
            // A socket error can precede the subscription's exit report.
            self.interrupted = false;
            self.interrupted_session = None;
            self.error = None;
        }
        let mut local = false;
        for (owner, w) in self.trees.iter_mut().enumerate() {
            for i in (0..w.tabs.len()).rev() {
                if let Page::Terminal(id) = w.tabs[i].page
                    && ended.contains(&id)
                {
                    w.close_at(i);
                    changed = true;
                    local |= owner == self.selected;
                }
            }
        }
        if active {
            // Never transfer keyboard input to the tab revealed by an exit.
            if let Err(error) = self.load() {
                self.error = Some(clean(&error));
            }
        } else if local {
            self.drag = None;
            self.prepare_panes();
        }
        changed
    }
    fn live_ended(&mut self, id: u64) {
        self.end_sessions(&[id].into());
        self.reports.retain(|s| s.id != id);
        self.regroup();
    }
    fn update(&mut self, update: Result<Vec<Session>, String>) -> bool {
        let offline = update.is_err();
        let rows = update.unwrap_or_default();
        let mut changed = self.offline != offline;
        if !offline {
            changed |= self.refresh_layout(&rows);
        }
        let tabs = self.trees.iter().enumerate().flat_map(|(i, w)| {
            w.tabs.iter().filter_map(move |t| match t.page {
                Page::Terminal(id) if !w.disconnected.contains_key(&id) => Some((id, i)),
                _ => None,
            })
        });
        let groups = sessions::group(&self.roots, &rows, tabs);
        let history = workspace::history(&self.roots, &rows, &groups);
        self.expanded_teams
            .retain(|id| rows.iter().any(|s| s.id == *id));
        self.reports = rows;
        if offline {
            self.workers.clear();
            self.interrupted_session = None;
            if changed {
                self.pending = None;
                self.starting = None;
            }
        }
        self.offline = offline;
        for ((w, list), past) in self.trees.iter_mut().zip(groups).zip(history) {
            if offline {
                for tab in &w.tabs {
                    if let Page::Terminal(id) = tab.page {
                        w.disconnected.entry(id).or_insert_with(|| {
                            w.sessions.iter().find(|s| s.id == id)?.identity.clone()
                        });
                    }
                }
            } else {
                for (id, identity) in &mut w.disconnected {
                    let live = self.reports.iter().find(|s| s.id == *id);
                    if live.and_then(|s| s.identity.as_ref()) != identity.as_ref() {
                        *identity = None;
                    }
                }
            }
            if list == w.sessions && past == w.history {
                continue;
            }
            changed = true;
            let selected = w.agent_page(w.agent);
            w.sessions = list;
            w.history = past;
            w.restore_agent(selected);
        }
        if let Some(id) = self.terminal()
            && self.current().session(id).is_none()
        {
            if self.attached {
                // The list and the attachment arrive over separate sockets.
                if !offline
                    && matches!(self.live.poll(self.layout.body), Err(live::Failure::Exited))
                {
                    return self.end_sessions(&[id].into());
                }
                self.interrupted = true;
                self.interrupted_session = (!offline).then_some(id);
            }
            self.detach();
        }
        changed
    }
    fn tick(&mut self) -> bool {
        if let Some(error) = self.running_tools.poll() {
            self.error = Some(error);
            return true;
        }
        if self.poll_picker() {
            return true;
        }
        if self.trees.is_empty() {
            return false;
        }
        if let Some(form) = self.form.as_mut() {
            match form.poll() {
                None => return false,
                Some(Err(error)) => form.error = Some(error),
                Some(Ok(path)) => {
                    self.form = None;
                    if let Err(e) = self.reveal(path) {
                        self.error = Some(clean(&e))
                    }
                }
            }
            return true;
        }
        if let Some(receiver) = &self.starting {
            let result = receiver.try_recv();
            if !matches!(result, Err(mpsc::TryRecvError::Empty)) {
                self.starting = None;
                match result {
                    Ok(Ok(id)) => self.pending = Some((id, Instant::now())),
                    Ok(Err(e)) => self.error = Some(clean(&e.to_string())),
                    Err(_) => self.error = Some("Shell launcher unavailable".into()),
                }
                return true;
            }
        }
        if let Some((id, time)) = self.pending {
            // The first directory report may already be outside this worktree.
            if self.reports.iter().any(|s| s.id == id) {
                self.pending = None;
                self.remember();
                self.current_mut().open(Page::Terminal(id));
                self.regroup();
                self.focus_right = false;
                if let Err(e) = self.load() {
                    self.error = Some(clean(&e))
                } else {
                    self.request_focus()
                }
                return true;
            }
            if time.elapsed() > Duration::from_secs(6) {
                self.pending = None;
                self.error = Some("Shell started. Check Agents.".into());
                return true;
            }
        }
        if self.reply_at.elapsed() >= Duration::from_millis(400) {
            self.reply_at = Instant::now();
            let next = self
                .terminal()
                .filter(|_| live::supports_web())
                .and_then(|id| {
                    subline_terminal_proto::web_wait::pending(subline_terminal_proto::SessionId(id))
                        .map(|link| (id, link))
                });
            if self.reply != next {
                self.reply = next;
                return true;
            }
        }
        let area = self.layout.body;
        let Some(id) = self.terminal() else {
            return false;
        };
        if self.current().session(id).is_none() {
            return false;
        }
        if !self.attached {
            return false;
        }
        match self.live.poll(area) {
            Ok(changed) => changed,
            Err(live::Failure::Exited) => {
                self.live_ended(id);
                true
            }
            Err(live::Failure::Interrupted(e)) => {
                self.interrupted = true;
                self.interrupted_session = Some(id);
                self.detach();
                self.preview_at += Duration::from_secs(2);
                self.error = Some(clean(&e));
                true
            }
        }
    }

    fn open_right(&mut self, row: Option<usize>) -> Result<(), String> {
        self.remember();
        self.focus_right = true;
        let wrap = self.preferences.on(&files::WRAP);
        let w = self.current_mut();
        let page = match w.panel {
            Panel::Files => {
                if let Some(i) = row
                    && !w.files.select_row(i)
                {
                    return Ok(());
                }
                if !w.files.open()? {
                    return Ok(());
                }
                Page::File(w.files.path().unwrap().to_owned())
            }
            Panel::Agents => {
                let i = row.unwrap_or(w.agent);
                let Some(page) = w.agent_page(i) else {
                    return Ok(());
                };
                w.agent = i;
                page
            }
            Panel::Changes => {
                let i = row.unwrap_or(w.change);
                if let Some(line) = w.change_rows().selected(i)
                    && w.change_rows().lines[line].folded
                {
                    w.toggle_changes(line);
                    w.change_view.follow();
                    return Ok(());
                }
                let Some(c) = w.changes.items.get(i) else {
                    return Ok(());
                };
                w.change = i;
                Page::Diff(c.key.clone())
            }
        };
        w.open_with_wrap(page, wrap);
        self.load()
    }

    fn reveal(&mut self, path: PathBuf) -> Result<(), String> {
        self.rediscover()?;

        let index = self
            .roots
            .iter()
            .position(|p| *p == path)
            .ok_or_else(|| format!("Worktree at {}. Refresh with r.", path.display()))?;
        self.switch(index)
    }

    fn form_action(&mut self, action: Action) -> Result<(), String> {
        let Some(form) = self.form.as_mut() else {
            return Ok(());
        };
        if form.busy() {
            return Ok(());
        }
        match action {
            Action::Cancel => self.form = None,
            Action::Existing(existing) => {
                form.request.existing = existing;
                form.error = None;
                form.focus(add::Field::Branch)
            }
            Action::Input(field) => form.focus(field),
            Action::Submit => {
                let req = &form.request;
                if req.existing
                    && req.path.is_empty()
                    && let Some(w) = self.trees.iter().find(|w| {
                        w.tree.project == req.source.project && w.tree.branch == req.branch
                    })
                {
                    let path = w.tree.root.clone();
                    self.form = None;
                    return self.reveal(path);
                }
                form.submit()
            }
            _ => (),
        }
        Ok(())
    }

    fn form_input(&mut self, e: Event) -> Result<(), String> {
        let form = self.form.as_mut().unwrap();
        if form.busy() {
            return Ok(());
        }
        if self.layout.body.is_empty() {
            if matches!(e,Event::Key(k) if k.code==Key::Esc) {
                self.form = None
            }
            return Ok(());
        }
        match e {
            Event::Paste(text) => form.insert(&text),
            Event::Key(k) => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    Key::Esc => self.form = None,
                    Key::Char('c') if ctrl => self.form = None,
                    Key::Tab | Key::Down => form.step(true),
                    Key::BackTab | Key::Up => form.step(false),
                    Key::Enter if k.kind == KeyEventKind::Press => {
                        self.form_action(Action::Submit)?
                    }
                    Key::F(2) => {
                        let next = !form.request.existing;
                        self.form_action(Action::Existing(next))?
                    }
                    code => form.edit(code, ctrl),
                }
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                if let Some(action) = self.layout.hit((m.column, m.row).into()) {
                    self.form_action(action)?
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn act(&mut self, action: Action) -> Result<bool, String> {
        if matches!(action, Action::New | Action::NewIn(_))
            && (self.starting.is_some() || self.pending.is_some())
        {
            return Ok(true);
        }
        if !matches!(
            action,
            Action::ToggleChanges(_)
                | Action::Usage
                | Action::Settings
                | Action::Preference(_)
                | Action::Saved
                | Action::ChangeTree(_)
                | Action::Toggle(_)
                | Action::ToggleTeam(_)
                | Action::CloseTab(_)
                | Action::Wrap(_)
                | Action::Pan(_, _)
                | Action::Tool(_)
                | Action::Theme
                | Action::Wide
                | Action::Unsplit
        ) {
            self.starting = None;
            self.error = None;
            self.pending = None;
            if self.attached {
                self.detach()
            }
        }
        match action {
            Action::Saved => {
                self.saved = Some(
                    saved::Browser::open(&self.current().tree.project)
                        .map_err(|e| clean(&e.to_string()))?,
                );
            }
            Action::Browse(_) => {}
            Action::Project => {
                if !self.shared {
                    return Err("Shared projects are disabled in isolated mode".into());
                }
                self.open_picker()?;
            }
            Action::RemoveProject(i) => {
                if !self.shared {
                    return Err("Shared projects are disabled in isolated mode".into());
                }
                let project = &self.trees[i].tree.project;
                if !self.paths.contains(project) {
                    return Err("This repository is listed through its parent folder".into());
                }
                self.project = Some(catalog::Prompt::Remove(project.clone()));
            }
            Action::Add(i) => {
                let project = &self.trees[i].tree;
                let source = if project.project == self.current().tree.project {
                    &self.current().tree
                } else {
                    project
                };
                if !source.git {
                    return Err("Choose a Git project to add a worktree".into());
                }
                self.form = Some(add::Form::new(source.clone()));
            }
            Action::ToggleTeam(id) => {
                self.workspace_view.hold();
                if !self.expanded_teams.remove(&id) {
                    self.expanded_teams.insert(id);
                }
            }
            Action::Toggle(i) => {
                let p = &self.trees[i].tree.project;
                if !self.collapsed.remove(p) {
                    self.collapsed.insert(p.clone());
                }
            }
            Action::Picker(_)
            | Action::Cancel
            | Action::Submit
            | Action::Input(_)
            | Action::Existing(_) => self.form_action(action)?,
            Action::Switch(i) => {
                self.switch(i)?;
                if self.current().tabs.is_empty()
                    && let Some(id) = self.current().lead()
                {
                    self.current_mut().open(Page::Terminal(id));
                    self.load()?;
                }
                if !self
                    .terminal()
                    .is_some_and(|id| self.current().restored.contains_key(&id))
                {
                    self.request_focus();
                }
            }
            Action::Workspace => {
                self.focus_right = false;
                self.wide = false;
            }
            Action::Session(id) => {
                let Some(owner) = self.trees.iter().position(|w| w.session(id).is_some()) else {
                    return Ok(true);
                };
                let page = Page::Terminal(id);
                if self.selected != owner {
                    self.switch(owner)?;
                }
                self.remember();
                self.current_mut().open(page);
                self.focus_right = false;
                self.load()?;
                self.request_focus();
            }
            Action::Wrap(i) => self.adjust_file(i, files::Preview::toggle_wrap),
            Action::Pan(i, delta) => self.adjust_file(i, |file| file.scroll_x(delta)),
            Action::Edit(i) => {
                let Some(Page::File(path)) = self.current().tabs.get(i).map(|t| &t.page) else {
                    return Ok(true);
                };
                let path = path.clone();
                if self.current().active != Some(i) {
                    self.remember();
                    self.current_mut().select(i);
                    self.load()?;
                }
                self.focus_right = false;
                self.edit = Some(editor::Request {
                    path,
                    root: self.current().tree.root.clone(),
                    top: self.current().files.top(),
                });
            }
            Action::ChangeTree(tree) => {
                if !self.attached {
                    self.focus_right = true;
                }
                self.current_mut().set_change_tree(tree);
            }
            Action::ToggleChanges(line) => {
                if !self.attached {
                    self.focus_right = true;
                }
                self.current_mut().toggle_changes(line);
            }
            Action::Open(row) => {
                self.open_right(Some(row))?;
                if self.current().panel == Panel::Agents {
                    self.request_focus()
                }
            }
            Action::Select(panel) => {
                self.focus_right = true;
                self.wide = false;
                self.current_mut().panel = panel;
                if panel == Panel::Changes {
                    self.current_mut().refresh_changes()
                }
            }
            Action::Tab(i) | Action::ShowTab(i) => {
                self.remember();
                self.focus_right = false;
                self.current_mut().select(i);
                self.load()?;
                self.request_focus();
            }
            Action::Cycle(delta) => {
                let w = self.current();
                if let Some(i) = w.active
                    && let Some(next) = w.neighbour(i, delta, true)
                {
                    return self.act(Action::Tab(next));
                } else if !w.tabs.is_empty() {
                    return self.act(Action::Tab(if delta > 0 { 0 } else { w.tabs.len() - 1 }));
                }
            }
            Action::Settings => self.open_settings(),
            Action::Usage => self.usage_open = !self.usage_open,
            Action::Preference(_) => (), // Handled exclusively by the modal.
            Action::Theme => theme::toggle(),
            Action::Split(edge) => {
                if let Some(index) = self.current().active {
                    self.remember();
                    self.current_mut().place(index, index, Some(edge))?;
                    self.focus_right = false;
                    self.load()?;
                } else {
                    return Err("Open two tabs before splitting".into());
                }
            }
            Action::Unsplit => {
                self.current_mut().unsplit();
                self.prepare_panes();
            }
            Action::Tool(index) => {
                self.error = None;
                self.running_tools
                    .launch(&self.tools[index], &self.trees[self.selected].tree.root)?;
            }
            Action::CloseTab(index) => {
                self.close_tabs(index, context_menu::Close::Selected)?;
            }
            Action::Close => {
                if let Some(index) = self.current().active {
                    self.close_tabs(index, context_menu::Close::Selected)?;
                }
            }
            Action::Connect => {
                self.request_focus();
            }
            Action::NewIn(i) => {
                self.remember();
                self.current_mut().select(i);
                self.focus_right = false;
                self.load()?;
                return self.act(Action::New);
            }
            Action::New => {
                let root = self.current().tree.root.clone();
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(sessions::new_shell(&root));
                });
                self.starting = Some(rx);
            }
            Action::Wide => {
                self.wide = !self.wide;
                self.focus_right = false;
            }
            Action::Home => {
                self.remember();
                self.wide = false;
                self.focus_right = false;
                self.current_mut().clear_marks();
                self.current_mut().active = None;
                self.load()?;
            }
            Action::Refresh => self.refresh()?,
            Action::Help => self.help = true,
            Action::Quit => return Ok(false),
        }
        Ok(true)
    }

    fn request_focus(&mut self) {
        if let Some(id) = self.terminal()
            && self.current().session(id).is_some()
        {
            self.focus_right = false;
            self.focus_session = Some(id);
        }
    }
    // Apply focus after drawing so the selected pane's new dimensions reach the PTY.
    fn focus_after_layout(&mut self) -> bool {
        let Some(id) = self.focus_session.take() else {
            return false;
        };
        if self.terminal() != Some(id)
            || self.current().session(id).is_none()
            || self.layout.body.is_empty()
        {
            return false;
        }
        let expected = self.trees[self.selected]
            .restored
            .get(&id)
            .map(String::as_str);
        match self.live.attach(id, self.layout.body, expected) {
            Ok(()) => {
                self.attached = true;
                if let Some(i) = self.current().active {
                    self.current_mut().tabs[i].top = 0;
                }
            }
            Err(live::Failure::Exited) => self.live_ended(id),
            Err(live::Failure::Interrupted(error)) => {
                self.interrupted = true;
                self.interrupted_session = Some(id);
                self.error = Some(clean(&error));
            }
        }
        true
    }
    fn scroll(&mut self, delta: i32) {
        let height = self.layout.body.height as usize;
        let end = self.diff.len().saturating_sub(height);
        let w = self.current_mut();
        if let Some(i) = w.active {
            let tab = &mut w.tabs[i];
            match tab.page {
                Page::File(_) => w.files.scroll(delta),
                Page::Diff(_) => {
                    tab.top = tab
                        .top
                        .min(end)
                        .saturating_add_signed(delta as isize)
                        .min(end)
                }
                _ => (),
            }
        }
    }

    // Check before dispatch so closing an overlay also repaints an idle terminal.
    fn redraw_for_input(&self, e: &Event) -> bool {
        self.feedback.changes(&self.layout, e)
            || self.menu.is_some()
            || !matches!(e, Event::Mouse(m) if m.kind == MouseEventKind::Moved)
                && (!self.attached
                    || self.saved.is_some()
                    || self.settings.is_some()
                    || self.usage_open
                    || matches!(e, Event::Resize(..) | Event::Mouse(_)))
    }

    fn handle(&mut self, e: Event) -> Result<bool, String> {
        self.feedback.handle(&self.layout, &e);
        if matches!(e, Event::Resize(..) | Event::Key(_)) {
            self.drag = None;
        }
        if matches!(e, Event::Resize(..)) {
            self.menu = None;
            if self.settings.is_some() {
                self.layout = ui::Layout::default();
            }
            self.preview_at = Instant::now();
            return Ok(true);
        }
        if let Event::Key(k) = &e
            && k.kind == KeyEventKind::Release
        {
            return Ok(true);
        }
        if self.interrupted {
            self.saved = None;
            self.usage_open = false;
            self.cancel_settings();
        }
        if self.usage_open {
            match e {
                Event::Key(k) if matches!(k.code, Key::Esc | Key::Enter | Key::Char('U')) => {
                    self.usage_open = false;
                }
                Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                    let at = (m.column, m.row).into();
                    if !self.layout.usage_area.contains(at)
                        || self.layout.hit(at) == Some(Action::Usage)
                    {
                        self.usage_open = false;
                    }
                }
                _ => {}
            }
            return Ok(true);
        }
        if self.settings.is_some() {
            if self.layout.screen.width >= 44 && self.layout.screen.height >= 10
                || matches!(&e, Event::Key(k) if k.code == Key::Esc)
            {
                self.settings_event(e);
            }
            return Ok(true);
        }
        if let Some(saved) = self.saved.as_mut() {
            if saved.event(e, &self.layout) {
                self.saved = None;
            }
            return Ok(true);
        }
        if self.menu.is_some() {
            return self.menu_event(e);
        }
        if self.interrupted {
            if matches!(e,Event::Key(k) if k.code==Key::Esc)
                || matches!(e,Event::Mouse(m) if m.kind==MouseEventKind::Down(MouseButton::Left))
            {
                self.interrupted = false;
                self.interrupted_session = None;
            }
            return Ok(true);
        }
        if self.project.is_some() {
            return self.project_event(e);
        }
        if self.trees.is_empty() {
            return match e {
                Event::Key(k) => match k.code {
                    Key::Char('q') | Key::Esc => Ok(false),
                    Key::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => Ok(false),
                    Key::Char('p' | '+') | Key::Enter => self.act(Action::Project),
                    Key::Char(',') => self.act(Action::Settings),
                    Key::Char('U')
                        if self.preferences.usage && self.usage != usage::Usage::default() =>
                    {
                        self.act(Action::Usage)
                    }
                    _ => Ok(true),
                },
                Event::Mouse(m)
                    if m.kind == MouseEventKind::Down(MouseButton::Left)
                        && let Some(
                            action @ (Action::Project
                            | Action::Settings
                            | Action::Usage
                            | Action::Quit),
                        ) = self.layout.hit((m.column, m.row).into()) =>
                {
                    self.act(action)
                }
                _ => Ok(true),
            };
        }
        if self.form.is_some() {
            self.form_input(e)?;
            return Ok(true);
        }
        if self.help {
            if matches!(e, Event::Key(_))
                || matches!(&e,Event::Mouse(m) if matches!(m.kind,MouseEventKind::Down(_)))
            {
                self.help = false
            }
            return Ok(true);
        }
        if let Event::Mouse(m) = e {
            return self.pointer(m);
        }
        if self.attached {
            if matches!(&e, Event::Key(k) if k.code == Key::F(6) && k.modifiers.is_empty()) {
                self.detach()
            } else if !self.layout.body.is_empty() {
                let program = self
                    .terminal()
                    .and_then(|id| self.trees[self.selected].session(id))
                    .and_then(|s| s.agent_program.as_deref());
                if let Err(err) = self.live.input(e, program) {
                    self.interrupted = true;
                    self.interrupted_session = self.terminal();
                    self.detach();
                    return Err(err);
                }
            }
            return Ok(true);
        }
        let Event::Key(k) = e else { return Ok(true) };
        if k.code == Key::Char('q')
            || (k.code == Key::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
        {
            return Ok(false);
        }
        if self.layout.body.is_empty() {
            return Ok(true);
        }
        self.error = None;
        if !matches!(k.code, Key::Char('n' | ',')) {
            self.pending = None;
            self.starting = None;
        }
        let page = self.layout.body.height.saturating_sub(1).max(1) as i32;
        let action = match k.code {
            Key::F(7) => {
                let Some(active) = self.current().active else {
                    return Ok(true);
                };
                let mut panes = Vec::new();
                if let Some(dock) = &self.current().dock {
                    dock.visible(&mut panes);
                }
                let Some(pos) = panes.iter().position(|&i| i == active) else {
                    return Ok(true);
                };
                let step = if k.modifiers.contains(KeyModifiers::SHIFT) {
                    panes.len() - 1
                } else {
                    1
                };
                Action::Tab(panes[(pos + step) % panes.len()])
            }
            Key::Char('i') => Action::Saved,
            Key::Char('?') => Action::Help,
            Key::Char('p') => Action::Project,
            Key::Char('-') => Action::RemoveProject(self.selected),
            Key::Char('t') => Action::Theme,
            Key::Char(',') => Action::Settings,
            Key::Char('o') if self.focus_right && self.current().panel == Panel::Changes => {
                Action::ChangeTree(!self.current().change_tree)
            }
            Key::Char('o') if !self.focus_right => {
                self.workspace_view.follow();
                let groups = agents::teams(&self.trees, &self.workers);
                let ids = groups[self.selected]
                    .iter()
                    .filter(|team| !team.members.is_empty())
                    .map(|team| team.lead.id);
                let expand = ids.clone().any(|id| !self.expanded_teams.contains(&id));
                for id in ids {
                    if expand {
                        self.expanded_teams.insert(id);
                    } else {
                        self.expanded_teams.remove(&id);
                    }
                }
                return Ok(true);
            }
            Key::Backspace if self.focus_right && self.current().panel == Panel::Changes => {
                self.current_mut().fold_change_parent();
                return Ok(true);
            }
            Key::Char('g' | 'G')
                if k.modifiers.contains(KeyModifiers::CONTROL)
                    && k.kind != KeyEventKind::Repeat
                    && let Some(i) = self.current().active
                    && matches!(self.current().page(), Some(Page::File(_))) =>
            {
                // Legacy terminals encode Ctrl+Shift+G as Ctrl+G.
                Action::Wrap(i)
            }
            Key::Left | Key::Right
                if k.modifiers == KeyModifiers::CONTROL
                    && let Some(i) = self.current().active
                    && matches!(self.current().page(), Some(Page::File(_))) =>
            {
                Action::Pan(i, if k.code == Key::Left { -8 } else { 8 })
            }
            Key::Char('e') if matches!(self.current().page(), Some(Page::File(_))) => {
                Action::Edit(self.current().active.unwrap())
            }
            Key::Char('v') => Action::Split(dock::Edge::Right),
            Key::Char('s') => Action::Split(dock::Edge::Bottom),
            Key::Char('u') => Action::Unsplit,
            Key::Char('U') if self.preferences.usage && self.usage != usage::Usage::default() => {
                Action::Usage
            }
            Key::Char('w' | 'W') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                if k.kind == KeyEventKind::Repeat {
                    return Ok(true);
                }
                Action::Close
            }
            Key::Char('b') if !self.tools.is_empty() && k.kind != KeyEventKind::Repeat => {
                Action::Tool(0)
            }
            Key::Char('w' | '+') => Action::Add(self.selected),
            Key::Char(' ') => Action::Wide,
            Key::Tab | Key::BackTab => {
                self.wide = false;
                self.focus_right = !self.focus_right;
                return Ok(true);
            }
            Key::Left | Key::Right if k.modifiers == KeyModifiers::SHIFT => {
                if let Some(i) = self.current().active {
                    let step = if k.code == Key::Left { -1 } else { 1 };
                    if let Some(next) = self.current().neighbour(i, step, false) {
                        self.mark_tab(next, true)?;
                    }
                }
                return Ok(true);
            }
            Key::Left | Key::Char('h') => {
                Action::Switch((self.selected + self.trees.len() - 1) % self.trees.len())
            }
            Key::Right | Key::Char('l') => Action::Switch((self.selected + 1) % self.trees.len()),
            Key::Up | Key::Down | Key::Char('k' | 'j') => {
                let d = if matches!(k.code, Key::Up | Key::Char('k')) {
                    -1
                } else {
                    1
                };
                if self.focus_right {
                    self.current_mut().move_selection(d);
                    return Ok(true);
                }
                Action::Switch(
                    self.selected
                        .saturating_add_signed(d as isize)
                        .min(self.trees.len() - 1),
                )
            }
            Key::PageDown | Key::PageUp => {
                self.scroll(if k.code == Key::PageUp { -page } else { page });
                return Ok(true);
            }
            Key::Char('r') => Action::Refresh,
            Key::Char('n') => Action::New,
            Key::Char('1' | 'f') => Action::Select(Panel::Files),
            Key::Char('2' | 'a') => Action::Select(Panel::Agents),
            Key::Char('3' | 'g') => Action::Select(Panel::Changes),
            Key::Char('[') => Action::Cycle(-1),
            Key::Char(']') => Action::Cycle(1),
            Key::Char('x') => Action::Close,
            Key::Esc if !self.current().marked.is_empty() => {
                self.current_mut().clear_marks();
                return Ok(true);
            }
            Key::Esc => Action::Home,
            Key::Enter if self.focus_right => {
                if self.current().panel == Panel::Agents
                    && self.terminal().is_some()
                    && self.current().agent_page(self.current().agent).as_ref()
                        == self.current().page()
                {
                    Action::Connect
                } else {
                    self.open_right(None)?;
                    if self.current().panel == Panel::Agents {
                        self.request_focus()
                    }
                    return Ok(true);
                }
            }
            Key::Enter if self.terminal().is_some() => Action::Connect,
            Key::Enter => Action::Select(self.current().panel),
            _ => return Ok(true),
        };
        self.act(action)
    }
}

fn run(
    terminal: &mut ratatui::DefaultTerminal,
    mut app: App,
    mut store: Option<layout_store::Store>,
) -> io::Result<()> {
    let mut feed = Feed::start();
    let usage = usage::start();
    let previews = panes::Previews::start();
    let mut catalog = app.shared.then(catalog::Watch::start);
    let mut updates = sync::Updates::start();
    let mut dirty = true;
    loop {
        if let Some(request) = app.edit.take() {
            let result = editor::run(terminal, request);
            terminal.clear()?;
            app.current_mut().files.refresh();
            app.error = result.err().map(|e| clean(&e.to_string()));
            dirty = true;
        }
        if let Some(catalog) = &mut catalog {
            dirty |= catalog.tick(&mut app)
        }
        if let Some(update) = feed.latest() {
            let rows = update.map(|update| {
                dirty |= app.end_sessions(&update.ended);
                dirty |= app.workers != update.workers;
                app.workers = update.workers;
                update.rows
            });
            dirty |= app.update(rows);
        }
        if let Ok(snapshot) = usage.try_recv() {
            dirty |= snapshot != app.usage || app.usage_open;
            app.usage = snapshot;
            if app.usage == usage::Usage::default() {
                app.usage_open = false;
            }
        }
        let now = Instant::now();
        dirty |= app.feedback.expire(now);
        dirty |= app
            .layout
            .next_frame
            .is_some_and(|deadline| now >= deadline);
        dirty |= app.tick();
        if let Some(layout) = &mut store
            && layout.due()
            && let Err(e) = layout.save(&mut app)
        {
            app.error = Some(format!(
                "Layout saving disabled · {}",
                clean(&e.to_string())
            ));
            store = None;
            dirty = true;
        }
        if !app.trees.is_empty() {
            dirty |= previews.update(&mut app)
        }
        if dirty {
            let mut layout = ui::Layout::default();
            terminal.draw(|frame| layout = ui::draw(frame, &app))?;
            if layout.body.height != app.layout.body.height {
                app.preview_at = Instant::now();
            }
            app.layout = layout;
            dirty = false;
        }
        if app.focus_after_layout() {
            dirty = true;
            continue;
        }
        if updates.tick(&mut app) {
            dirty = true;
            continue;
        }
        if !app.trees.is_empty() {
            previews.schedule(&mut app);
        }
        let wait = if app.attached { 25 } else { 160 };
        let mut timeout = app.feedback.timeout(Duration::from_millis(wait));
        if let Some(deadline) = app.layout.next_frame {
            timeout = timeout.min(deadline.saturating_duration_since(Instant::now()));
        }
        if event::poll(timeout)? {
            let e = event::read()?;
            let motion = matches!(&e, Event::Mouse(m) if m.kind == MouseEventKind::Moved);
            dirty |= app.redraw_for_input(&e);
            match app.handle(e) {
                Ok(false) => {
                    if let Some(layout) = &mut store {
                        layout.save(&mut app)?;
                    }
                    return Ok(());
                }
                Err(err) => {
                    app.error = Some(clean(&err));
                    dirty = true
                }
                _ => dirty |= !app.attached && !motion,
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    match start() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("slc: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn config_dir() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".config")))
        .filter(|dir| dir.is_absolute())
        .map(|d| d.join("slc"))
}

fn setting(name: &str) -> Result<Option<String>, String> {
    let Some(dir) = config_dir() else {
        return Ok(None);
    };
    match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read slc/{name} · {e}")),
    }
}

fn start() -> io::Result<()> {
    let Some(startup) = cli::run(env::args_os().skip(1).collect())? else {
        return Ok(());
    };
    let mut app = App::from_paths(startup.paths, startup.shared)?;
    let preferred = startup.preferred.as_deref().and_then(|p| app.index_at(p));
    if let Some(i) = preferred {
        app.selected = i;
    }
    match settings::Preferences::load() {
        Ok(value) => app.preferences = value,
        Err(e) => app.error = Some(clean(&e)),
    }
    if let Err(e) = theme::init(app.preferences.theme.preset()) {
        app.error = Some(clean(&e));
    }
    let store = startup.layout.and_then(|key| {
        layout_store::Store::open(key, &mut app, preferred)
            .map_err(|e| {
                app.error = Some(format!("Layout disabled · {}", clean(&e.to_string())));
            })
            .ok()
    });
    ratatui::run(|terminal| {
        execute!(io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
        let result = run(terminal, app, store);
        execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste)?;
        result
    })
}

#[cfg(test)]
mod tests;
