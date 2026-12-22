//! A question that takes one line of text.
use super::*;
use crate::widgets::Prompt;

/// The empty box and the area inside it.
fn dialog(f: &mut Frame, layout: &mut Layout, title: &str) -> Rect {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let (width, height) = (a.width.min(76), 9);
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(p.mint))
            .bg(p.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    row(f, r, 0, title.fg(p.mint).bold());
    r
}

fn message(f: &mut Frame, area: Rect, text: Span) {
    let wrap = ratatui::widgets::Wrap { trim: false };
    f.render_widget(ratatui::widgets::Paragraph::new(text).wrap(wrap), area);
}

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, ask: &Prompt) {
    let p = theme::get();
    let r = dialog(f, layout, &ask.title);
    let line = strip(r, 1);
    paint(f, line, p.rule);
    ask.field.draw(f, inset(line, 1, 0), true, p.text);
    let area = Rect::new(r.x, r.y + 3, r.width, 2);
    match &app.error {
        Some(error) => message(f, area, error.as_str().fg(p.red)),
        None => message(f, area, ask.note.as_str().fg(p.muted)),
    }
    let bar = strip(r, r.height - 1);
    layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
    let size = (ask.button.width() as u16 + 8).max(14);
    layout.shortcut(
        f,
        cut(bar, bar.width.saturating_sub(size), size),
        "Enter",
        ask.button,
        true,
        Action::Submit,
    );
}
