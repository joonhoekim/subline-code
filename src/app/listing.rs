//! The list of worktrees: its order, what it leaves out and the filter.
use super::*;
use crate::{
    cleanup,
    listing::{self, FILTER as LIMIT, SETTINGS},
    overlay::Flow,
    remove,
    widgets::{self, Edit},
};
use crossterm::event::Event;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ListingAction {
    /// Offer what can be chosen for the list.
    Menu,
    /// The setting by its place in `listing::SETTINGS`, and the choice.
    Choose(usize, usize),
    Filter,
    Unfilter,
    /// Choose a worktree together with others.
    Mark(usize),
    ClearMarks,
    /// Remove the chosen worktrees.
    Remove,
    /// End what runs in the chosen worktrees.
    End,
    /// Look for worktrees that can go.
    CleanUp,
    Unread(usize, bool),
    /// Move a worktree up or down among those of its project.
    Move(usize, i32),
    MoveProject(usize, i32),
}

pub const ARRANGE: Command = Command {
    id: "worktrees.arrange",
    name: "Arrange worktrees…",
    place: Place::Window,
    bindings: &[char('V')],
    help: HelpRow::Row(
        &["worktrees.filter", "worktrees.arrange"],
        "Find a worktree / order, groups and what to leave out",
    ),
    action: |_| Some(Action::Listing(ListingAction::Menu)),
    available: |app| !app.trees.is_empty(),
};
pub const FILTER: Command = Command {
    id: "worktrees.filter",
    name: "Filter worktrees…",
    place: Place::Window,
    bindings: &[char('G')],
    help: HelpRow::Shared,
    action: |_| Some(Action::Listing(ListingAction::Filter)),
    available: |app| !app.trees.is_empty(),
};
pub const UNFILTER: Command = Command {
    id: "worktrees.unfilter",
    name: "Clear the filter of worktrees",
    place: Place::Window,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| {
        (!app.focus_right && app.listing.open).then_some(Action::Listing(ListingAction::Unfilter))
    },
    available: |app| app.listing.open,
};

pub const MARK: Command = Command {
    id: "worktrees.mark",
    name: "Select worktree",
    place: Place::Window,
    bindings: &[char('K')],
    help: HelpRow::Row(
        &["worktrees.mark"],
        "Select several worktrees to remove or end their sessions",
    ),
    action: |app| (!app.focus_right).then_some(Action::Listing(ListingAction::Mark(app.selected))),
    available: |app| !app.trees.is_empty(),
};
pub const CLEAR_MARKS: Command = Command {
    id: "worktrees.clear-marks",
    name: "Clear selected worktrees",
    place: Place::Window,
    bindings: &[Binding::new(Key::Esc)],
    help: HelpRow::Shared,
    action: |app| {
        (!app.focus_right && !app.listing.marked.is_empty())
            .then_some(Action::Listing(ListingAction::ClearMarks))
    },
    available: |app| !app.listing.marked.is_empty(),
};
pub const CLEAN_UP: Command = Command {
    id: "worktrees.clean-up",
    name: "Clean up worktrees…",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |_| Some(Action::Listing(ListingAction::CleanUp)),
    available: |app| app.trees.iter().any(|w| worktrees::linked(&w.tree)),
};
pub const UNREAD: Command = Command {
    id: "worktrees.unread",
    name: "Mark as unread",
    place: Place::Window,
    bindings: &[],
    help: HelpRow::Shared,
    action: |app| Some(Action::Listing(ListingAction::Unread(app.selected, true))),
    available: |app| !app.trees.is_empty(),
};

impl ListingAction {
    pub fn keeps_terminal(self) -> bool {
        !matches!(self, Self::Filter | Self::End)
    }

    pub fn run(self, app: &mut App) -> Result<(), String> {
        match self {
            Self::Menu => app.open_arrange_menu(),
            Self::Choose(setting, choice) => {
                app.preferences.choose(SETTINGS[setting], choice);
                app.listing.refresh();
                app.workspace_view.follow();
            }
            Self::Filter => {
                app.focus_right = false;
                app.wide = false;
                app.listing.filter.move_to_end();
                (app.listing.open, app.listing.typing) = (true, true);
                app.listing.at = 0;
            }
            Self::Unfilter => {
                app.listing.unfilter();
                app.workspace_view.follow();
            }
            Self::Mark(i) => app.mark_worktree(i, false),
            Self::ClearMarks => app.listing.clear_marks(),
            Self::Remove => {
                let roots: Vec<_> = app.marked().iter().map(|&i| app.roots[i].clone()).collect();
                let dialog = cleanup::Dialog::of(app, &roots);
                app.overlay.open(dialog);
            }
            Self::End => app.ask_to_end_marked(),
            Self::CleanUp => {
                let dialog = cleanup::Dialog::propose(app);
                app.overlay.open(dialog);
            }
            Self::Unread(i, unread) => app.set_unread(i, unread),
            Self::Move(i, delta) => {
                if let Some(to) = app.beside_row(i, delta, false) {
                    app.move_row(i, to, false)?;
                }
            }
            Self::MoveProject(i, delta) => {
                if let Some(to) = app.beside_row(i, delta, true) {
                    app.move_row(i, to, true)?;
                }
            }
        }
        Ok(())
    }
}

impl App {
    /// The choices for the list, with a mark at those in use.
    pub fn arrange_menu(&self) -> Vec<(String, Action)> {
        let filter = Action::Listing(ListingAction::Filter);
        let mut rows = vec![(FILTER.name.to_owned(), filter)];
        for (i, setting) in SETTINGS.into_iter().enumerate() {
            let title = ["Order", "Group by", "Show", "Details"][i];
            for (n, option) in setting.options().iter().enumerate() {
                let on = self.preferences.choice(setting) == n;
                let mark = if on { "✓" } else { " " };
                let action = Action::Listing(ListingAction::Choose(i, n));
                rows.push((format!("{mark} {title}: {}", option.to_lowercase()), action));
            }
        }
        if (CLEAN_UP.available)(self) {
            let action = Action::Listing(ListingAction::CleanUp);
            rows.push((CLEAN_UP.name.into(), action));
        }
        rows
    }

    /// What the menu of a worktree offers for all that are chosen.
    pub fn marked_menu(&self) -> Vec<(String, Action)> {
        let marked = self.marked();
        let linked = |i: &&usize| worktrees::linked(&self.trees[**i].tree);
        let removable = marked.iter().filter(linked).count();
        let mut rows = vec![];
        if removable > 0 {
            let action = Action::Listing(ListingAction::Remove);
            rows.push((format!("Remove {removable} worktrees…"), action));
        }
        if marked.iter().any(|&i| !self.trees[i].sessions.is_empty()) {
            let action = Action::Listing(ListingAction::End);
            rows.push((
                format!("End sessions in {} worktrees…", marked.len()),
                action,
            ));
        }
        rows.push((
            CLEAR_MARKS.name.into(),
            Action::Listing(ListingAction::ClearMarks),
        ));
        rows
    }

    fn ask_to_end_marked(&mut self) {
        let marked = self.marked().into_iter();
        let ids = marked.flat_map(|i| self.trees[i].sessions.iter().map(|s| s.id));
        self.ask_to_end_sessions(ids.collect());
    }

    pub fn ask_to_end_one(&mut self, id: u64) {
        self.ask_to_end_sessions(vec![id]);
    }

    /// Name every session that ends, and end those only.
    fn ask_to_end_sessions(&mut self, ids: Vec<u64>) {
        let mut names = vec![];
        let mut sessions = vec![];
        for i in 0..self.trees.len() {
            for s in &self.trees[i].sessions {
                if !ids.contains(&s.id) {
                    continue;
                }
                names.push(format!("{} · {}", self.worktree_name(i), clean(s.label())));
                sessions.push((s.id, s.name.clone(), s.identity.clone()));
            }
        }
        if sessions.is_empty() {
            return;
        }
        // One is asked about as on the page Resources.
        if let [(_, name, _)] = &sessions[..] {
            let title = format!("End session {}?", clean(name));
            self.overlay.open(widgets::Confirm {
                title,
                note: "Its programs stop. The worktree stays as it is.".into(),
                items: names,
                button: "End",
                run: Box::new(move |app| {
                    app.end_now(sessions.clone());
                    Ok(Flow::Close)
                }),
            });
            return;
        }
        let title = format!("End {} sessions?", sessions.len());
        let note = "Their programs stop. The worktrees stay as they are.";
        // It scrolls and takes no answer before every name was on screen.
        let ask = widgets::Ask::new(title, note, names, vec![('e', "End")], |app, choice| {
            if choice.is_some() {
                app.end_now(sessions);
            }
            Ok(true)
        });
        self.overlay.open(ask);
    }

    fn end_now(&mut self, sessions: Vec<remove::Seen>) {
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let ended = remove::end_named(&sessions);
            let _ = send.send(ended.map_err(|e| e.to_string()));
        });
        self.sending = Some(receive);
        self.listing.clear_marks();
    }

    /// Keys for the filter of the list while it is typed. None leaves an event
    /// to the window.
    pub fn listing_input(&mut self, e: &Event) -> Option<Result<bool, String>> {
        if !self.listing.typing {
            return None;
        }
        // The field can be out of sight in a small window.
        if self.focus_right || self.layout.left.is_empty() {
            self.listing.typing = false;
            return None;
        }
        let changed = match e {
            Event::Paste(text) => {
                self.listing.filter.insert_clipped(text, LIMIT);
                true
            }
            Event::Key(k) => match k.code {
                Key::Esc => {
                    self.act(Action::Listing(ListingAction::Unfilter)).ok();
                    return Some(Ok(true));
                }
                Key::Enter => {
                    let row = self.listed().0.get(self.listing.at).copied();
                    self.act(Action::Listing(ListingAction::Unfilter)).ok();
                    let switch = |row: listing::Row| WorktreeAction::Switch(row.index);
                    return Some(match row {
                        Some(row) => self.act(Action::Worktrees(switch(row))),
                        None => Ok(true),
                    });
                }
                Key::Up | Key::Down => {
                    let last = self.listed().0.len().saturating_sub(1);
                    let by = if k.code == Key::Up { -1 } else { 1 };
                    let at = self.listing.at.saturating_add_signed(by);
                    self.listing.at = at.min(last);
                    self.workspace_view.follow();
                    return Some(Ok(true));
                }
                Key::Tab | Key::BackTab => {
                    self.listing.typing = false;
                    return None;
                }
                Key::Char(_) if self.listing.filter.len() >= LIMIT => return Some(Ok(true)),
                _ => match self.listing.filter.key(k) {
                    Ok(Edit::Ignored) => return None,
                    edit => edit == Ok(Edit::Changed),
                },
            },
            _ => return None,
        };
        if changed {
            self.listing.at = 0;
            self.workspace_view.follow();
        }
        Some(Ok(true))
    }
}
