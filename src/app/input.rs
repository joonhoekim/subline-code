//! Where each key, click and paste goes: an open dialog first, then a
//! focused terminal, then the commands of the window.
use super::*;

use crossterm::event::{KeyEvent, KeyEventKind};

impl App {
    // Check before dispatch so closing an overlay also repaints an idle terminal.
    pub fn redraw_for_input(&self, e: &Event) -> bool {
        self.feedback.changes(&self.layout, e)
            || self.overlay.has(|o| o.follows_pointer())
            || !matches!(e, Event::Mouse(m) if m.kind == MouseEventKind::Moved)
                && (!self.attached
                    || self.overlay.is_open()
                    || matches!(e, Event::Resize(..) | Event::Mouse(_)))
    }

    /// A focused terminal redraws when its session does. A dialog opened from
    /// there has nothing else that shows it.
    pub fn redraw_after_input(&self) -> bool {
        !self.attached || self.overlay.is_open()
    }

    pub fn handle(&mut self, e: Event) -> Result<bool, String> {
        self.feedback.handle(&self.layout, &e);
        self.listing.input(&e);
        if matches!(e, Event::Resize(..) | Event::Key(_)) {
            self.drag = None;
        }
        if matches!(e, Event::Resize(..)) {
            self.preview_at = Instant::now();
            return self.resize_overlay();
        }
        if let Event::Key(k) = &e
            && k.kind == KeyEventKind::Release
        {
            return Ok(true);
        }
        if matches!(e, Event::Key(_) | Event::Paste(_)) && self.hands_off() {
            return Ok(true);
        }
        if self.interrupted && !self.overlay.has(|o| o.outlives_session()) {
            self.close_overlay();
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
        if self.overlay.is_open() {
            return self.overlay_event(e);
        }
        if self.trees.is_empty() {
            return self.empty_window(e);
        }
        self.check_writing();
        if let Event::Mouse(m) = e {
            return self.pointer(m);
        }
        if self.attached {
            if matches!(&e, Event::Key(k) if keys::leaves_terminal(k)) {
                self.detach()
            } else if matches!(&e, Event::Key(k) if keys::passes_terminal(k)
                && crate::jump::OPEN.shortcut().pressed(k))
            {
                return self.act(Action::Jump(JumpAction::Open));
            } else if !self.layout.body.is_empty() {
                // Keep the order the user pressed them in.
                let held = self.release_press();
                let program = self
                    .terminal()
                    .and_then(|id| self.trees[self.selected].session(id))
                    .and_then(|s| s.agent_program.as_deref());
                if let Err(err) = held.and_then(|()| self.live.input(e, program)) {
                    self.interrupted = true;
                    self.interrupted_session = self.terminal();
                    self.detach();
                    return Err(err);
                }
            }
            return Ok(true);
        }
        if self.is_writing() && !self.layout.body.is_empty() {
            return self.commit_input(e);
        }
        if let Some(result) = self.find_input(&e) {
            return result;
        }
        if let Some(result) = self.search_input(&e) {
            return result;
        }
        if let Some(result) = self.history_input(&e).or_else(|| self.blame_input(&e)) {
            return result;
        }
        if let Some(result) = self.past_input(&e) {
            return result;
        }
        if let Some(result) = self.listing_input(&e) {
            return result;
        }
        if let Some(result) = self.filter_input(&e) {
            return result;
        }
        match e {
            Event::Key(k) => self.key(k),
            _ => Ok(true),
        }
    }

    pub fn key(&mut self, k: KeyEvent) -> Result<bool, String> {
        let action = commands::find(self, &k);
        if action == Some(Action::Quit) {
            return self.act(Action::Quit);
        }
        if self.layout.body.is_empty() {
            return Ok(true);
        }
        self.error = None;
        // These wait for a session that is starting.
        if !matches!(
            action,
            Some(
                Action::Agents(AgentAction::Launch | AgentAction::Resume(_))
                    | Action::Sessions(SessionAction::New)
                    | Action::Settings
            )
        ) {
            self.pending = None;
            self.starting = None;
        }
        action.map_or(Ok(true), |action| self.act(action))
    }

    pub fn has_usage(&self) -> bool {
        self.preferences.usage && self.usage != usage::Usage::default()
    }

    /// Without a project there is only a button to open one.
    fn empty_window(&mut self, e: Event) -> Result<bool, String> {
        match e {
            Event::Key(k) => {
                let hears = |c: &Command| c.shortcut().pressed(&k);
                if k.code == Key::Esc || hears(&commands::QUIT) {
                    return Ok(false);
                }
                let opens = hears(&projects::OPEN) || hears(&worktrees::ADD);
                if k.code == Key::Enter || opens {
                    return self.act(Action::Projects(ProjectAction::Open));
                }
                // The others need a project.
                let general = [&commands::SETTINGS, &commands::KEYS, &commands::USAGE];
                match general.into_iter().find(|c| hears(c)) {
                    Some(command) => (command.action)(self).map_or(Ok(true), |a| self.act(a)),
                    None => Ok(true),
                }
            }
            Event::Mouse(m)
                if m.kind == MouseEventKind::Down(MouseButton::Left)
                    && let Some(
                        action @ (Action::Projects(ProjectAction::Open)
                        | Action::Settings
                        | Action::Usage
                        | Action::Quit),
                    ) = self.layout.hit((m.column, m.row).into()) =>
            {
                self.act(action)
            }
            _ => Ok(true),
        }
    }
}
