//! Convert the outer terminal's mouse reports into reports for the visible child grid.
use crossterm::event::{KeyModifiers as Mod, MouseButton, MouseEvent, MouseEventKind::*};
use ratatui::layout::Rect;
use subline_terminal_proto::Modes;

#[derive(Default)]
pub(super) struct Pointer {
    pressed: u8,
}

fn button(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

impl Pointer {
    pub(super) fn encode(
        &mut self,
        m: MouseEvent,
        area: Rect,
        cols: u16,
        rows: u16,
        modes: Modes,
    ) -> Option<Vec<u8>> {
        // Crossterm only supplies cell coordinates. Never send them as pixels.
        let width = cols.min(area.width);
        let height = rows.min(area.height);
        if !modes.mouse || modes.sgr_pixels || width == 0 || height == 0 {
            self.pressed = 0;
            return None;
        }
        let mut code = match m.kind {
            Down(b) => button(b),
            Up(b) if self.pressed & (1 << button(b)) != 0 => button(b),
            Drag(b)
                if self.pressed & (1 << button(b)) != 0
                    && (modes.mouse_drag || modes.mouse_motion) =>
            {
                32 + button(b)
            }
            Moved if modes.mouse_motion => 35,
            ScrollUp => 64,
            ScrollDown => 65,
            ScrollLeft => 66,
            ScrollRight => 67,
            _ => return None,
        };
        // Keep a captured gesture within the drawn grid, even if released over a sidebar.
        let release = matches!(m.kind, Up(_));
        let captured = release || matches!(m.kind, Drag(_));
        if !captured && !Rect::new(area.x, area.y, width, height).contains((m.column, m.row).into())
        {
            return None;
        }
        let x = m.column.saturating_sub(area.x).min(width - 1) + 1;
        // The preview and attached renderer both keep the bottom rows when clipped.
        let y = m.row.saturating_sub(area.y).min(height - 1) + 1 + (rows - height);
        if !modes.sgr_mouse && !captured && (x > 223 || y > 223) {
            return None;
        }
        match m.kind {
            Down(b) => self.pressed |= 1 << button(b),
            Up(b) => self.pressed &= !(1 << button(b)),
            _ => (),
        }
        code += 4 * m.modifiers.contains(Mod::SHIFT) as u8
            + 8 * m.modifiers.contains(Mod::ALT) as u8
            + 16 * m.modifiers.contains(Mod::CONTROL) as u8;
        if modes.sgr_mouse {
            let end = if release { 'm' } else { 'M' };
            return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
        }
        // Classic reports use single bytes and a shared release code.
        if release {
            code |= 3;
        }
        Some(vec![
            27,
            b'[',
            b'M',
            32 + code,
            32 + x.min(223) as u8,
            32 + y.min(223) as u8,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{MouseButton::*, MouseEventKind};

    fn event(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: Mod::NONE,
        }
    }

    #[test]
    fn capture_starts_in_the_child_and_ends_at_its_edge() {
        let mut p = Pointer::default();
        let area = Rect::new(10, 4, 80, 15);
        let modes = Modes {
            mouse: true,
            mouse_drag: true,
            sgr_mouse: true,
            ..Modes::default()
        };
        let mut at = |kind, x, y| p.encode(event(kind, x, y), area, 80, 15, modes);
        assert_eq!(at(Down(Left), 9, 4), None);
        assert_eq!(at(Drag(Left), 11, 5), None);
        assert_eq!(at(Down(Left), 10, 4).unwrap(), b"\x1b[<0;1;1M");
        assert_eq!(at(Drag(Left), 13, 7).unwrap(), b"\x1b[<32;4;4M");
        assert_eq!(at(Up(Left), 95, 2).unwrap(), b"\x1b[<0;80;1m");
        assert_eq!(at(Up(Left), 10, 4), None);
        assert_eq!(at(Moved, 12, 7), None);
    }

    #[test]
    fn modes_filter_motion_and_wheel_and_map_the_visible_rows() {
        let mut p = Pointer::default();
        let area = Rect::new(2, 2, 20, 10);
        let mut wheel = event(ScrollDown, 3, 2);
        wheel.modifiers = Mod::CONTROL;
        let mut modes = Modes {
            sgr_mouse: true,
            ..Modes::default()
        };
        assert_eq!(p.encode(wheel, area, 20, 14, modes), None);
        modes.mouse = true;
        assert_eq!(
            p.encode(wheel, area, 20, 14, modes).unwrap(),
            b"\x1b[<81;2;5M"
        );
        let hover = event(Moved, 2, 2);
        assert_eq!(p.encode(hover, area, 20, 14, modes), None);
        modes.mouse_motion = true;
        assert_eq!(
            p.encode(hover, area, 20, 14, modes).unwrap(),
            b"\x1b[<35;1;5M"
        );
        modes.sgr_pixels = true;
        assert_eq!(p.encode(hover, area, 20, 14, modes), None);
    }

    #[test]
    fn legacy_reports_are_bytes_and_cannot_wrap_coordinates() {
        let mut p = Pointer::default();
        let area = Rect::new(0, 0, 300, 40);
        let modes = Modes {
            mouse: true,
            ..Modes::default()
        };
        let mut at = |kind, x| p.encode(event(kind, x, 0), area, 300, 40, modes);
        assert_eq!(at(Down(Right), 223), None);
        assert_eq!(at(Down(Right), 222).unwrap(), [27, 91, 77, 34, 255, 33]);
        assert_eq!(at(Drag(Right), 12), None);
        assert_eq!(at(Up(Right), 250).unwrap(), [27, 91, 77, 35, 255, 33]);
    }
}
