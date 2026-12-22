//! A question for the user: the card, the count at a worktree and the lines
//! in its overview.
use super::{ask::wrap, *};
use crate::keys::decision;
use crate::{
    decisions::card::{Card, NEXT, OPTION, REFUSE, WRITE, Writing},
    tree::fit,
};

/// The end of a worktree's row: how many wait there.
pub(super) fn beside(f: &mut Frame, layout: &mut Layout, app: &App, i: usize, area: Rect) -> u16 {
    if app.board.count() == 0 || area.width < 8 {
        return 0;
    }
    let count = app.waiting_at(i).len();
    if count == 0 {
        return 0;
    }
    let p = theme::get();
    let line = Line::from(format!(" ?{count} ").fg(p.base).bg(p.gold).bold());
    let width = line.width() as u16;
    let place = cut(area, area.width - width, width);
    row(f, place, 0, line);
    layout.add(place, Action::Decisions(DecisionAction::At(i)));
    width + 1
}

/// Lines in the overview, one for each that waits here. Returns their height.
pub(super) fn waiting(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) -> u16 {
    let items = app.waiting_at(app.selected);
    // The sessions below keep room for one.
    let most = usize::from(area.height.saturating_sub(4)).min(4);
    if items.is_empty() || most == 0 {
        return 0;
    }
    let p = theme::get();
    let shown = if items.len() > most { most - 1 } else { most };
    let mut height = 0;
    for (i, item) in items.iter().take(shown).enumerate() {
        let r = strip(area, height);
        let text = crate::tree::fit(&item.summary(), r.width.saturating_sub(4));
        let mark = " ? ".fg(p.base).bg(p.gold).bold();
        row(f, r, 0, Line::from(vec![mark, " ".into(), text.fg(p.gold)]));
        layout.add(r, Action::Decisions(DecisionAction::Row(i)));
        height += 1;
    }
    if items.len() > shown {
        let r = strip(area, height);
        let more = format!("    {} more wait here", items.len() - shown);
        row(f, r, 0, more.fg(p.gold));
        layout.add(r, Action::Decisions(DecisionAction::Row(shown)));
        height += 1;
    }
    height + 1
}

/// The text and the options, wrapped, with the option each row belongs to.
fn rows(card: &Card, width: usize) -> Vec<(Option<usize>, Line<'static>)> {
    let p = theme::get();
    let part = card.part();
    let mut rows: Vec<(Option<usize>, Line)> = part
        .text
        .iter()
        .flat_map(|line| wrap(line, width))
        .map(|line| (None, line.fg(p.text).into()))
        .collect();
    if part.options.is_empty() {
        return rows;
    }
    rows.push((None, "".into()));
    let room = width.saturating_sub(4).max(1);
    for (i, (label, detail)) in part.options.iter().enumerate() {
        let picked = card.writing.is_none() && card.picked.contains(&i);
        let ink = if picked { p.mint } else { p.text };
        let mut label = crate::decisions::body::visible(label);
        if part.recommended == Some(i) {
            label += "  (recommended)";
        }
        for (n, line) in wrap(&label, room).into_iter().enumerate() {
            let key = match (n, picked) {
                (0, false) => format!(" {}  ", i + 1),
                (0, true) => format!("›{}  ", i + 1),
                _ => "    ".into(),
            };
            let text = if picked {
                line.fg(ink).bold()
            } else {
                line.fg(ink)
            };
            rows.push((Some(i), Line::from(vec![key.fg(p.blue).bold(), text])));
        }
        if !detail.is_empty() {
            for line in crate::decisions::body::lines(detail)
                .iter()
                .flat_map(|l| wrap(l, room))
            {
                rows.push((Some(i), format!("    {line}").fg(p.muted).into()));
            }
        }
    }
    rows
}

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, card: &Card) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let width = a.width.min(84);
    let mut title = card.item.title();
    if card.parts.len() > 1 {
        title += &format!(" · {} of {}", card.at + 1, card.parts.len());
    }
    let room = usize::from(width.saturating_sub(6));
    let mut lines = rows(card, room);
    let request = matches!(card.item, crate::decisions::Item::Request(_));
    if request && title.width() > usize::from(width.saturating_sub(4)) {
        // The tool's name says what it does, so none of it may be cut off.
        let whole = wrap(&title, room).into_iter();
        let whole = whole.map(|line| (None, line.fg(p.gold).into()));
        lines.splice(0..0, whole.chain([(None, "".into())]));
    }
    let writing = u16::from(card.writing.is_some());
    let height = (lines.len() as u16)
        .saturating_add(7 + writing)
        .clamp(10, a.height.max(10));
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + a.height.saturating_sub(height) / 2,
        width,
        height,
    )
    .intersection(a);
    f.render_widget(ClearOverlay, dialog);
    let border = Style::new().fg(p.gold);
    f.render_widget(Block::bordered().border_style(border).bg(p.side), dialog);
    let r = inset(dialog, 2, 1);
    row(f, r, 0, fit(&title, r.width).fg(p.gold).bold());
    let place = match app.place_of(&card.item) {
        Some(i) => {
            let tree = &app.trees[i].tree;
            let branch = if tree.git {
                format!(" · {}", tree.branch)
            } else {
                String::new()
            };
            clean(&format!("{}{branch}", label(&tree.project)))
        }
        None => clean(&card.item.root().to_string_lossy()),
    };
    row(f, r, 1, fit(&place, r.width).fg(p.muted));

    let body = Rect::new(r.x, r.y + 2, r.width, r.height.saturating_sub(4 + writing));
    paint(f, body, p.base);
    let shown = usize::from(body.height);
    card.last.set(lines.len().saturating_sub(shown));
    card.page.set(shown.max(1));
    let first = card.first.min(card.last.get());
    if shown > 0 && first == card.last.get() {
        card.read.set(true);
    }
    let total = lines.len();
    for (i, (option, line)) in lines.into_iter().skip(first).take(shown).enumerate() {
        let r = strip(body, i as u16);
        row(f, inset(r, 1, 0), 0, line);
        if let Some(option) = option {
            layout.add(r, Action::Choice(OPTION + option));
        }
    }

    let status = strip(r, r.height - 2);
    if let Some(what) = card.writing {
        let line = strip(r, r.height - 3);
        paint(f, line, p.rule);
        let name = match what {
            Writing::Answer => "Answer ",
            Writing::Reason => "Reason ",
        };
        row(f, line, 0, name.fg(p.muted));
        let size = name.width() as u16;
        let field = cut(line, size, line.width.saturating_sub(size));
        card.field.draw(f, field, true, p.text);
    }
    let note = if let Some(over) = card.over {
        over.fg(p.gold)
    } else if card.busy() {
        "Sending…".fg(p.blue)
    } else if let Some(error) = &app.error {
        error.as_str().fg(p.red)
    } else if card.last.get() > 0 {
        let last = (first + shown).min(total);
        format!("Lines {}–{last} of {total} · ↑ ↓", first + 1).fg(p.gold)
    } else if card.writing == Some(Writing::Reason) {
        "The reason may stay empty".fg(p.muted)
    } else if card.writing.is_none() && !card.ready() && !card.part().options.is_empty() {
        // Enter does nothing until then, and its button is not there.
        match card.part().options.len() {
            1 => "Choose with 1 or a click".fg(p.muted),
            n => format!("Choose with 1 to {n} or a click").fg(p.muted),
        }
    } else {
        "".into()
    };
    row(f, status, 0, note);
    buttons(f, layout, app, card, strip(r, r.height - 1));
}

fn buttons(f: &mut Frame, layout: &mut Layout, app: &App, card: &Card, bar: Rect) {
    let back = if card.writing.is_some() {
        "Back"
    } else {
        "Close"
    };
    let mut left = vec![("Esc".into(), back, Action::Cancel)];
    if card.over.is_none() && !card.busy() {
        if card.part().other {
            left.push((decision::WRITE.key(), "Write", Action::Choice(WRITE)));
        }
        left.push((
            decision::REFUSE.key(),
            card.item.refusal(),
            Action::Choice(REFUSE),
        ));
    }
    if app.board.after(&card.item).is_some() {
        left.push((decision::NEXT.key(), "Next", Action::Choice(NEXT)));
    }
    let more = card.at + 1 < card.parts.len() && card.writing != Some(Writing::Reason);
    let submit = if more { "Continue" } else { "Send" };
    let ready = card.over.is_none() && !card.busy() && card.ready();
    let size = submit.width() as u16 + 8;
    let room = bar.width - if ready { size } else { 0 };
    // Without room for the keys the names stay, as they are the buttons.
    let wide: usize = left.iter().map(|(k, t, _)| k.width() + t.width() + 4).sum();
    let keys = wide <= usize::from(room);
    let mut x = 0;
    for (key, title, action) in left {
        let key = if keys { key.as_str() } else { "" };
        let size = (title.width() + if keys { key.width() + 3 } else { 1 }) as u16;
        if x + size > room {
            break;
        }
        layout.shortcut(f, cut(bar, x, size), key, title, false, action);
        x += size + 1;
    }
    if ready {
        let area = cut(bar, bar.width - size, size);
        layout.shortcut(f, area, "Enter", submit, true, Action::Submit);
    }
}
