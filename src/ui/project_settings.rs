//! The page for one project's settings.
use super::*;
use crate::keys::project_settings as keys;
use crate::project_settings::{
    Source,
    page::{APPROVE, FILE, Page, RESET, ROWS},
};
use ratatui::widgets::{Paragraph, Wrap};

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, page: &Page) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let (width, height) = (a.width.min(84), a.height.min(24));
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(p.rule))
            .bg(p.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    row(
        f,
        r,
        0,
        Line::from(vec![
            "Project settings".bold().fg(p.mint),
            "  /  ".fg(p.rule),
            label(&page.project).fg(p.text).bold(),
        ]),
    );
    let roomy = height >= 20;
    let first_row = if roomy { 2 } else { 1 };
    let foot = if roomy { 6 } else { 3 };
    let list = Rect::new(
        r.x,
        r.y + first_row,
        r.width,
        r.height.saturating_sub(first_row + foot),
    );
    let shown = usize::from(list.height);
    let first = (page.selected + 1).saturating_sub(shown);
    let names = if width < 60 { 19 } else { 24 };
    for (i, item) in page.rows.iter().enumerate().skip(first).take(shown) {
        let line = strip(list, (i - first) as u16);
        let chosen = i == page.selected;
        if chosen {
            paint(f, line, p.selected);
        }
        let ink = if chosen { p.mint } else { p.text };
        // A space before the value, also after the longest variable.
        let name = clean(&item.label);
        let name = document::beginning(&name, names - 2);
        row(f, cut(line, 1, names - 2), 0, name.fg(ink));
        let editing = page.edit.as_ref().filter(|_| chosen);
        let tag = match item.source {
            _ if editing.is_some() => "",
            _ if item.waits => "approve",
            Source::Default => "",
            Source::Private => "yours",
            Source::Shared => "shared",
        };
        let room = line
            .width
            .saturating_sub(names + if tag.is_empty() { 1 } else { 9 });
        let value = cut(line, names, room);
        if let Some(edit) = editing {
            paint(f, value, p.base);
            edit.draw(f, value, true, p.text);
            continue;
        }
        let ink = match item.source {
            Source::Default => p.muted,
            _ => p.text,
        };
        let text = item.value.lines().collect::<Vec<_>>().join(" ↵ ");
        let text = document::beginning(&clean(&text), value.width);
        row(f, value, 0, text.fg(ink));
        let ink = if item.waits { p.gold } else { p.muted };
        let tag = Line::from(tag.fg(ink)).right_aligned();
        row(f, cut(line, 0, line.width.saturating_sub(1)), 0, tag);
        layout.add(line, Action::Choice(ROWS + i));
    }
    let ink = p.gold;
    // A problem has lines of its own where there is room. Otherwise it goes
    // before the description.
    let mut problem = page.problem().map(|p| clean(&p.short()).fg(ink));
    let below = Rect::new(r.x, r.bottom() - foot, r.width, 2);
    let paragraph = |text| Paragraph::new(Line::from(text)).wrap(Wrap { trim: true });
    let mut note = below;
    if roomy {
        if let Some(problem) = problem.take() {
            f.render_widget(paragraph(problem), below);
        }
        note.y += 2;
    }
    let text = if let Some(error) = &page.error {
        error.clone().fg(p.red)
    } else if page.rows.is_empty() {
        "Reading…".fg(p.muted)
    } else if let Some(problem) = problem.filter(|_| page.edit.is_none()) {
        problem
    } else {
        page.row().map_or("", |r| r.description).fg(p.muted)
    };
    f.render_widget(paragraph(text), note);

    let bar = strip(r, r.height - 1);
    layout.shortcut(f, cut(bar, 0, 9), "Esc", "Back", false, Action::Cancel);
    let mut right = bar.width;
    let mut button = |f: &mut Frame, layout: &mut Layout, key: &str, title: &str, main, action| {
        let size = (key.width() + title.width()) as u16 + 4;
        right = right.saturating_sub(size + 1);
        layout.shortcut(f, cut(bar, right + 1, size), key, title, main, action);
    };
    if page.edit.is_some() {
        button(f, layout, "Enter", "Save", true, Action::Submit);
        return;
    }
    let Some(item) = page.row() else { return };
    if item.waits {
        button(
            f,
            layout,
            &keys::APPROVE.key(),
            "Read",
            true,
            Action::Choice(APPROVE),
        );
    } else {
        button(f, layout, "Enter", "Edit", true, Action::Submit);
    }
    button(
        f,
        layout,
        &keys::FILE.key(),
        "File",
        false,
        Action::Choice(FILE),
    );
    if item.source == Source::Private {
        button(
            f,
            layout,
            &keys::RESET.key(),
            "Reset",
            false,
            Action::Choice(RESET),
        );
    }
}
