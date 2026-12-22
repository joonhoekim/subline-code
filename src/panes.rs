//! Convert a saved dock tree to cell rectangles. A temporary screen resize
//! never rewrites the worktree's layout or closes a tab.
use crate::{
    App, Page,
    dock::{Dock, Edge},
    files::Preview,
    live::Live,
    sessions::clean,
};
use ratatui::layout::{Position, Rect};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Divider {
    pub path: Vec<usize>,
    pub area: Rect,
    pub line: Rect,
    pub horizontal: bool,
}
impl Divider {
    pub fn ratio(&self, p: Position) -> u16 {
        let (position, size) = if self.horizontal {
            (p.x.saturating_sub(self.area.x), self.area.width)
        } else {
            (p.y.saturating_sub(self.area.y), self.area.height)
        };
        (u32::from(position) * 1000 / u32::from(size - 1)).min(1000) as u16
    }
}
#[derive(Clone, Copy)]
pub struct Pane {
    pub tab: usize,
    pub area: Rect,
}
impl Pane {
    pub fn body(self) -> Rect {
        Rect::new(
            self.area.x + 1,
            self.area.y + 2,
            self.area.width - 2,
            self.area.height - 2,
        )
    }
    pub fn drop_zone(self, p: Position) -> (Option<Edge>, Rect) {
        let area = self.area;
        let x = u32::from(p.x - area.x) * 100 / u32::from(area.width);
        let y = u32::from(p.y - area.y) * 100 / u32::from(area.height);
        let mut r = area;
        let edge = if x.min(100 - x) < y.min(100 - y) && !(25..75).contains(&x) {
            r.width /= 2;
            if x < 25 {
                Some(Edge::Left)
            } else {
                r.x = area.right() - r.width;
                Some(Edge::Right)
            }
        } else if !(25..75).contains(&y) {
            r.height /= 2;
            if y < 25 {
                Some(Edge::Top)
            } else {
                r.y = area.bottom() - r.height;
                Some(Edge::Bottom)
            }
        } else {
            None
        };
        (edge, r)
    }
}

#[derive(Default)]
pub struct Geometry {
    pub panes: Vec<Pane>,
    pub dividers: Vec<Divider>,
}
impl Geometry {
    fn minimum(node: &Dock, axis: bool) -> u16 {
        match node {
            Dock::Tab(_) => {
                if axis {
                    17
                } else {
                    5
                }
            }
            Dock::Split {
                horizontal,
                children,
                ..
            } => {
                let a = Self::minimum(&children[0], axis);
                let b = Self::minimum(&children[1], axis);
                if *horizontal == axis {
                    a.saturating_add(b).saturating_add(1)
                } else {
                    a.max(b)
                }
            }
        }
    }
    pub fn at(&self, p: Position) -> Option<Pane> {
        self.panes
            .iter()
            .find(|pane| pane.area.contains(p))
            .copied()
    }
    pub fn build(&mut self, root: &Dock, active: usize, area: Rect) {
        if !self.add(root, area, &mut Vec::new()) {
            self.panes.clear();
            self.dividers.clear();
            self.panes.push(Pane { tab: active, area });
        }
    }
    fn add(&mut self, node: &Dock, area: Rect, path: &mut Vec<usize>) -> bool {
        match node {
            Dock::Tab(tab) => self.panes.push(Pane { tab: *tab, area }),
            Dock::Split {
                horizontal,
                ratio,
                children,
            } => {
                let available = if *horizontal {
                    area.width - 1
                } else {
                    area.height - 1
                };
                let min = Self::minimum(&children[0], *horizontal);
                let other = Self::minimum(&children[1], *horizontal);
                if available < min.saturating_add(other) {
                    return false;
                }
                let n = ((u32::from(available) * u32::from(*ratio) + 500) / 1000) as u16;
                let n = n.clamp(min, available - other);
                let (mut a, mut line, mut b) = (area, area, area);
                if *horizontal {
                    a.width = n;
                    line.x = a.right();
                    line.width = 1;
                    b.x = line.right();
                    b.width = available - n;
                } else {
                    a.height = n;
                    line.y = a.bottom();
                    line.height = 1;
                    b.y = line.bottom();
                    b.height = available - n;
                }
                self.dividers.push(Divider {
                    path: path.clone(),
                    area,
                    line,
                    horizontal: *horizontal,
                });
                for (i, r) in [a, b].into_iter().enumerate() {
                    path.push(i);
                    if !self.add(&children[i], r, path) {
                        return false;
                    }
                    path.pop();
                }
            }
        }
        true
    }
}

pub enum Passive {
    File(Box<Preview>),
    Diff(Vec<String>),
    Terminal(Box<Live>),
    Error(String),
}

impl App {
    pub fn prepare_panes(&mut self) {
        self.passive.clear();
        let w = &self.trees[self.selected];
        let (Some(active), Some(tree)) = (w.active, &w.dock) else {
            return;
        };
        for (i, tab) in w.tabs.iter().enumerate() {
            if i == active || !tree.contains(i) {
                continue;
            }
            let result = match &tab.page {
                Page::File(path) => Preview::load(path, tab.top).map(|file| {
                    file.set_view(tab.text_view);
                    Passive::File(Box::new(file))
                }),
                Page::Diff(path) => w.changes.diff(&w.tree.root, path).map(Passive::Diff),
                Page::Terminal(_) => Ok(Passive::Terminal(Box::default())),
                _ => continue,
            };
            self.passive
                .insert(i, result.unwrap_or_else(|e| Passive::Error(clean(&e))));
        }
        self.preview_at = Instant::now();
    }

    pub fn file_preview(&self, index: usize) -> Option<&Preview> {
        if self.current().active == Some(index) {
            self.current().files.preview()
        } else if let Some(Passive::File(file)) = self.passive.get(&index) {
            Some(file)
        } else {
            None
        }
    }

    pub fn adjust_file(&mut self, index: usize, adjust: impl FnOnce(&Preview)) {
        let Some(file) = self.file_preview(index) else {
            return;
        };
        adjust(file);
        let (top, view) = (file.top(), file.view());
        let tab = &mut self.current_mut().tabs[index];
        tab.top = top;
        tab.text_view = view;
    }

    pub fn scroll_pane(&mut self, pane: Pane, delta: i32) {
        if matches!(self.current().tabs[pane.tab].page, Page::Terminal(_)) {
            let history = if self.current().active == Some(pane.tab) {
                if self.attached {
                    return;
                }
                self.live.history()
            } else if let Some(Passive::Terminal(live)) = self.passive.get(&pane.tab) {
                live.history()
            } else {
                return;
            };
            let tab = &mut self.current_mut().tabs[pane.tab];
            tab.top = tab
                .top
                .saturating_add_signed(-(delta as isize))
                .min(history);
            self.preview_at = Instant::now();
            return;
        }
        if self.current().active == Some(pane.tab) {
            self.scroll(delta);
            return;
        }
        let tab = &mut self.trees[self.selected].tabs[pane.tab];
        let end = match self.passive.get(&pane.tab) {
            Some(Passive::File(file)) => {
                file.scroll(delta);
                tab.top = file.top();
                tab.text_view = file.view();
                return;
            }
            Some(Passive::Diff(lines)) => lines.len().saturating_sub(pane.body().height as usize),
            _ => return,
        };
        tab.top = tab
            .top
            .min(end)
            .saturating_add_signed(delta as isize)
            .min(end);
    }
}

// One worker, no queued polling cycles. Late replies are accepted only for
// the session still visible at that tab, never for a live input connection.
use std::sync::mpsc;
use subline_terminal_proto::Screen;
struct Peek {
    tab: usize,
    offset: usize,
    session: u64,
    rows: u16,
}
pub struct Previews {
    request: mpsc::SyncSender<Vec<Peek>>,
    answers: mpsc::Receiver<(Peek, Result<Screen, String>)>,
}
impl Previews {
    pub fn start() -> Self {
        let (request, jobs) = mpsc::sync_channel::<Vec<Peek>>(0);
        let (publish, answers) = mpsc::channel();
        std::thread::spawn(move || {
            for batch in jobs {
                for peek in batch {
                    let result = Live::preview(peek.session, peek.rows, peek.offset);
                    let failed = result.is_err();
                    if publish.send((peek, result)).is_err() {
                        return;
                    }
                    if failed {
                        break;
                    }
                }
            }
        });
        Self { request, answers }
    }
    pub fn schedule(&self, app: &mut App) {
        if Instant::now() < app.preview_at || app.offline {
            return;
        }
        let w = app.current();
        let mut jobs = Vec::new();
        for p in &app.layout.geometry.panes {
            if let Page::Terminal(id) = w.tabs[p.tab].page
                && !(app.attached && w.active == Some(p.tab))
                && w.session(id).is_some()
            {
                jobs.push(Peek {
                    tab: p.tab,
                    offset: w.tabs[p.tab].top,
                    session: id,
                    rows: p.body().height,
                });
            }
        }
        if !jobs.is_empty() && self.request.try_send(jobs).is_ok() {
            app.preview_at = Instant::now() + Duration::from_millis(800);
        }
    }
    pub fn update(&self, app: &mut App) -> bool {
        let mut dirty = false;
        for (peek, result) in self.answers.try_iter() {
            let w = app.current();
            if w.session(peek.session).is_none()
                || w.tabs.get(peek.tab).is_none_or(|tab| {
                    tab.page != Page::Terminal(peek.session) || tab.top != peek.offset
                })
            {
                continue;
            }
            let active = w.active == Some(peek.tab);
            if active && app.attached {
                continue;
            }
            let screen = match result {
                Ok(screen) => screen,
                Err(e) => {
                    app.preview_at = Instant::now() + Duration::from_secs(2);
                    if active {
                        app.error = Some(clean(&e));
                        dirty = true
                    }
                    continue;
                }
            };
            app.current_mut().tabs[peek.tab].top = screen.offset;
            if active {
                dirty |= app.live.set_preview(screen)
            } else if let Some(Passive::Terminal(live)) = app.passive.get_mut(&peek.tab) {
                dirty |= live.set_preview(screen)
            }
        }
        dirty
    }
}
