//! Saved project material stays behind an explicit action.
use super::*;
use crate::saved::{Browser, Choice};
use ratatui::widgets::{Paragraph, Wrap};

pub(super) fn link(f: &mut Frame, area: Rect, label: &str, key: &str) {
    let palette = theme::get();
    for (x, c) in (area.x..area.right()).zip(label.chars()) {
        let cell = &mut f.buffer_mut()[(x, area.y)];
        cell.set_bg(palette.mint).set_fg(palette.base);
        crate::live::web_cell(cell, &c.to_string(), 1, key);
    }
}

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, a: Rect, browser: &Browser) {
    let palette = theme::get();
    let width = a.width.min(90);
    let height = a.height.min(32);
    let outer = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, outer);
    f.render_widget(
        Block::bordered()
            .title(" Saved · project ")
            .border_style(Style::new().fg(palette.mint))
            .bg(palette.side),
        outer,
    );
    let area = inset(outer, 2, 1);
    let bar = strip(area, 0);
    let bottom = strip(area, area.height - 1);
    let button = |layout: &mut Layout, f: &mut Frame, area: Rect, label: &str, choice| {
        layout.button(f, area, label, true, Action::Browse(choice))
    };
    button(
        layout,
        f,
        cut(bar, bar.width - 7, 7),
        "Close",
        Choice::Close,
    );
    if let Some(detail) = &browser.detail {
        let entry = &detail.entry;
        button(layout, f, cut(bar, 0, 6), "Back", Choice::Back);
        button(layout, f, cut(bar, 7, 11), "Copy ref", Choice::Copy);
        if let Some(parent) = entry.parent {
            button(
                layout,
                f,
                cut(bar, 19, bar.width - 27),
                &format!("↑ #{parent}"),
                Choice::Parent,
            );
        }
        row(
            f,
            area,
            1,
            format!("#{}  {}", entry.id, clean(&entry.title))
                .fg(palette.mint)
                .bold(),
        );
        let revision = entry
            .revision
            .as_deref()
            .and_then(|s| s.get(..9))
            .unwrap_or("no revision");
        row(
            f,
            area,
            2,
            format!(
                "{}  ·  {} B  ·  {}  ·  {}",
                entry.kind,
                entry.size,
                revision,
                clean(&entry.worktree.to_string_lossy())
            )
            .fg(palette.muted),
        );
        let body = Rect::new(area.x, area.y + 3, area.width, area.height - 4);
        let note = if entry.note.is_empty() {
            String::new()
        } else {
            format!("{}\n\n", clean(&entry.note))
        };
        let paragraph = Paragraph::new(format!("{note}{}", detail.text))
            .wrap(Wrap { trim: false })
            .fg(palette.text);
        let max = paragraph
            .line_count(body.width)
            .saturating_sub(body.height as usize)
            .min(u16::MAX as usize) as u16;
        detail.max_offset.set(max);
        f.render_widget(paragraph.scroll((detail.offset.min(max), 0)), body);
        if let Some(key) = &detail.link {
            link(
                f,
                cut(bottom, 0, 14),
                if entry.kind == "html" {
                    " View HTML "
                } else {
                    " View image "
                },
                key,
            );
        }
        let msg = if browser.message.is_empty() {
            Line::from(vec![
                keycap("c"),
                " Copy · ".fg(palette.muted),
                keycap("Esc"),
                " Back".fg(palette.muted),
            ])
        } else {
            Line::from(browser.message.as_str()).fg(palette.muted)
        };
        row(f, cut(bottom, 14, area.width), 0, msg);
    } else {
        button(
            layout,
            f,
            cut(bar, bar.width - 17, 9),
            "Refresh",
            Choice::Refresh,
        );
        let hint = if browser.query.is_empty() {
            "Search titles and notes"
        } else {
            &browser.query
        };
        row(
            f,
            cut(bar, 0, bar.width - 18),
            0,
            format!("⌕ {hint}").fg(palette.mint),
        );
        let capacity = (area.height as usize - 2) / 2;
        let first = browser
            .view
            .layout(browser.entries.len(), capacity, browser.index);
        for (n, (index, item)) in browser
            .entries
            .iter()
            .enumerate()
            .skip(first)
            .take(capacity)
            .enumerate()
        {
            let r = Rect::new(area.x, area.y + 1 + 2 * n as u16, area.width, 2);
            let selected = browser.index == index;
            if selected {
                paint(f, r, palette.selected);
            }
            row(
                f,
                r,
                0,
                Line::from(vec![
                    format!(" #{:<5} ", item.id).fg(palette.blue),
                    clean(&item.title)
                        .fg(if selected { palette.mint } else { palette.text })
                        .bold(),
                ]),
            );
            let parent = item
                .parent
                .map(|id| format!("  ↳ #{id}"))
                .unwrap_or_default();
            row(
                f,
                r,
                1,
                format!("        {}{}  ·  {}", item.kind, parent, clean(&item.note))
                    .fg(palette.muted),
            );
            layout.add(r, Action::Browse(Choice::Row(index)));
        }
        if browser.entries.is_empty() {
            if browser.query.is_empty() {
                row(
                    f,
                    area,
                    2,
                    "No saved artifacts in this project".fg(palette.text),
                );
                row(f, area, 3, "slc artifact save FILE".fg(palette.mint));
            } else {
                row(f, area, 2, "No matches".fg(palette.muted));
            }
        }
        let msg = if !browser.message.is_empty() {
            Line::from(browser.message.as_str())
        } else if browser.entries.len() == 500 {
            Line::from("Latest 500 · Type to filter")
        } else {
            Line::from(vec![
                "Type to search · ".into(),
                keycap("Enter"),
                " opens · ".into(),
                keycap("Esc"),
                " closes".into(),
            ])
        };
        row(f, bottom, 0, msg.fg(palette.muted));
    }
}
