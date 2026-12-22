//! The pull request of a worktree and the links stored with it.
use super::issues::ago;
use crate::{
    Action, App,
    app::{ForgeAction, forge::Target},
    ui::{
        Layout, cut,
        document::{Document, Ink},
        inset,
    },
};
use ratatui::{Frame, layout::Rect};
use subline_forge::{
    Change,
    change::{Outcome, Review},
};

fn change(app: &App) -> Option<&Change> {
    let tree = &app.current().tree;
    app.forge.pulls.change(&tree.project, &tree.root)
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, crumb: Rect) -> Rect {
    if change(app).is_none() {
        return crumb;
    }
    let title = if crumb.width >= 40 {
        "Open in browser"
    } else {
        "Browser"
    };
    let width = title.len() as u16 + 2;
    let start = crumb.width.saturating_sub(width);
    let action = Action::Forge(ForgeAction::Open(Target::Pull));
    layout.button(f, cut(crumb, start, width), title, true, action);
    cut(crumb, 0, start)
}

fn describe(text: &mut Document, change: &Change) {
    text.add(&format!("#{}  {}", change.number, change.title), Ink::Title);
    let from = match &change.source {
        Some(source) if *source != change.repo => format!("{source}:{}", change.branch),
        _ => change.branch.clone(),
    };
    text.add(
        &format!(
            "{} · by {} · {from} → {}",
            change.state.word(),
            change.author,
            change.base
        ),
        Ink::Muted,
    );
    if !change.state.is_open() {
        return;
    }
    text.blank();
    if change.conflict == Some(true) {
        text.add(&format!("Conflicts with {}", change.base), Ink::Bad);
    }
    let ink = match change.checks.outcome {
        Some(Outcome::Failed) => Ink::Bad,
        Some(Outcome::Pending) => Ink::Warning,
        Some(Outcome::Passed) => Ink::Good,
        None => Ink::Muted,
    };
    let checks = change.checks.describe();
    text.add(&format!("Checks    {checks}"), ink);
    for (i, check) in change.checks.failing.iter().enumerate() {
        let action = Action::Forge(ForgeAction::Open(Target::Check(i)));
        let line = format!("  × {}", check.name);
        if check.url.is_empty() {
            text.add(&line, Ink::Bad);
        } else {
            text.link(&line, Ink::Bad, action);
        }
    }
    let ink = match change.review {
        Review::Approved => Ink::Good,
        Review::ChangesRequested => Ink::Warning,
        Review::None | Review::Required => Ink::Muted,
    };
    text.add(&format!("Review    {}", change.review.word()), ink);
    if change.unresolved > 0 {
        let line = format!("Threads   {} unresolved", change.unresolved);
        text.add(&line, Ink::Warning);
    }
}

fn write(app: &App, width: u16) -> Document {
    let mut text = Document::new(width);
    let tree = &app.current().tree;
    let known = app.forge.pulls.projects.get(&tree.project);
    let checked = known.and_then(|p| p.checked);
    let problem = known.and_then(|p| p.problem.as_ref());
    match change(app) {
        Some(change) => describe(&mut text, change),
        None if checked.is_some() => {
            let branch = crate::sessions::clean(&tree.branch);
            text.add(&format!("No pull request for {branch}"), Ink::Text);
        }
        None if problem.is_none() => text.add("Asking the service…", Ink::Muted),
        None => {}
    }
    if let Some(problem) = problem {
        if checked.is_some() {
            text.blank();
        }
        text.add(&problem.message(), Ink::Bad);
        if let Some(fix) = problem.fix() {
            text.add(&format!("Run {fix}"), Ink::Warning);
        }
    }
    if let Some(at) = checked {
        text.blank();
        text.add(&format!("Checked {}", ago(at)), Ink::Muted);
    }
    text.blank();
    text.add("Links", Ink::Title);
    let links = app.forge.pulls.links.get(&tree.root);
    for (i, link) in links.into_iter().flatten().enumerate() {
        let line = format!("{}  {}", link.label(), link.word());
        text.link(&line, Ink::Link, app.link_action(i, link));
        text.remove(Action::Forge(ForgeAction::Unlink(i)));
    }
    let add = Action::Forge(ForgeAction::AddLink);
    text.link("+ Link an issue or PR", Ink::Good, add);
    text
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, area: Rect) {
    let area = inset(area, 1, 0);
    let text = write(app, area.width);
    text.draw(f, layout, area, app.current().tabs[index].top);
}

pub fn scroll(app: &mut App, index: usize, height: u16, delta: i32) {
    let pane = app.layout.geometry.panes.iter().find(|p| p.tab == index);
    let Some(width) = pane.map(|p| inset(p.body(), 1, 0).width) else {
        return;
    };
    let text = write(app, width);
    let tab = &mut app.current_mut().tabs[index];
    let top = text.top(tab.top, height);
    tab.top = text.top(top.saturating_add_signed(delta as isize), height);
}
