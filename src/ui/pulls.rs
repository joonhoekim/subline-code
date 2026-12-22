//! The state of a pull request in a cell or two, and in a line.
use super::*;
use subline_forge::{
    Change,
    change::{Outcome, Review, State as Pull},
};

/// What matters most about it. Each mark has a character of its own, so that
/// it can be read without colours.
pub(crate) fn mark(change: &Change) -> (&'static str, Color) {
    let p = theme::get();
    match change.state {
        Pull::Merged => return ("◆", p.blue),
        Pull::Closed => return ("◇", p.muted),
        Pull::Open | Pull::Draft => {}
    }
    if change.conflict == Some(true) {
        return ("!", p.red);
    }
    let waits = change.review == Review::ChangesRequested || change.unresolved > 0;
    match change.checks.outcome {
        Some(Outcome::Failed) => ("×", p.red),
        _ if waits => ("!", p.gold),
        Some(Outcome::Pending) => ("•", p.gold),
        Some(Outcome::Passed) => ("✓", p.mint),
        None => ("○", p.muted),
    }
}

/// The end of a worktree's row. The number appears when there is room.
pub(super) fn beside(f: &mut Frame, layout: &mut Layout, app: &App, i: usize, area: Rect) -> u16 {
    let tree = &app.trees[i].tree;
    if !app.preferences.on(&crate::forge::PULLS) || area.width < 8 {
        return 0;
    }
    let Some(change) = app.forge.pulls.change(&tree.project, &tree.root) else {
        return 0;
    };
    let p = theme::get();
    let (symbol, ink) = mark(change);
    let mut spans = vec![symbol.fg(ink).bold(), " ".into()];
    if area.width >= 20 {
        spans.insert(0, format!("#{} ", change.number).fg(p.muted));
    }
    let line = Line::from(spans);
    let width = line.width() as u16;
    let place = cut(area, area.width - width, width);
    row(f, place, 0, line);
    layout.add(place, Action::Forge(ForgeAction::PullOf(i)));
    width + 1
}

/// The pull request of the selected worktree, for the overview.
pub(super) fn summary(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) {
    let tree = &app.current().tree;
    if !app.preferences.on(&crate::forge::PULLS) {
        return;
    }
    let Some(change) = app.forge.pulls.change(&tree.project, &tree.root) else {
        return;
    };
    let (symbol, ink) = mark(change);
    let mut text = format!("#{}  {}", change.number, change.summary());
    // Leave out whole parts from the end. The page has all of them.
    while text.width() + 2 > usize::from(area.width) {
        let Some((shorter, _)) = text.rsplit_once(" · ") else {
            break;
        };
        text.truncate(shorter.len());
    }
    let line = Line::from(vec![
        symbol.fg(ink).bold(),
        " ".into(),
        crate::tree::fit(&text, area.width.saturating_sub(2)).fg(ink),
    ]);
    row(f, area, 0, line);
    layout.add(area, Action::Forge(ForgeAction::Pull));
}
