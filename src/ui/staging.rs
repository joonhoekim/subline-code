//! The actions of the Changes panel: a button on each row, a bar for the
//! selection and what the last request left to say.
use super::*;
use crate::{
    app::{
        StagingAction,
        staging::{Next, Target},
    },
    changes::{Kind, act::Verb, view::Node},
};
use ratatui::widgets::{Paragraph, Wrap};

/// Draw the button at the right end of a row and return the rest of the row.
pub(super) fn row_button(
    f: &mut Frame,
    layout: &mut Layout,
    w: &Worktree,
    area: Rect,
    line: usize,
) -> Rect {
    let entry = &w.change_rows().lines[line];
    if matches!(entry.node, Node::Repo(_)) || area.width < 12 {
        return area;
    }
    let (sign, verb) = match w.changes.items[entry.index].key.kind {
        Kind::Changes | Kind::Conflicts => ("+", Verb::Stage),
        Kind::Staged => ("−", Verb::Unstage),
        Kind::Committed => return area,
    };
    let button = cut(area, area.width - 3, 3);
    row(
        f,
        button,
        0,
        Line::from(sign.fg(theme::get().blue).bold()).centered(),
    );
    layout.add(
        button,
        Action::Staging(StagingAction::Run(verb, Target::Line(line))),
    );
    cut(area, 0, area.width - 3)
}

/// Draw the bar and any message at the bottom. Returns the space for the list.
pub(super) fn footer(f: &mut Frame, layout: &mut Layout, app: &App, body: Rect) -> Rect {
    if body.height < 4 {
        return body;
    }
    let p = theme::get();
    let bar = strip(body, body.height - 1);
    paint(f, bar, p.rule);
    let mut above = Rect {
        height: body.height - 1,
        ..body
    };
    let marks = app.marks().len();
    let mut buttons = vec![];
    for (verb, title) in [
        (Verb::Stage, "Stage"),
        (Verb::Unstage, "Unstage"),
        (Verb::Discard, "Discard"),
    ] {
        let count = app.targets(verb, Target::Selection).len();
        if count > 0 {
            let full = if marks > 0 {
                format!("{title} {count}")
            } else {
                title.to_owned()
            };
            let action = StagingAction::Run(verb, Target::Selection);
            buttons.push((title, full, Action::Staging(action)));
        }
    }
    let width = |full: bool| -> usize {
        let sizes = buttons.iter().map(|(short, long, _)| {
            let title = if full { long.as_str() } else { short };
            title.width() + 2
        });
        sizes.sum()
    };
    let commit = (command::commit::OPEN.action)(app);
    let end = if commit.is_some() { 8 } else { 0 };
    let room = bar.width.saturating_sub(end);
    if let Some(action) = commit {
        layout.button(f, cut(bar, room, end), "Commit", false, action);
    }
    // One space between the titles still separates them.
    let gap = if width(false) <= usize::from(room) {
        2
    } else {
        1
    };
    let mut x = 0;
    for (short, long, action) in &buttons {
        let full = width(true) <= usize::from(room);
        let title = if full { long.as_str() } else { short };
        let size = title.width() as u16 + gap;
        if x + size > room {
            break;
        }
        layout.button(f, cut(bar, x, size), title, false, *action);
        x += size;
    }
    let folder = &app.current().tree.root;
    if let Some(text) = app.staging.progress() {
        above.height -= 1;
        let line = strip(body, above.height);
        let text = layout
            .indicators
            .progress(line, &format!(" {text}"), p.blue);
        row(f, line, 0, text);
    } else if let Some(notice) = app.staging.notice(folder) {
        let text = Paragraph::new(notice.text.as_str().fg(p.gold)).wrap(Wrap { trim: true });
        let room = body.width.saturating_sub(2).max(1);
        let wanted = text.line_count(room) as u16;
        let height = wanted.min((above.height / 2).saturating_sub(1).max(1));
        above.height -= height + 1;
        let area = Rect::new(body.x + 1, above.bottom(), room, height);
        paint(f, Rect::new(body.x, area.y, body.width, height + 1), p.side);
        f.render_widget(text, area);
        let line = strip(body, above.height + height);
        let (title, action) = match notice.next {
            Next::Retry(_) => ("Retry", StagingAction::Retry),
            Next::Review(..) => ("Review…", StagingAction::Review),
            Next::Nothing => ("", StagingAction::Dismiss),
        };
        let mut x = 0;
        if !title.is_empty() {
            x = title.width() as u16 + 2;
            layout.button(f, cut(line, 0, x), title, true, Action::Staging(action));
        }
        let dismiss = Action::Staging(StagingAction::Dismiss);
        layout.button(f, cut(line, x, 9), "Dismiss", false, dismiss);
    }
    above
}
