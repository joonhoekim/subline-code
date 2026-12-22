use crate::app::{
    CommitAction, FileAction, ProjectAction, ReviewAction, StagingAction, TabAction, ViewAction,
    WorktreeAction,
};
use crate::{Action, App, Panel, panes::Divider};
use crossterm::event::{
    KeyModifiers,
    MouseButton::{Left, Right},
    MouseEvent,
    MouseEventKind::{Down, Drag as Dragging, ScrollDown, ScrollLeft, ScrollRight, ScrollUp, Up},
};
use ratatui::layout::Position;
use std::path::PathBuf;

pub enum Drag {
    Tab {
        index: usize,
        at: Option<Position>,
    },
    /// A worktree or, by its heading, a project in Workspace.
    Row {
        root: PathBuf,
        project: bool,
        /// Where the button went down.
        from: Position,
        /// Where the pointer is, once it left that line.
        at: Option<Position>,
    },
    Border(Divider),
    Sidebar(usize),
    /// Select lines of the diff in a tab.
    Lines(usize),
    /// Select text of the open file.
    Text(usize),
}

impl App {
    /// The worktree or project whose row is drawn at a position of Workspace,
    /// and whether it is the heading of a project.
    pub fn row_at(&self, p: Position) -> Option<(usize, bool)> {
        if !self.layout.left.contains(p) {
            return None;
        }
        match self.layout.hit(p)? {
            Action::Worktrees(WorktreeAction::Switch(i)) => Some((i, false)),
            Action::Projects(ProjectAction::Fold(i)) => Some((i, true)),
            _ => None,
        }
    }

    pub fn pointer(&mut self, m: MouseEvent) -> Result<bool, String> {
        let p = Position::new(m.column, m.row);
        if self.drag.is_none() && self.attached {
            let sent = match self.link_pointer(m) {
                Ok(false) => self.live.mouse(m, self.layout.body),
                taken => taken,
            };
            match sent {
                Ok(true) => return Ok(true),
                Err(err) => {
                    self.interrupted = true;
                    self.detach();
                    return Err(err);
                }
                Ok(false) => (),
            }
        }
        match m.kind {
            Down(Right) => {
                self.drag = None;
                self.point_for_menu(p);
                self.open_menu(p);
            }
            Down(Left) => {
                self.drag = None;
                if let Some(action) = self.layout.hit(p) {
                    if let Action::Tabs(TabAction::Select(index)) = action {
                        if m.modifiers.intersects(
                            KeyModifiers::SHIFT | KeyModifiers::CONTROL | KeyModifiers::ALT,
                        ) {
                            self.mark_tab(index, m.modifiers.contains(KeyModifiers::SHIFT))?;
                            return Ok(true);
                        }
                        self.drag = Some(Drag::Tab { index, at: None });
                    } else if let Action::Worktrees(WorktreeAction::Switch(index)) = action
                        && self.layout.left.contains(p)
                    {
                        if m.modifiers.intersects(
                            KeyModifiers::SHIFT | KeyModifiers::CONTROL | KeyModifiers::ALT,
                        ) {
                            let range = m.modifiers.contains(KeyModifiers::SHIFT);
                            self.mark_worktree(index, range);
                            return Ok(true);
                        }
                        self.listing.clear_marks();
                        let root = self.roots[index].clone();
                        let open = self.act(action)?;
                        self.drag = Some(Drag::Row {
                            root,
                            project: false,
                            from: p,
                            at: None,
                        });
                        return Ok(open);
                    } else if let Action::Projects(ProjectAction::Fold(index)) = action {
                        // A click folds when the button is released.
                        self.drag = Some(Drag::Row {
                            root: self.roots[index].clone(),
                            project: true,
                            from: p,
                            at: None,
                        });
                    } else if let Action::Commit(CommitAction::Write(tab)) = action {
                        self.act(action)?;
                        self.commit_click(tab, p);
                    } else if let Action::View(ViewAction::Open(index)) = action
                        && self.current().panel == Panel::Changes
                        && m.modifiers.intersects(
                            KeyModifiers::SHIFT | KeyModifiers::CONTROL | KeyModifiers::ALT,
                        )
                    {
                        let mark = if m.modifiers.contains(KeyModifiers::SHIFT) {
                            StagingAction::MarkTo(index)
                        } else {
                            StagingAction::Mark(index)
                        };
                        return self.act(Action::Staging(mark));
                    } else {
                        if let Action::Review(ReviewAction::Point(tab, row, _)) = action {
                            if m.modifiers.contains(KeyModifiers::SHIFT)
                                && self.current().active == Some(tab)
                            {
                                self.look(Some(tab), |view| view.point(row, None, true));
                                return Ok(true);
                            }
                            let kept = self.act(action);
                            self.drag = Some(Drag::Lines(tab));
                            return kept;
                        }
                        return self.act(action);
                    }
                } else if let Some(d) = self
                    .layout
                    .geometry
                    .dividers
                    .iter()
                    .find(|d| d.line.contains(p))
                {
                    self.drag = Some(Drag::Border(d.clone()));
                } else if let Some(i) = self.layout.grips.iter().position(|r| r.contains(p)) {
                    self.drag = Some(Drag::Sidebar(i));
                } else if let Some(pane) = self.layout.geometry.at(p) {
                    if Some(pane.tab) != self.current().active {
                        return self.act(Action::Tabs(TabAction::Select(pane.tab)));
                    }
                    self.focus_right = false;
                    self.leave_find();
                    if !self.attached {
                        self.request_focus()
                    }
                    let tab = pane.tab;
                    if let Some(file) = self.file_preview(tab) {
                        file.press(p, m.modifiers.contains(KeyModifiers::SHIFT));
                        self.drag = Some(Drag::Text(tab));
                    }
                } else if self.layout.left.contains(p) || self.layout.right.contains(p) {
                    self.detach();
                    self.focus_right = self.layout.right.contains(p);
                }
            }
            Dragging(Left) | Up(Left) => {
                let release = matches!(m.kind, Up(Left));
                let Some(mut drag) = self.drag.take() else {
                    return Ok(true);
                };
                match &mut drag {
                    Drag::Border(d) => {
                        if let Some(tree) = self.current_mut().dock.as_mut() {
                            tree.resize(&d.path, d.ratio(p))
                        }
                    }
                    Drag::Lines(tab) => {
                        let tab = *tab;
                        if let Some(Action::Review(ReviewAction::Point(to, row, _))) =
                            self.layout.hit(p)
                        {
                            if to == tab {
                                self.look(Some(tab), |view| view.drag(row));
                            }
                        } else if !release && !self.layout.body.contains(p) {
                            // Past an edge the text follows.
                            let up = p.y < self.layout.body.y;
                            let by = if up { -1 } else { 1 };
                            self.look(Some(tab), |view| view.step(by, true));
                        }
                    }
                    Drag::Text(tab) if !release => {
                        self.adjust_file(*tab, |file| file.drag(p));
                    }
                    Drag::Text(_) => {}
                    Drag::Sidebar(i) => {
                        let size = if *i == 0 {
                            p.x.saturating_sub(self.layout.left.x)
                        } else {
                            self.layout.right.right().saturating_sub(p.x + 1)
                        };
                        self.widths[*i] = Some(size.clamp(if *i == 0 { 15 } else { 23 }, 70));
                    }
                    Drag::Row {
                        root,
                        project,
                        from: start,
                        ..
                    } if release => {
                        let from = self.roots.iter().position(|r| r == root);
                        let (Some(from), project) = (from, *project) else {
                            return Ok(true);
                        };
                        // The rows can move below a pointer that did not.
                        // That is a click and moves nothing.
                        if p.y == start.y {
                            return match project {
                                true => self.act(Action::Projects(ProjectAction::Fold(from))),
                                false => Ok(true),
                            };
                        }
                        return match self.row_at(p) {
                            Some((to, _)) if to != from => {
                                self.move_row(from, to, project).map(|()| true)
                            }
                            Some((_, true)) if project => {
                                self.act(Action::Projects(ProjectAction::Fold(from)))
                            }
                            _ => Ok(true),
                        };
                    }
                    Drag::Row { from, at, .. } => *at = (p.y != from.y).then_some(p),
                    Drag::Tab { index, at } => {
                        let index = *index;
                        if release {
                            if index >= self.current().tabs.len() {
                                return Ok(true);
                            }
                            if let Some(strip) = self.layout.tab_strip(p) {
                                let w = self.current();
                                let to = match self.layout.hit(p) {
                                    Some(
                                        Action::Tabs(TabAction::Select(i))
                                        | Action::Tabs(TabAction::Close(i)),
                                    ) => i,
                                    Some(Action::Tabs(TabAction::CloseActive)) => w.active.unwrap(),
                                    _ => strip
                                        .and_then(|i| w.group_tabs(i).last().copied())
                                        .unwrap_or(index),
                                };
                                if index == to {
                                    return self.act(Action::Tabs(TabAction::Select(index)));
                                }
                                let destination = w.tabs[to].group;
                                let move_pane =
                                    strip.is_some() && w.tabs[index].group != destination;
                                self.remember();
                                if move_pane {
                                    self.current_mut().place(index, destination, None)?;
                                }
                                self.current_mut().reorder(index, to);
                                if move_pane {
                                    self.focus_right = false;
                                    self.load()?;
                                } else {
                                    self.prepare_panes();
                                }
                            } else if let Some(pane) = self.layout.geometry.at(p) {
                                self.remember();
                                let (edge, _) = pane.drop_zone(p);
                                self.current_mut().place(index, pane.tab, edge)?;
                                self.focus_right = false;
                                self.load()?;
                            }
                        } else {
                            *at = Some(p)
                        }
                    }
                }
                if !release {
                    self.drag = Some(drag)
                }
            }
            ScrollLeft | ScrollRight | ScrollUp | ScrollDown
                if self.drag.is_none()
                    && (matches!(m.kind, ScrollLeft | ScrollRight)
                        || m.modifiers.contains(KeyModifiers::SHIFT))
                    && let Some(pane) = self.layout.geometry.at(p)
                    && pane.body().contains(p)
                    && (self.file_preview(pane.tab).is_some() || self.view(pane.tab).is_some()) =>
            {
                let delta = if matches!(m.kind, ScrollLeft | ScrollUp) {
                    -4
                } else {
                    4
                };
                if self.view(pane.tab).is_some() {
                    return self.act(Action::Review(ReviewAction::Pan(pane.tab, delta)));
                }
                return self.act(Action::Files(FileAction::Pan(pane.tab, delta)));
            }
            ScrollUp | ScrollDown if self.drag.is_none() => {
                let by = if matches!(m.kind, ScrollUp) { -1 } else { 1 };
                if self.layout.right.contains(p) {
                    self.current_mut().panel_view().scroll(by * 3)
                } else if self.layout.left.contains(p) {
                    self.workspace_view.scroll(by * 3)
                } else if let Some(strip) = self.layout.tab_strip(p) {
                    match strip {
                        Some(i) => self.current_mut().tabs[i].view.scroll(by),
                        None => self.current_mut().tab_view.scroll(by),
                    }
                } else if let Some(pane) = self.layout.geometry.at(p) {
                    self.scroll_pane(pane, by * 3)
                } else if self.current().active.is_none() && self.layout.body.contains(p) {
                    self.current_mut().overview.scroll(by)
                }
            }
            _ => (),
        }
        Ok(true)
    }
}
