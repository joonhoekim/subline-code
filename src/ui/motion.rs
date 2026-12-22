//! A frame is due only if a moving mark survived clipping and overlays.

use super::*;
use subline_terminal_proto::activity::MotionStyle;

#[derive(Default)]
pub(super) struct Indicators {
    frame: Option<Motion>,
    positions: Vec<(Position, &'static str)>,
}

impl Indicators {
    pub(super) fn new(frame: Option<Motion>) -> Self {
        Self {
            frame,
            positions: Vec::new(),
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
        let mark = if session.activity.state == Some(State::Working) {
            self.busy(area, "●")
        } else {
            "●"
        };
        format!("{mark} ")
    }

    pub(super) fn label(&self, s: &Session, text: String, ink: Color) -> Line<'static> {
        let Some(frame) = self
            .frame
            .filter(|_| s.activity.state == Some(State::Working))
        else {
            return Line::from(text.fg(ink));
        };
        let word = State::Working.word();
        let prefix = text.strip_suffix(word).unwrap_or_default();
        let mut spans = vec![prefix.to_owned().fg(ink)];
        for (i, letter) in word.char_indices() {
            let color = match frame.index().abs_diff(i) {
                0 => theme::get().text,
                1 => theme::get().mint,
                _ => ink,
            };
            spans.push(letter.to_string().fg(color));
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

    pub(super) fn progress(&mut self, area: Rect, message: &str) -> String {
        format!("{} {message}", self.busy(area, " "))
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
    }
}
