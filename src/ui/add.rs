//! The form for a new or existing worktree.
use super::*;
use crate::add::{Field, Form};
use unicode_width::UnicodeWidthChar;

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, form: &Form) {
    let a = f.area();
    layout.targets.clear();
    let palette = theme::get();
    let request = &form.request;
    let w = a.width.min(70);
    let h = if a.height >= 17 { 17 } else { 10 };
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(ClearOverlay, r);
    f.render_widget(
        Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(palette.rule))
            .bg(palette.side),
        r,
    );
    let inner = inset(r, if w < 52 { 2 } else { 3 }, 1);
    let gap = if h == 17 { 2 } else { 1 };
    row(
        f,
        inner,
        0,
        Line::from(vec![
            "Add worktree".bold().fg(palette.mint),
            "   /   ".fg(palette.rule),
            label(&request.source.project).fg(palette.text).bold(),
        ]),
    );
    let toggle = strip(inner, gap);
    layout.button(
        f,
        cut(toggle, 0, 14),
        "New branch",
        !request.existing,
        Action::Existing(false),
    );
    layout.button(
        f,
        cut(toggle, 14, 18),
        "Existing branch",
        request.existing,
        Action::Existing(true),
    );
    row(f, toggle, 0, Line::from(keycap("F2")).right_aligned());
    let path = if request.branch.is_empty() {
        "Auto · next to project".into()
    } else {
        clean(&request.target().to_string_lossy())
    };
    let base = format!("HEAD · {}", clean(&request.source.branch));
    let mut cursor = None;
    for (i, (field, title, value, hint)) in [
        (
            Field::Branch,
            "Branch",
            request.branch.as_str(),
            if request.existing {
                "Local branch name"
            } else {
                "feature/search"
            },
        ),
        (Field::Base, "From", request.base.as_str(), base.as_str()),
        (Field::Path, "Folder", request.path.as_str(), path.as_str()),
    ]
    .into_iter()
    .enumerate()
    {
        let r = strip(inner, (i as u16 + 2) * gap);
        if request.existing && field == Field::Base {
            row(f, r, 0, "Uses the local branch tip".fg(palette.muted));
            continue;
        }
        let focus = form.field == field && !form.busy();
        row(
            f,
            r,
            0,
            title.fg(if focus { palette.mint } else { palette.muted }),
        );
        let box_area = cut(r, 9, r.width - 9);
        paint(f, box_area, if focus { palette.rule } else { palette.base });
        let slot = inset(box_area, 1, 0);
        let limit = slot.width as usize;
        let before = if focus { &value[..form.cursor] } else { value };
        let mut prefix = before;
        let mut shift = 0;
        let mut n = prefix.width();
        while n >= limit {
            let Some(c) = prefix.chars().next() else {
                break;
            };
            shift += c.len_utf8();
            prefix = &before[shift..];
            n = n.saturating_sub(c.width().unwrap_or(0));
        }
        if focus {
            cursor = Some((slot.x + n as u16, slot.y))
        }
        if value.is_empty() {
            if field == Field::Path && hint.width() > limit {
                let mut remaining = limit - 1;
                let mut text = &hint[hint.len()..];
                for (j, ch) in hint.char_indices().rev() {
                    let width = ch.width().unwrap_or(0);
                    if width > remaining {
                        break;
                    }
                    remaining -= width;
                    text = &hint[j..];
                }
                row(f, slot, 0, format!("…{text}").fg(palette.muted))
            } else {
                row(f, slot, 0, hint.to_owned().fg(palette.muted))
            }
        } else {
            row(f, slot, 0, value[shift..].to_owned().fg(palette.text))
        }
        layout.add(r, Action::Input(field));
    }
    if let Some(p) = cursor {
        f.set_cursor_position(p)
    }
    let message = Rect::new(
        inner.x,
        inner.y + 5 * gap,
        inner.width,
        if h == 17 { 3 } else { 2 },
    );
    let hint: Line = if let Some(err) = &form.error {
        err.clone().fg(palette.red).into()
    } else if form.busy() {
        layout
            .indicators
            .progress(message, "Creating worktree…", palette.blue)
    } else if request.existing && request.path.is_empty() {
        "Already checked out? Open its worktree."
            .to_owned()
            .fg(palette.muted)
            .into()
    } else {
        "Leave Folder blank for the suggested path."
            .to_owned()
            .fg(palette.muted)
            .into()
    };
    f.render_widget(
        ratatui::widgets::Paragraph::new(hint).wrap(ratatui::widgets::Wrap { trim: false }),
        message,
    );
    let footer = strip(inner, inner.height - 1);
    if !form.busy() {
        if footer.width > 50 {
            row(
                f,
                footer,
                0,
                Line::from(vec![keycap("Tab"), "  Next field".fg(palette.muted)]),
            )
        }
        layout.shortcut(
            f,
            cut(footer, footer.width - 30, 13),
            "Esc",
            "Cancel",
            false,
            Action::Cancel,
        );
        layout.shortcut(
            f,
            cut(footer, footer.width - 16, 16),
            "Enter",
            if request.existing { "Open" } else { "Create" },
            true,
            Action::Submit,
        );
    }
}
