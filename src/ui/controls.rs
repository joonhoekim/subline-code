//! Draw pointer feedback from the same rectangles used for dispatch.
use super::*;
use crossterm::event::{Event, KeyEventKind, MouseButton, MouseEventKind};
use std::time::{Duration, Instant};

fn tint(base: Color, ink: Color, percent: u16) -> Option<Color> {
    let (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) = (base, ink) else {
        return None;
    };
    let mix =
        |a: u8, b: u8| ((u16::from(a) * (100 - percent) + u16::from(b) * percent) / 100) as u8;
    Some(Color::Rgb(mix(r, x), mix(g, y), mix(b, z)))
}

pub(super) fn keycap(key: &str) -> Span<'static> {
    let p = theme::get();
    let bg = tint(p.base, p.blue, 17).unwrap_or(p.selected);
    key.to_owned().fg(p.blue).bg(bg).bold()
}

#[derive(Default)]
pub(crate) struct Feedback {
    target: Option<(Rect, Action)>,
    pressed_until: Option<Instant>,
}

impl Feedback {
    pub fn changes(&self, layout: &Layout, e: &Event) -> bool {
        match e {
            Event::Mouse(m) if m.kind == MouseEventKind::Moved => {
                self.target != layout.target((m.column, m.row).into())
            }
            Event::Key(k) => self.target.is_some() && k.kind != KeyEventKind::Release,
            _ => false,
        }
    }

    pub fn handle(&mut self, layout: &Layout, e: &Event) {
        use MouseEventKind::*;
        match e {
            Event::Mouse(m)
                if matches!(
                    m.kind,
                    Moved | Down(MouseButton::Left) | Up(MouseButton::Left)
                ) =>
            {
                let target = layout.target((m.column, m.row).into());
                if matches!(m.kind, Down(_)) {
                    // Down and up can arrive together for a tap.
                    self.pressed_until =
                        target.map(|_| Instant::now() + Duration::from_millis(130));
                } else if self.target != target {
                    self.pressed_until = None;
                }
                self.target = target;
            }
            Event::Key(k) if k.kind == KeyEventKind::Release => {}
            Event::Mouse(_) | Event::Resize(..) | Event::Key(_) | Event::FocusLost => {
                *self = Self::default()
            }
            _ => {}
        }
    }

    pub fn expire(&mut self, now: Instant) -> bool {
        if self.pressed_until.is_some_and(|end| end <= now) {
            self.pressed_until = None;
            return true;
        }
        false
    }

    pub fn timeout(&self, wait: Duration) -> Duration {
        self.pressed_until.map_or(wait, |end| {
            wait.min(end.saturating_duration_since(Instant::now()))
        })
    }

    pub(super) fn draw(&self, f: &mut Frame, layout: &Layout) {
        let Some(target @ (area, action)) = self.target else {
            return;
        };
        let Some(index) = layout.targets.iter().rposition(|t| *t == target) else {
            return;
        };
        let p = theme::get();
        let front = &layout.targets[index + 1..];
        let pressed = self.pressed_until.is_some();
        let buffer = f.buffer_mut();
        for r in area.intersection(layout.screen).rows() {
            for x in r.left()..r.right() {
                // A tab's close button and other nested actions have their own state.
                if front.iter().any(|(rect, _)| rect.contains((x, r.y).into())) {
                    continue;
                }
                let cell = &mut buffer[(x, r.y)];
                if matches!(
                    action,
                    Action::Preference(crate::settings::Control::Choose(
                        crate::settings::Field::Theme | crate::settings::Field::TerminalTheme,
                        _
                    ))
                ) {
                    // Keep each sample's colours intact while pointing at it.
                    if cell.symbol() != " " {
                        cell.modifier.insert(ratatui::style::Modifier::UNDERLINED);
                    }
                } else if pressed {
                    cell.set_fg(p.base).set_bg(p.blue);
                } else if cell.bg == p.mint {
                    cell.set_bg(p.blue);
                } else if let Some(background) = tint(cell.bg, p.mint, 24) {
                    cell.set_bg(background);
                } else {
                    cell.modifier.insert(ratatui::style::Modifier::REVERSED);
                }
            }
        }
    }
}

impl Layout {
    fn target(&self, at: Position) -> Option<(Rect, Action)> {
        self.targets
            .iter()
            .rev()
            .find(|(r, _)| r.contains(at))
            .copied()
    }

    pub fn hit(&self, at: Position) -> Option<Action> {
        self.target(at).map(|(_, action)| action)
    }
    pub(super) fn button(
        &mut self,
        f: &mut Frame,
        area: Rect,
        title: &str,
        selected: bool,
        action: Action,
    ) {
        self.shortcut(f, area, "", title, selected, action);
    }

    pub(super) fn shortcut(
        &mut self,
        f: &mut Frame,
        area: Rect,
        key: &str,
        title: &str,
        selected: bool,
        action: Action,
    ) {
        let p = theme::get();
        let mut label = title.to_owned().fg(p.text);
        if selected {
            if action == Action::Sessions(SessionAction::New) {
                paint(f, area, p.mint);
                label = label.fg(p.base).bold();
            } else {
                paint(f, area, p.selected);
                label = label.fg(p.mint);
            }
        }
        let mut parts = Vec::new();
        let room = (area.width as usize).saturating_sub(title.width() + key.width());
        if !key.is_empty() && room > 0 {
            if room >= 3 {
                parts.push(keycap(&format!(" {key} ")));
            } else {
                parts.push(keycap(key));
            }
            parts.push(Span::raw(" "));
        }
        parts.push(label);
        row(f, area, 0, Line::from(parts).centered());
        self.add(area, action);
    }
}
