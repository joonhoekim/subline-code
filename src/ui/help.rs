//! The page of keys and pointer gestures.
use super::*;
use crate::overlay::{Flow, Overlay};
use crossterm::event::{Event, MouseEventKind};

pub(crate) struct Help;

impl Overlay for Help {
    fn draw(&self, f: &mut Frame, _: &mut Layout, app: &App) {
        help(f, f.area(), !app.tools.is_empty());
    }

    fn event(&mut self, _: &mut App, event: Event) -> Result<Flow, String> {
        let close = match event {
            Event::Key(_) => true,
            Event::Mouse(m) => matches!(m.kind, MouseEventKind::Down(_)),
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

fn help(f: &mut Frame, a: Rect, has_tools: bool) {
    let palette = theme::get();
    let w = a.width.min(61);
    let h = a.height.min(30);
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
    for (i, (key, action)) in [
        ("p  /  -", "Add / remove a shared project"),
        ("w  /  +", "Add a worktree to this project"),
        ("↑ ↓  /  k j", "Navigate the active sidebar"),
        ("← →  /  h l", "Switch worktree"),
        ("Tab", "Switch sidebar"),
        ("1  2  3", "Files, Agents, Changes"),
        ("o", "Expand or fold teams in Workspace"),
        ("o / Backspace", "List or tree / fold parent in Changes"),
        ("Enter", "Open or focus the terminal"),
        ("F6 / F7", "Focus workbench / next pane"),
        ("[ ] / Ctrl+W", "Previous, next / close selected tabs"),
        ("Shift click/←→", "Select range · Ctrl or Alt click toggles"),
        ("Right click", "Context menu · Esc dismisses"),
        ("v  /  s  /  u", "Split right, below / unsplit"),
        ("Drag tab", "Reorder or dock at a pane edge"),
        ("Drag border", "Resize a pane or sidebar"),
        ("i", "Browse saved project artifacts"),
        ("e", "Edit the current file"),
        ("Ctrl+←→", "Pan file horizontally · Shift+wheel"),
        ("Ctrl+Shift+G", "Toggle word wrap in a file"),
        (",  /  t", "Settings / switch colours"),
        ("U", "Usage details when available"),
        ("PgUp PgDn", "Scroll file or diff"),
        if has_tools {
            ("n  /  r  /  b", "New shell / refresh / first tool")
        } else {
            ("n  /  r", "New shell / refresh")
        },
        ("Space", "Toggle full width"),
        ("Esc  /  q", "Overview / quit"),
    ]
    .into_iter()
    .enumerate()
    {
        row(
            f,
            inner,
            i as u16 + 2,
            Line::from(vec![
                keycap(key),
                " ".repeat(15usize.saturating_sub(key.width())).into(),
                action.fg(palette.text),
            ]),
        )
    }
}
