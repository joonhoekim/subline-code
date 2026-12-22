//! One issue with its discussion.
use super::issues::ago;
use crate::{
    Action, App,
    app::{ForgeAction, HandAction, forge::Target},
    forge::issues::Detail,
    ui::{
        Layout, cut,
        document::{Document, Ink},
        inset,
    },
};
use ratatui::{Frame, layout::Rect};

fn detail(app: &App, number: u64) -> Option<&Detail> {
    let key = (app.current().tree.project.clone(), number);
    app.forge.issues.details.get(&key)
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, number: u64, crumb: Rect) -> Rect {
    if detail(app, number).is_none_or(|d| d.issue.is_none()) {
        return crumb;
    }
    let wide = crumb.width >= 48;
    let (start, hand, open) = if wide {
        ("New worktree", "Hand to an agent…", "Open in browser")
    } else {
        ("Worktree", "Agent…", "Browser")
    };
    let mut all = vec![(start, true, Action::Forge(ForgeAction::Start(number)))];
    if app.can_hand_issue(number) {
        all.push((hand, false, Action::Hand(HandAction::Issue(number))));
    }
    let open_page = ForgeAction::Open(Target::Issue(number));
    all.push((open, false, Action::Forge(open_page)));
    let mut end = crumb.width;
    for (title, on, action) in all {
        let width = title.chars().count() as u16 + 2;
        if width > end {
            break;
        }
        end -= width;
        layout.button(f, cut(crumb, end, width), title, on, action);
    }
    cut(crumb, 0, end)
}

fn write(detail: &Detail, number: u64, width: u16) -> Document {
    let mut text = Document::new(width);
    if let Some(problem) = &detail.problem {
        text.add(&problem.message(), Ink::Bad);
        if let Some(fix) = problem.fix() {
            text.add(&format!("Run {fix}"), Ink::Warning);
        }
        text.blank();
    }
    let Some(issue) = &detail.issue else {
        if detail.problem.is_none() {
            text.add("Asking the service…", Ink::Muted);
        }
        return text;
    };
    text.add(&format!("#{number}  {}", issue.title), Ink::Title);
    let state = if issue.open { "open" } else { "closed" };
    let mut line = format!(
        "{state} · by {} · changed {}",
        issue.author,
        ago(issue.updated)
    );
    if !issue.assignees.is_empty() {
        line += &format!(" · assigned to {}", issue.assignees.join(", "));
    }
    text.add(&line, Ink::Muted);
    if !issue.labels.is_empty() {
        text.add(&issue.labels.join(", "), Ink::Link);
    }
    text.blank();
    let body = if issue.body.is_empty() {
        "No description"
    } else {
        &issue.body
    };
    text.add(body, Ink::Text);
    if issue.more_comments {
        text.blank();
        text.add("Older comments are only in the browser", Ink::Warning);
    }
    for comment in &issue.comments {
        text.blank();
        text.add(
            &format!("{} · {}", comment.author, ago(comment.created)),
            Ink::Good,
        );
        text.add(&comment.body, Ink::Text);
    }
    text
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, number: u64, area: Rect) {
    let blank = Detail::default();
    let detail = detail(app, number).unwrap_or(&blank);
    let area = inset(area, 1, 0);
    let mut kept = detail.wrapped.borrow_mut();
    if kept.as_ref().is_none_or(|(width, _)| *width != area.width) {
        *kept = Some((area.width, write(detail, number, area.width)));
    }
    if let Some((_, text)) = kept.as_ref() {
        text.draw(f, layout, area, app.current().tabs[index].top);
    }
}

pub fn scroll(app: &mut App, index: usize, number: u64, height: u16, delta: i32) {
    let Some(detail) = detail(app, number) else {
        return;
    };
    let kept = detail.wrapped.borrow();
    let Some((_, text)) = kept.as_ref() else {
        return;
    };
    let top = text.top(app.current().tabs[index].top, height);
    let top = text.top(top.saturating_add_signed(delta as isize), height);
    drop(kept);
    app.current_mut().tabs[index].top = top;
}
