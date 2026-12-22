//! The page of keys and pointer gestures. Its rows come from the commands.
use super::*;
use crate::overlay::{Flow, Overlay};
use crossterm::event::{Event, MouseEventKind};
use std::cell::Cell;

#[derive(Default)]
pub(crate) struct Help {
    first: usize,
    /// The furthest the last frame could scroll.
    last: Cell<usize>,
}

impl Overlay for Help {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        let palette = theme::get();
        let a = f.area();
        let rows: Vec<_> = crate::app::help(app).collect();
        // Long keys need a wider column, but leave the text its room.
        let widest = rows.iter().map(|(key, _)| key.width()).max();
        let column = widest.unwrap_or(0).clamp(13, 23) + 2;
        let w = a.width.min(46 + column as u16);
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
        for (i, (key, text)) in rows.into_iter().skip(first).take(room).enumerate() {
            row(
                f,
                inner,
                i as u16 + 2,
                Line::from(vec![
                    keycap(&key),
                    " ".repeat(column.saturating_sub(key.width()).max(1)).into(),
                    text.fg(palette.text),
                ]),
            )
        }
        layout.targets.clear();
        let change = cut(strip(inner, inner.height - 1), 0, 14);
        let command = &crate::app::command::general::KEYS;
        layout.button(f, change, command.name, true, Action::Keys);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let close = match event {
            Event::Key(_) => true,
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
        let last = crate::app::help(&app).last().unwrap().1;
        assert!(!shown(&mut app).contains(last));
        let wheel = |app: &mut App, kind| pointer_event(app, (30, 5), kind);
        // Once for each row is always enough.
        for _ in 0..crate::app::help(&app).count() {
            wheel(&mut app, MouseEventKind::ScrollDown);
        }
        assert!(shown(&mut app).contains(last));
        wheel(&mut app, MouseEventKind::ScrollUp);
        assert!(!shown(&mut app).contains(last));
        wheel(&mut app, MouseEventKind::Down(MouseButton::Left));
        assert!(!app.overlay.is::<ui::Help>());
    }
}
