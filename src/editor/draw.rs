//! The editor's screen: a heading, the text, and what can be done below it.
use super::{Action, Editor, view::Look};
use crate::{
    keys::{Shortcut, close_editor, editor as keys},
    sessions::clean,
    theme,
    tree::fit,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use unicode_width::UnicodeWidthStr;

/// A button with its key, if it has one.
fn label(key: &Shortcut, name: &str) -> String {
    format!("{} {name}", key.key()).trim_start().into()
}

impl Editor<'_> {
    /// Draw buttons from the left while they fit. Returns where they end.
    fn draw_buttons(
        &mut self,
        f: &mut Frame,
        bar: Rect,
        buttons: &[(impl AsRef<str>, Action)],
    ) -> u16 {
        let p = theme::get();
        let mut x = bar.x;
        for (text, action) in buttons {
            let text = text.as_ref();
            let width = text.width() as u16 + 2;
            if x + width > bar.right() {
                break;
            }
            let area = Rect::new(x, bar.y, width, 1);
            f.render_widget(Line::from(text).centered().fg(p.mint).bold(), area);
            self.buttons.push((area, *action));
            x += width;
        }
        x
    }

    fn draw_search(&mut self, f: &mut Frame, area: Rect) {
        let p = theme::get();
        let Some(search) = &mut self.search else {
            return;
        };
        search.refresh(&self.buffer);
        f.buffer_mut().set_style(area, Style::new().bg(p.side));
        let field = (area.width / 2).clamp(8, 40);
        let status = search.status();
        for (row, second) in area.rows().zip([false, true]) {
            let label = if second { " Replace " } else { " Find    " };
            f.render_widget(label.fg(p.muted), row);
            let at = Rect::new(row.x + 9, row.y, field, 1).intersection(row);
            f.buffer_mut().set_style(at, Style::new().bg(p.selected));
            let text = if second { &search.with } else { &search.find };
            let focused = search.typing && search.replacing == second && !self.confirm;
            text.draw(f, at, focused, p.text);
            self.buttons.push((at, Action::Field(second)));
        }
        let case = if search.case { "✓ Aa" } else { "Aa" };
        for (row, second) in area.rows().zip([false, true]) {
            let x = row.x + 9 + field + 1;
            let rest = Rect::new(x.min(row.right()), row.y, row.right().saturating_sub(x), 1);
            if second {
                let all = [("Replace", Action::Replace), ("All", Action::ReplaceAll)];
                self.draw_buttons(f, rest, &all);
            } else {
                let ways = [
                    ("‹", Action::Step(-1)),
                    ("›", Action::Step(1)),
                    (case, Action::Case),
                ];
                let end = self.draw_buttons(f, rest, &ways);
                let left = Rect::new(end, row.y, row.right().saturating_sub(end), 1);
                f.render_widget(Line::from(format!(" {status}")).fg(p.gold), left);
            }
        }
    }

    fn draw_conflict(&mut self, f: &mut Frame, area: Rect) {
        let p = theme::get();
        let gone = self.conflict == Some(None);
        f.buffer_mut().set_style(area, Style::new().bg(p.selected));
        let mut buttons = vec![];
        if !gone {
            let compare = if self.compare.is_some() {
                "Edit"
            } else {
                "Compare"
            };
            buttons.push((label(&keys::COMPARE, compare), Action::Compare));
            if self.seen.is_some() {
                buttons.push((label(&keys::MERGE, "Merge"), Action::Merge));
            }
            buttons.push((label(&keys::THEIRS, "Take theirs"), Action::Theirs));
        }
        buttons.push((label(&keys::MINE, "Keep mine"), Action::Mine));
        let what = if gone {
            " Deleted on disk"
        } else {
            " Changed on disk"
        };
        let needed: usize = buttons.iter().map(|(text, _)| text.width() + 2).sum();
        // The choices matter more than the sentence.
        let start = if needed + what.width() < area.width.into() {
            f.render_widget(Line::from(what).fg(p.gold).bold(), area);
            what.width() as u16 + 1
        } else {
            0
        };
        let bar = Rect::new(area.x + start, area.y, area.width - start, 1);
        self.draw_buttons(f, bar, &buttons);
    }

    pub(super) fn draw(&mut self, f: &mut Frame) {
        let a = f.area();
        let p = theme::get();
        self.buttons.clear();
        f.render_widget(Block::new().bg(p.base).fg(p.text), a);
        if a.width < 32 || a.height < 4 {
            self.view.fit(Rect::default(), &self.buffer);
            f.render_widget("Enlarge to edit", a);
            return;
        }
        let name = clean(&self.path.file_name().unwrap_or_default().to_string_lossy());
        let mark = if self.is_dirty() { "●" } else { " " };
        let (line, byte) = self.buffer.cursor;
        let column = self.buffer.lines()[line][..byte].chars().count();
        let header = Rect { height: 1, ..a };
        let place = format!(" {}:{} ", line + 1, column + 1);
        let room = a.width.saturating_sub(place.len() as u16);
        f.render_widget(
            Line::from(fit(&format!(" {mark} {name}"), room))
                .fg(p.mint)
                .bold(),
            Rect {
                width: room,
                ..header
            },
        );
        f.render_widget(Line::from(place).right_aligned().fg(p.muted), header);

        let mut body = Rect::new(a.x, a.y + 1, a.width, a.height - 2);
        if self.conflict.is_some() {
            let row = Rect { height: 1, ..body };
            body = Rect {
                y: body.y + 1,
                height: body.height - 1,
                ..body
            };
            self.draw_conflict(f, row);
        }
        if self.search.is_some() && self.compare.is_none() {
            // In a very low window only the first field has room.
            let height = if body.height > 4 { 2 } else { 1 };
            body.height -= height;
            self.draw_search(f, Rect::new(a.x, body.bottom(), a.width, height));
        }
        self.view.fit(body, &self.buffer);
        if let Some(compare) = &mut self.compare {
            compare.draw(f, body);
        } else {
            if !self.away {
                self.view.follow(&self.buffer);
            }
            let splices = self.buffer.take_splices();
            self.colour.follow(splices, self.buffer.lines());
            let search = self.search.as_ref();
            let colours = |line: usize| self.colour.line(line);
            let look = Look {
                hits: search.map_or(&[], |s| &s.hits),
                current: search.and_then(|s| s.hit()),
                colours: &colours,
                focused: !self.confirm && !search.is_some_and(|s| s.typing),
            };
            self.view.draw(f, &self.buffer, &look);
        }

        let bar = Rect::new(a.x, a.bottom() - 1, a.width, 1);
        f.render_widget(Block::new().bg(p.side), bar);
        let wrap = if self.view.wrap {
            format!("✓ {}", label(&keys::WRAP, "Wrap"))
        } else {
            label(&keys::WRAP, "Wrap")
        };
        let buttons = if self.confirm {
            vec![
                (label(&close_editor::SAVE, "Save"), Action::Save),
                (label(&close_editor::DISCARD, "Discard"), Action::Discard),
                ("Esc Back".into(), Action::Cancel),
            ]
        } else if self.compare.is_some() {
            vec![("Esc Back".into(), Action::Compare)]
        } else {
            vec![
                (label(&keys::SAVE, "Save"), Action::Save),
                ("Esc Close".into(), Action::Close),
                (label(&keys::FIND, "Find"), Action::Find),
                (wrap, Action::Wrap),
            ]
        };
        let end = self.draw_buttons(f, bar, &buttons);
        let note = if self.confirm {
            "Unsaved changes"
        } else {
            self.message.as_str()
        };
        let status = if usize::from(a.right() - end) < note.width() {
            f.render_widget(Block::new().bg(p.side), header);
            header
        } else {
            Rect::new(end, bar.y, a.right() - end, 1)
        };
        f.render_widget(Line::from(note).fg(p.gold), status);
    }
}
