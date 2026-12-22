//! The branch in the Changes panel: a line that opens its tab.
use super::*;
use crate::{app::BranchAction, changes::Group, tree};

/// Draw the line at the top. Returns the space for the list.
pub(super) fn line(f: &mut Frame, layout: &mut Layout, app: &App, body: Rect) -> Rect {
    let Some(status) = &app.current().changes.branch else {
        return body;
    };
    if body.height < 3 {
        return body;
    }
    let p = theme::get();
    let top = strip(body, 0);
    let (name, state) = status.words();
    let ink = if status.busy.is_some() || status.ahead > 0 && status.behind > 0 {
        p.gold
    } else if state == "✓" {
        p.muted
    } else {
        p.blue
    };
    let state = tree::fit(&state, top.width / 2);
    let room = top.width.saturating_sub(state.width() as u16 + 6);
    let name = tree::fit(&clean(&name), room);
    row(f, top, 0, format!("  ⎇ {name}").fg(p.text));
    row(
        f,
        top,
        0,
        Line::from(format!("{state} ").fg(ink)).right_aligned(),
    );
    layout.add(top, Action::Branch(BranchAction::Open(None)));
    Rect {
        y: body.y + 1,
        height: body.height - 1,
        ..body
    }
}

/// What the heading of a repository says, with how far its branch is from
/// its upstream.
pub(super) fn beside(group: &Group, count: &str) -> String {
    match group.branch.as_ref().map(|s| s.words().1) {
        Some(state) if state.starts_with(['↑', '↓']) => format!("{state} · {count}"),
        _ => count.to_owned(),
    }
}
