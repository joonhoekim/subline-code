//! Terminals, the sessions behind them and keyboard focus.
use super::*;

use crate::{sessions, setup};
use subline_terminal_proto::{SessionId, web_wait};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SessionAction {
    Open(u64),
    /// Show or hide the members of a team.
    Team(u64),
    AllTeams,
    Connect,
    New,
    /// A new shell in the pane of a tab.
    NewIn(usize),
    /// Ask before the programs of a session stop.
    End(u64),
}

/// The link of a program that waits for an answer in a web page.
pub struct Reply {
    pub link: Option<(u64, String)>,
    checked: Instant,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            link: None,
            checked: Instant::now(),
        }
    }
}

pub const TEAMS: Command = Command {
    id: "sessions.teams",
    name: "Expand or fold teams",
    place: Place::Window,
    bindings: &[char('o')],
    help: HelpRow::Row(&["sessions.teams"], "Expand or fold teams in Workspace"),
    action: |app| (!app.focus_right).then_some(Action::Sessions(SessionAction::AllTeams)),
    available: |app| !app.focus_right,
};
pub const NEW: Command = Command {
    id: "sessions.new",
    name: "New shell",
    place: Place::Window,
    bindings: &[char('T')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Sessions(SessionAction::New)),
    available: |_| true,
};

pub const END: Command = Command {
    id: "sessions.end",
    name: "End session…",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| {
        app.terminal()
            .map(|id| Action::Sessions(SessionAction::End(id)))
    },
    available: |app| app.terminal().is_some(),
};

impl Action {
    pub fn starts_shell(self) -> bool {
        matches!(
            self,
            Action::Sessions(SessionAction::New | SessionAction::NewIn(_))
                | Action::Worktrees(WorktreeAction::Setup(_))
                | Action::Explorer(ExplorerAction::Selected(explorer::Verb::Shell))
        )
    }
}

impl SessionAction {
    pub fn keeps_terminal(self) -> bool {
        matches!(self, Self::Team(_) | Self::End(_))
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Team(id) => {
                app.workspace_view.hold();
                if !app.expanded_teams.remove(&id) {
                    app.expanded_teams.insert(id);
                }
            }
            Self::AllTeams => {
                app.workspace_view.follow();
                let groups = crate::agents::teams(&app.trees, &app.workers);
                let ids = groups[app.selected]
                    .iter()
                    .filter(|team| !team.members.is_empty())
                    .map(|team| team.lead.id);
                let expand = ids.clone().any(|id| !app.expanded_teams.contains(&id));
                for id in ids {
                    if expand {
                        app.expanded_teams.insert(id);
                    } else {
                        app.expanded_teams.remove(&id);
                    }
                }
            }
            Self::Open(id) => {
                // Also behind a tab that lost its connection. Opening it takes
                // up the session again.
                let listed = |w: &Worktree| w.sessions.iter().any(|s| s.id == id);
                let Some(owner) = app.trees.iter().position(listed) else {
                    return Ok(());
                };
                let page = Page::Terminal(id);
                if app.selected != owner {
                    app.switch(owner)?;
                }
                app.remember();
                app.current_mut().open(page);
                app.focus_right = false;
                app.load()?;
                app.request_focus();
            }
            Self::Connect => app.request_focus(),
            Self::End(id) => app.ask_to_end_one(id),
            Self::NewIn(i) => {
                app.remember();
                app.current_mut().select(i);
                app.focus_right = false;
                app.load()?;
                return Self::New.run(app);
            }
            Self::New => {
                let tree = app.current().tree.clone();
                let stores = app.stores.clone();
                app.start_session(String::new(), move || {
                    setup::program_in(&tree.root, &stores.load(&tree.project), vec![])
                });
            }
        }
        Ok(())
    }
}

impl App {
    pub fn terminal(&self) -> Option<u64> {
        match self.trees.get(self.selected)?.page() {
            Some(Page::Terminal(id)) => Some(*id),
            _ => None,
        }
    }

    pub fn detach(&mut self) {
        self.focus_session = None;
        self.attached = false;
        self.live.disconnect();
        self.preview_at = Instant::now();
    }

    pub fn regroup(&mut self) {
        if !self.offline {
            let rows = std::mem::take(&mut self.reports);
            self.update(Ok(rows));
        }
    }

    pub fn end_sessions(&mut self, ended: &HashSet<u64>) -> bool {
        if ended.is_empty() {
            return false;
        }
        let failed = self.launches.ended(ended);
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
        if failed.is_some() {
            self.error = failed;
            changed = true;
        }
        changed
    }

    pub fn live_ended(&mut self, id: u64) {
        self.end_sessions(&[id].into());
        self.reports.retain(|s| s.id != id);
        self.regroup();
    }

    pub fn update(&mut self, update: Result<Vec<Session>, String>) -> bool {
        let offline = update.is_err();
        let wrong_version = update
            .as_ref()
            .err()
            .and_then(|e| sessions::wrong_version(e));
        let rows = update.unwrap_or_default();
        let mut changed = self.offline != offline || self.wrong_version != wrong_version;
        self.wrong_version = wrong_version;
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
            self.closed.clear();
            self.before.noted.clear();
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

    /// Open the tab of a shell that was asked for.
    pub fn poll_start(&mut self) -> bool {
        if let Some(receiver) = &self.starting {
            let result = receiver.try_recv();
            if !matches!(result, Err(mpsc::TryRecvError::Empty)) {
                self.starting = None;
                match result {
                    Ok(Ok(id)) => {
                        self.launches.started(id);
                        self.open_started(id, None);
                    }
                    Ok(Err(e)) => self.error = Some(clean(&e)),
                    Err(_) => self.error = Some("Session launcher unavailable".into()),
                }
                return true;
            }
        }
        if let Some((id, time)) = self.pending {
            // The first directory report may already be outside this worktree.
            if self.reports.iter().any(|s| s.id == id) {
                self.pending = None;
                self.remember();
                if let Some(other) = self.beside.take()
                    && self.reports.iter().any(|s| s.id == other)
                {
                    self.current_mut().open(Page::Terminal(other));
                }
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
                self.error = Some("Session started. Check Agents.".into());
                return true;
            }
        }
        false
    }

    #[cfg(test)]
    pub fn pending_session(&self, id: u64) -> bool {
        self.pending.is_some_and(|(pending, _)| pending == id)
    }

    /// Open the tabs of sessions that were just started, as soon as they are
    /// listed. The first gets the keyboard.
    pub fn open_started(&mut self, id: u64, beside: Option<u64>) {
        self.beside = beside.filter(|other| *other != id);
        self.pending = Some((id, Instant::now()));
    }

    pub fn poll_reply(&mut self) -> bool {
        if self.reply.checked.elapsed() < Duration::from_millis(400) {
            return false;
        }
        self.reply.checked = Instant::now();
        let id = self.terminal().filter(|_| live::supports_web());
        let next = id.and_then(|id| Some((id, web_wait::pending(SessionId(id))?)));
        if self.reply.link == next {
            return false;
        }
        self.reply.link = next;
        true
    }

    pub fn poll_terminal(&mut self) -> bool {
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
            Ok(changed) => {
                if changed {
                    self.links.forget();
                }
                changed
            }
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

    pub fn request_focus(&mut self) {
        if let Some(id) = self.terminal()
            && self.current().session(id).is_some()
        {
            self.focus_right = false;
            self.focus_session = Some(id);
        }
    }

    // Apply focus after drawing so the selected pane's new dimensions reach the PTY.
    pub fn focus_after_layout(&mut self) -> bool {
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
}

#[cfg(test)]
mod tests;
