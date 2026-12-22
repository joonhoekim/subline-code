//! The list of what can go: a line for the name and one for the reasons.
use super::{ALL, Dialog, Found, ROW, Row};
use crate::{
    Action,
    keys::cleanup,
    theme,
    ui::{ClearOverlay, Layout, cut, document::beginning, inset, label, paint, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use unicode_width::UnicodeWidthStr;

fn entry(f: &mut Frame, area: Rect, item: &Row, on: bool) {
    let p = theme::get();
    if on {
        paint(f, area, p.selected);
    }
    let (mark, ink) = match &item.found {
        Found::Looking => ("…  ", p.muted),
        Found::Clear(_) if item.picked => ("[✓]", p.mint),
        Found::Clear(_) => ("[ ]", p.text),
        Found::Kept(_) => (" – ", p.muted),
    };
    let room = area.width.saturating_sub(5);
    let name = beginning(&item.name, room);
    let left = room.saturating_sub(name.width() as u16 + 2);
    let project = beginning(&label(&item.tree.project), left);
    let line = vec![
        format!(" {mark} ").fg(ink),
        name.fg(if on { p.mint } else { p.text }).bold(),
        format!("  {project}").fg(p.muted),
    ];
    row(f, area, 0, Line::from(line));
    let mut spans = vec![];
    let mut left = room;
    if !item.reason.is_empty() {
        let reason = beginning(&item.reason, left);
        left = left.saturating_sub(reason.width() as u16);
        spans.push(reason.fg(p.muted));
    }
    let state = match &item.found {
        Found::Looking => "looking…".fg(p.muted),
        Found::Clear(looked) => match looked.report.strays() {
            Some(names) => format!("ignored files go: {names}").fg(p.gold),
            None => "nothing is lost".fg(p.mint),
        },
        Found::Kept(why) => why.clone().fg(p.gold),
    };
    if !spans.is_empty() && left > 3 {
        spans.push(" · ".fg(p.rule));
        left -= 3;
    }
    spans.push(beginning(&state.content, left).fg(state.style.fg.unwrap_or(p.text)));
    row(f, cut(area, 5, area.width), 1, Line::from(spans));
}

pub fn draw(f: &mut Frame, layout: &mut Layout, dialog: &Dialog) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let (width, height) = (a.width.min(84), a.height.min(30));
    let frame = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, frame);
    let border = Style::new().fg(p.mint);
    f.render_widget(Block::bordered().border_style(border).bg(p.side), frame);
    let r = inset(frame, 2, 1);
    let title = if dialog.chosen {
        "Remove worktrees"
    } else {
        "Clean up worktrees"
    };
    row(f, r, 0, title.fg(p.mint).bold());
    let total = dialog.rows.len();
    let note = match (dialog.waiting, dialog.shown.len()) {
        (0, 0) => "Nothing is merged, gone or long unused.".to_owned(),
        (0, _) if dialog.chosen => "Those with something to lose go one by one.".to_owned(),
        (0, n) => format!("{n} of {total} are merged, gone or long unused."),
        (waiting, _) => {
            let asked = dialog.asked;
            format!(
                "Looking at {} of {asked}…",
                (asked + 1 - waiting.min(asked)).min(asked)
            )
        }
    };
    row(f, r, 1, beginning(&note, r.width).fg(p.muted));

    let list = Rect::new(r.x, r.y + 2, r.width, r.height.saturating_sub(4));
    layout.picker_list = list;
    let capacity = usize::from(list.height / 2);
    let first = dialog.list.first(dialog.shown.len(), capacity);
    let shown = dialog.shown.iter().enumerate().skip(first).take(capacity);
    for (n, (at, &i)) in shown.enumerate() {
        let area = Rect::new(list.x, list.y + 2 * n as u16, list.width, 2);
        entry(f, area, &dialog.rows[i], at == dialog.list.index);
        layout.add(area, Action::Choice(ROW + at));
    }

    let bar = strip(r, r.height - 1);
    let picked = dialog.picked();
    let submit = format!("Remove {picked}…");
    let size = if picked > 0 {
        submit.width() as u16 + 8
    } else {
        0
    };
    let mut buttons = vec![("Esc".to_owned(), "Close", Action::Cancel)];
    if !dialog.shown.is_empty() {
        buttons.push((cleanup::ALL.key(), "All", Action::Choice(ALL)));
        buttons.push((cleanup::ALONE.key(), "This one…", Action::Choice(0)));
    }
    let mut x = 0;
    for (key, title, action) in buttons {
        let width = (key.width() + title.width()) as u16 + 4;
        if x + width + size > bar.width {
            break;
        }
        layout.shortcut(f, cut(bar, x, width), &key, title, false, action);
        x += width + 1;
    }
    if picked > 0 {
        let area = cut(bar, bar.width.saturating_sub(size), size);
        layout.shortcut(f, area, "Enter", &submit, true, Action::Submit);
    }
}
