//! Remove both halves of a wide character crossed by a popup border.
use ratatui::{
    buffer::{Buffer, CellWidth},
    layout::Rect,
    style::Modifier,
    widgets::{Clear, Widget},
};

pub(crate) struct ClearOverlay;

impl Widget for ClearOverlay {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        // A lead cell left of the popup would make the diff skip its first
        // column. Keep the underlying background on the exposed half at
        // either edge, without carrying over a link or text decoration.
        for y in area.top()..area.bottom() {
            for x in [area.left(), area.right()] {
                if x <= buf.area.left() || x >= buf.area.right() {
                    continue;
                }
                let lead = &buf[(x - 1, y)];
                if lead.cell_width() > 1 {
                    let bg = if lead.modifier.contains(Modifier::REVERSED) {
                        lead.fg
                    } else {
                        lead.bg
                    };
                    let outside = if x == area.left() { x - 1 } else { x };
                    let cell = &mut buf[(outside, y)];
                    cell.reset();
                    cell.set_bg(bg);
                }
            }
        }
        Clear.render(area, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        Terminal, backend::TestBackend, buffer::CellDiffOption, style::Color, widgets::Block,
    };

    #[test]
    fn popup_covers_split_glyphs_and_closing_it_restores_the_text() {
        let mut terminal = Terminal::new(TestBackend::new(10, 4)).unwrap();
        let popup = Rect::new(2, 0, 6, 4);
        let link = "slt-web:abcdefghijklmnopqrstuvwx.html#2/16";
        for open in [false, true, false] {
            terminal
                .draw(|f| {
                    let buf = f.buffer_mut();
                    for y in 0..4 {
                        for x in [1, 7] {
                            let cell = &mut buf[(x, y)];
                            cell.set_symbol("한").set_bg(Color::Blue);
                            if y == 1 {
                                crate::live::web_cell(cell, "한", 2, link);
                            }
                        }
                    }
                    crate::live::web_cell(&mut buf[(1, 2)], "a", 1, link);
                    if open {
                        f.render_widget(ClearOverlay, popup);
                        f.render_widget(Block::bordered(), popup);
                    }
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            if open {
                for (y, expected) in ["┌", "│", "│", "└"].into_iter().enumerate() {
                    assert_eq!(buf[(2, y as u16)].symbol(), expected);
                }
                for x in [1, 8] {
                    let blank = &buf[(x, 1)];
                    assert_eq!(blank.symbol(), " ");
                    assert_eq!(blank.bg, Color::Blue);
                    assert_eq!(blank.diff_option, CellDiffOption::None);
                }
                assert!(buf[(1, 2)].symbol().contains(link));
            } else {
                for x in [1, 7] {
                    assert_eq!(buf[(x, 0)].symbol(), "한");
                    assert!(buf[(x, 1)].symbol().contains(link));
                }
            }
        }
    }
}
