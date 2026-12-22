//! A text to read before one of several choices.
use super::*;
use crate::widgets::Ask;
use unicode_segmentation::UnicodeSegmentation;

/// Break a line at the last space before the edge, so that nothing of it is
/// out of sight. A tab shows as one arrow.
pub(crate) fn wrap(line: &str, width: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut used = 0;
    for g in line.graphemes(true) {
        let g = if g == "\t" { "→" } else { g };
        if g.chars().any(char::is_control) {
            continue;
        }
        let row = rows.last_mut().unwrap();
        if used + g.width() > width && used > 0 {
            let space = row.trim_end().rfind(' ').map(|at| at + 1);
            let word = space.filter(|at| !row[..*at].trim().is_empty());
            let next = word.map_or_else(String::new, |at| row.split_off(at));
            used = next.width();
            rows.push(next);
        }
        used += g.width();
        rows.last_mut().unwrap().push_str(g);
    }
    rows
}

#[cfg(test)]
#[test]
fn wrapped_text_is_complete_and_fits() {
    for (line, rows) in [
        ("rm  -rf build now", &["rm  -rf ", "build now"][..]),
        ("  abcdefghijklm", &["  abcdefgh", "ijklm"]),
        ("가나다라마바", &["가나다라마", "바"]),
        ("a\tb", &["a→b"]),
        ("", &[""]),
    ] {
        assert_eq!(wrap(line, 10), rows);
    }
}

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, ask: &Ask) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let width = a.width.min(76);
    let room = usize::from(width.saturating_sub(6));
    let lines: Vec<_> = ask.text.iter().flat_map(|l| wrap(l, room)).collect();
    let height = (lines.len() as u16)
        .saturating_add(7)
        .clamp(10, a.height.max(10));
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + a.height.saturating_sub(height) / 2,
        width,
        height,
    )
    .intersection(a);
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(p.gold))
            .bg(p.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    row(f, r, 0, ask.title.as_str().fg(p.gold).bold());
    let note = if ask.note.starts_with('/') && ask.note.width() > usize::from(r.width) {
        // The end of a path says more than its start.
        format!("…{}", projects::tail(&ask.note, r.width - 1))
    } else {
        ask.note.clone()
    };
    row(f, r, 1, note.fg(p.muted));
    let body = Rect::new(r.x, r.y + 3, r.width, r.height.saturating_sub(5));
    paint(f, body, p.base);
    let shown = usize::from(body.height);
    ask.last.set(lines.len().saturating_sub(shown));
    ask.page.set(shown.max(1));
    let first = ask.first.min(ask.last.get());
    for (i, line) in lines.iter().skip(first).take(shown).enumerate() {
        row(f, inset(body, 1, 0), i as u16, line.as_str().fg(p.text));
    }
    if ask.last.get() > 0 {
        let last = (first + shown).min(lines.len());
        let place = format!("Lines {}–{last} of {} · ↑ ↓", first + 1, lines.len());
        row(
            f,
            r,
            r.height - 2,
            Line::from(place.fg(p.gold)).right_aligned(),
        );
    }
    let bar = strip(r, r.height - 1);
    layout.shortcut(f, cut(bar, 0, 11), "Esc", "Back", false, Action::Cancel);
    let mut right = bar.width;
    for (i, (key, label)) in ask.choices.iter().enumerate().rev() {
        let size = label.width() as u16 + 5;
        right = right.saturating_sub(size + 1);
        let area = cut(bar, right + 1, size);
        let key = key.to_string();
        layout.shortcut(f, area, &key, label, i == 0, Action::Choice(i));
    }
}

/// Work that a dialog waits for.
pub(crate) fn progress(f: &mut Frame, layout: &mut Layout, title: &str, status: &str, stops: bool) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let (width, height) = (a.width.min(60), a.height.min(7));
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(p.rule))
            .bg(p.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    row(f, r, 0, title.fg(p.mint).bold());
    let line = layout.indicators.progress(strip(r, 2), status, p.blue);
    row(f, r, 2, line);
    if stops {
        let area = cut(strip(r, r.height - 1), 0, 11);
        layout.shortcut(f, area, "Esc", "Stop", false, Action::Cancel);
    }
}
