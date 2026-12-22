//! The difference between the file on disk and the text being edited.
use super::merge::{self, Row};
use crate::{files::expand, theme};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
};

pub struct Compare {
    rows: Vec<(char, String)>,
    top: usize,
    height: usize,
}

impl Compare {
    /// The first changed row is in view.
    pub fn new(disk: &[String], mine: &[String]) -> Self {
        let digits = disk.len().max(mine.len()).to_string().len();
        let row = |sign: char, number: usize, text: &str| {
            let text = expand(text).0;
            (sign, format!("{:>digits$} {sign} {text}", number + 1))
        };
        let rows = merge::rows(disk, mine).into_iter().map(|r| match r {
            Row::Gap(count) => ('…', format!("{:>digits$}   {count} equal lines", "…")),
            Row::Same(n, text) => row(' ', n, &text),
            Row::Old(n, text) => row('−', n, &text),
            Row::New(n, text) => row('+', n, &text),
        });
        Self {
            rows: rows.collect(),
            top: 0,
            height: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn page(&self) -> i32 {
        self.height.saturating_sub(1).max(1) as i32
    }

    pub fn scroll(&mut self, delta: i32) {
        let last = self.rows.len().saturating_sub(self.height);
        self.top = self.top.saturating_add_signed(delta as isize).min(last);
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect) {
        let p = theme::get();
        let mut lines = area.rows();
        let Some(head) = lines.next() else {
            return;
        };
        let title = Line::from(vec![
            " − on disk".fg(p.red),
            "   + your text".fg(p.mint),
            "   Esc goes back".fg(p.muted),
        ]);
        f.buffer_mut().set_style(head, Style::new().bg(p.side));
        f.render_widget(title, head);
        self.height = area.height as usize - 1;
        self.scroll(0);
        for (row, (sign, text)) in lines.zip(&self.rows[self.top..]) {
            let ink = match sign {
                '−' => p.red,
                '+' => p.mint,
                '…' => p.muted,
                _ => p.text,
            };
            f.buffer_mut().set_stringn(
                row.x + 1,
                row.y,
                text,
                row.width.saturating_sub(1).into(),
                ink,
            );
        }
    }
}
