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
    fn draw(&self, f: &mut Frame, _: &mut Layout, app: &App) {
        let palette = theme::get();
        let a = f.area();
        let rows: Vec<_> = crate::app::help(app).collect();
        let w = a.width.min(61);
        let h = a.height.min(rows.len() as u16 + 4);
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
        let room = usize::from(inner.height.saturating_sub(2));
        self.last.set(rows.len().saturating_sub(room));
        let first = self.first.min(self.last.get());
        for (i, (key, text)) in rows.into_iter().skip(first).take(room).enumerate() {
            row(
                f,
                inner,
                i as u16 + 2,
                Line::from(vec![
                    keycap(key),
                    " ".repeat(15usize.saturating_sub(key.width())).into(),
                    text.fg(palette.text),
                ]),
            )
        }
    }

    fn event(&mut self, _: &mut App, event: Event) -> Result<Flow, String> {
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
