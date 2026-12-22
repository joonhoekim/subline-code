//! The page of keys and pointer gestures. Its rows come from the commands.
//! Arrows and paging keys move through it and any other key closes it.
use super::*;
use crate::{
    keys,
    overlay::{Flow, Overlay},
};
use crossterm::event::{Event, KeyCode, MouseEventKind};
use std::cell::Cell;

#[derive(Default)]
pub(crate) struct Help {
    first: usize,
    /// The furthest the last frame could scroll.
    last: Cell<usize>,
    /// Rows that the paging keys move by.
    page: Cell<usize>,
}

/// The rows as they fit into `width`. A text goes on below itself.
fn wrapped(rows: &[(String, &'static str)], column: usize, width: usize) -> Vec<Line<'static>> {
    let palette = theme::get();
    let mut lines = vec![];
    for (key, text) in rows {
        if key.is_empty() {
            lines.push(Line::from(text.fg(palette.gold).bold()));
            continue;
        }
        let at = column.max(key.width() + 1);
        let parts = ask::wrap(text, width.saturating_sub(at).max(8));
        for (n, part) in parts.into_iter().enumerate() {
            lines.push(match n {
                0 => Line::from(vec![
                    keycap(key),
                    " ".repeat(at - key.width()).into(),
                    part.fg(palette.text),
                ]),
                _ => Line::from(vec![" ".repeat(at).into(), part.fg(palette.text)]),
            });
        }
    }
    lines
}

impl Overlay for Help {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let palette = theme::get();
        let a = f.area();
        let rows = crate::app::help(app);
        // Long keys need a wider column, but leave the text its room.
        let widest = rows.iter().map(|(key, _)| key.width()).max();
        let most = usize::from(a.width / 3).clamp(13, 23);
        let column = widest.unwrap_or(0).clamp(13, most) + 2;
        let w = a.width.min(46 + column as u16);
        let rows = wrapped(&rows, column, usize::from(w.saturating_sub(4)));
        let h = a.height.min(rows.len() as u16 + 6);
        let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        f.render_widget(ClearOverlay, r);
        f.render_widget(
            Block::bordered()
                .border_style(Style::new().fg(palette.mint))
                .bg(palette.side),
            r,
        );
        let inner = inset(r, 2, 1);
        row(f, inner, 0, "Keyboard shortcuts".fg(palette.mint).bold());
        let room = usize::from(inner.height.saturating_sub(4));
        self.last.set(rows.len().saturating_sub(room));
        let first = self.first.min(self.last.get());
        self.page.set(room.saturating_sub(1).max(1));
        for (i, line) in rows.into_iter().skip(first).take(room).enumerate() {
            row(f, inner, i as u16 + 2, line);
        }
        layout.targets.clear();
        let change = cut(strip(inner, inner.height - 1), 0, 14);
        let command = &crate::app::command::general::KEYS;
        layout.button(f, change, command.name, true, Action::Keys);
        let hint = match self.last.get() {
            0 => "Esc  Close",
            _ => "↑ ↓  Scroll   Esc  Close",
        };
        let at = inner.width.saturating_sub(hint.width() as u16);
        if at > 14 {
            let area = cut(strip(inner, inner.height - 1), at, inner.width - at);
            row(f, area, 0, hint.fg(palette.muted));
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let close = match event {
            Event::Key(key) => {
                let by = match key.code {
                    _ if keys::lists::UP.pressed(&key) => -1,
                    _ if keys::lists::DOWN.pressed(&key) => 1,
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    KeyCode::PageUp => -(self.page.get() as isize),
                    KeyCode::PageDown | KeyCode::Char(' ') => self.page.get() as isize,
                    KeyCode::Home => isize::MIN,
                    KeyCode::End => isize::MAX,
                    _ => return Ok(Flow::Close),
                };
                let first = self.first.min(self.last.get());
                self.first = first.saturating_add_signed(by).min(self.last.get());
                false
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollDown => {
                    self.first = (self.first + 3).min(self.last.get());
                    false
                }
                MouseEventKind::ScrollUp => {
                    self.first = self.first.saturating_sub(3);
                    false
                }
                MouseEventKind::Down(_)
                    if app.layout.hit((m.column, m.row).into()) == Some(Action::Keys) =>
                {
                    return Ok(Flow::then(|app| app.act(Action::Keys)));
                }
                kind => matches!(kind, MouseEventKind::Down(_)),
            },
            _ => false,
        };
        Ok(if close { Flow::Close } else { Flow::Stay })
    }

    fn hides_feedback(&self) -> bool {
        true
    }

    fn outlives_session(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn every_key_can_be_reached_in_a_small_window_and_a_click_closes() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        app.act(Action::Help).unwrap();
        let shown = |app: &mut App| {
            let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
            terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
            terminal.backend().to_string()
        };
        let rows = crate::app::help(&app);
        let last = rows.last().unwrap().1;
        assert!(!shown(&mut app).contains(last));
        let wheel = |app: &mut App, kind| pointer_event(app, (30, 5), kind);
        // Once for each row is always enough.
        for _ in 0..rows.len() {
            wheel(&mut app, MouseEventKind::ScrollDown);
        }
        assert!(shown(&mut app).contains(last));
        wheel(&mut app, MouseEventKind::ScrollUp);
        assert!(!shown(&mut app).contains(last));
        // The keys go the same way, and one that does not move closes.
        key(&mut app, Key::End);
        assert!(shown(&mut app).contains(last));
        key(&mut app, Key::Home);
        assert!(shown(&mut app).contains(rows[1].1));
        key(&mut app, Key::PageDown);
        assert!(!shown(&mut app).contains(rows[1].1));
        assert!(app.overlay.is::<ui::Help>());
        key(&mut app, Key::Esc);
        assert!(!app.overlay.is::<ui::Help>());
        app.act(Action::Help).unwrap();
        wheel(&mut app, MouseEventKind::Down(MouseButton::Left));
        assert!(!app.overlay.is::<ui::Help>());
    }
}
