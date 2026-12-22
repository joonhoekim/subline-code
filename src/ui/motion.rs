//! A frame is due only if a moving mark or label survived clipping and overlays.

use super::*;
use subline_terminal_proto::activity::{MotionStyle, TextEffect};
use unicode_segmentation::UnicodeSegmentation;

fn mix(a: Color, b: Color, weight: f32) -> Color {
    match (a, b) {
        (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) => {
            let channel = |a: u8, b: u8| (a as f32 + weight * (b as f32 - a as f32)).round() as u8;
            Color::Rgb(channel(r, x), channel(g, y), channel(b, z))
        }
        _ if weight >= 0.5 => b,
        _ => a,
    }
}

#[derive(Default)]
pub(super) struct Indicators {
    frame: Option<Motion>,
    positions: Vec<(Position, &'static str)>,
    letters: Vec<(Position, char, Color)>,
}

impl Indicators {
    pub(super) fn new(frame: Option<Motion>) -> Self {
        Self {
            frame,
            ..Self::default()
        }
    }

    pub(super) fn busy(&mut self, area: Rect, still: &'static str) -> &'static str {
        if let Some(frame) = self.frame
            && !area.is_empty()
        {
            self.positions
                .push((Position::new(area.x, area.y), frame.glyph()));
            frame.glyph()
        } else {
            still
        }
    }

    pub(super) fn session(&mut self, session: &Session, area: Rect) -> String {
        let mark = match session.activity.state {
            Some(State::Working) => self.busy(area, "●"),
            Some(State::Waiting) => "?",
            _ => "●",
        };
        format!("{mark} ")
    }

    pub(super) fn label(
        &mut self,
        area: Rect,
        state: Option<State>,
        text: String,
        ink: Color,
    ) -> Line<'static> {
        self.sentence(area, state, text, ink, self.frame)
    }

    pub(super) fn sample(
        &mut self,
        area: Rect,
        state: State,
        text: &str,
        effect: TextEffect,
    ) -> Line<'static> {
        let frame = self.frame.map(|f| f.with_text(effect, effect));
        self.sentence(area, Some(state), text.to_owned(), theme::get().text, frame)
    }

    fn sentence(
        &mut self,
        area: Rect,
        state: Option<State>,
        text: String,
        ink: Color,
        frame: Option<Motion>,
    ) -> Line<'static> {
        let state = state.unwrap_or(State::Idle);
        let p = theme::get();
        let ink = if state == State::Waiting { p.gold } else { ink };
        let Some(frame) = frame.filter(|m| m.effect(state) != TextEffect::Off && !area.is_empty())
        else {
            return Line::from(text.fg(ink));
        };
        // Keep the accent distinct when the active tab already uses the accent colour.
        let (accent, secondary, peak) = if state == State::Waiting {
            (p.text, mix(p.gold, p.red, 0.6), p.text)
        } else if ink == p.mint {
            (p.blue, p.gold, p.text)
        } else {
            (
                p.mint,
                if ink == p.blue { p.gold } else { p.blue },
                if ink == p.text { p.blue } else { p.text },
            )
        };
        let total = text.width().min(usize::from(area.width));
        let mut start = 0;
        let mut spans = Vec::new();
        for part in text.graphemes(true) {
            let width = part.width();
            if start + width > total {
                break;
            }
            let tint = frame.tint(state, start, width, total);
            let color = mix(
                mix(mix(ink, accent, tint.accent), secondary, tint.secondary),
                peak,
                tint.peak,
            );
            if width > 0 && !part.trim().is_empty() {
                self.letters.push((
                    Position::new(area.x + start as u16, area.y),
                    part.chars().next().unwrap(),
                    color,
                ));
            }
            spans.push(part.to_owned().fg(color));
            start += width;
        }
        Line::from(spans)
    }

    pub(super) fn strip(&self, style: MotionStyle) -> Line<'static> {
        let p = theme::get();
        let active = self.frame.map(Motion::index);
        let mut spans = Vec::new();
        for (i, glyph) in style.frames().into_iter().enumerate() {
            if i != 0 {
                spans.push(" ".into());
            }
            spans.push(match active.map(|step| step.abs_diff(i)) {
                Some(0) => glyph.fg(p.base).bg(p.mint).bold(),
                Some(1) => glyph.fg(p.blue),
                _ => glyph.fg(p.muted),
            });
        }
        Line::from(spans)
    }

    pub(super) fn progress(&mut self, area: Rect, message: &str, ink: Color) -> Line<'static> {
        let mark = self.busy(area, " ");
        let mut line = self.label(
            cut(area, 2, area.width),
            Some(State::Working),
            message.to_owned(),
            ink,
        );
        line.spans.insert(0, format!("{mark} ").fg(ink));
        line
    }

    pub(super) fn preview(&mut self, area: Rect, style: MotionStyle) -> &'static str {
        let glyph = style.glyph(self.frame.unwrap_or_default());
        if self.frame.is_some() {
            self.positions.push((Position::new(area.x, area.y), glyph));
        }
        glyph
    }

    pub(super) fn visible(&self, f: &mut Frame) -> bool {
        let buffer = f.buffer_mut();
        self.positions
            .iter()
            .any(|&(p, glyph)| buffer.cell(p).is_some_and(|cell| cell.symbol() == glyph))
            || self.letters.iter().any(|&(p, letter, color)| {
                buffer
                    .cell(p)
                    .is_some_and(|cell| cell.fg == color && cell.symbol().starts_with(letter))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::Duration;

    #[test]
    fn colour_runs_follow_graphemes_and_stop_at_the_last_visible_cell() {
        let text = "A가👩‍💻e\u{301}하";
        let area = Rect::new(3, 1, 7, 1);
        let frame = Motion::at(Duration::from_millis(900));
        let mut indicators = Indicators::new(Some(frame));
        let line = indicators.label(
            area,
            Some(State::Working),
            text.to_owned(),
            theme::get().blue,
        );
        assert_eq!(line.width(), 6);
        let parts: Vec<_> = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(parts, ["A", "가", "👩‍💻", "e\u{301}"]);
        let columns: Vec<_> = indicators.letters.iter().map(|(p, _, _)| p.x).collect();
        assert_eq!(columns, [3, 4, 6, 8]);
    }

    #[test]
    fn a_waiting_sentence_changes_only_ink_and_stops_under_an_overlay() {
        let mut terminal = Terminal::new(TestBackend::new(40, 2)).unwrap();
        let mut render = |ms| {
            let mut marks = Indicators::new(Some(Motion::at(Duration::from_millis(ms))));
            let area = Rect::new(2, 0, 25, 1);
            let sample = marks.label(
                area,
                Some(State::Waiting),
                "답변을 기다리는 중".to_owned(),
                theme::get().muted,
            );
            terminal
                .draw(|f| {
                    row(f, area, 0, sample.clone());
                    assert!(marks.visible(f));
                    f.render_widget(ClearOverlay, area);
                    assert!(!marks.visible(f));
                })
                .unwrap();
            sample
        };
        let first = render(0);
        let second = render(1800);
        assert_eq!(first.to_string(), second.to_string());
        assert_ne!(first.spans[0].style.fg, second.spans[0].style.fg);
    }
}
