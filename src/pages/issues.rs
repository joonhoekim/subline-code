//! The issues of a project, to look through and open.
use crate::app::command;
use crate::{
    Action, App,
    app::{ForgeAction, forge::MOST_ISSUES},
    forge::issues::Listing,
    theme,
    ui::{Layout, cut, document::beginning, paint, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
};
use subline_forge::{clock, issue::Which};
use unicode_width::UnicodeWidthStr;

fn listing(app: &App) -> Option<&Listing> {
    app.forge.issues.lists.get(&app.current().tree.project)
}

pub fn selected(app: &App) -> Option<u64> {
    let list = listing(app)?;
    list.rows.get(list.list.index).map(|issue| issue.number)
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, crumb: Rect) -> Rect {
    let keys = app.show_keys() && crumb.width >= 32;
    let key = if keys {
        command::forge::SEARCH.key()
    } else {
        String::new()
    };
    let width = if key.is_empty() {
        8
    } else {
        10 + key.width() as u16
    };
    let start = crumb.width.saturating_sub(width);
    layout.shortcut(
        f,
        cut(crumb, start, width),
        &key,
        "Search",
        true,
        Action::Forge(ForgeAction::Search),
    );
    cut(crumb, 0, start)
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) {
    if area.height < 4 {
        return;
    }
    let p = theme::get();
    let blank = Listing::default();
    let list = listing(app).unwrap_or(&blank);
    let mut x = 1;
    let which = [Which::Open, Which::Closed, Which::All];
    let states = which.map(|w| {
        let on = list.query.which == w;
        (w.word(), on, ForgeAction::Which(w))
    });
    let mine = ("mine", list.query.mine, ForgeAction::Mine);
    for (word, on, action) in states.into_iter().chain([mine]) {
        let width = word.len() as u16 + 2;
        let button = cut(strip(area, 0), x, width);
        layout.button(f, button, word, on, Action::Forge(action));
        // All four have to fit beside the sidebar of the smallest window.
        x += width + u16::from(area.width >= 30);
    }
    let line = cut(strip(area, 1), 1, area.width - 1);
    match (&list.problem, list.checked) {
        (Some(problem), _) => row(f, line, 0, problem.message().fg(p.red)),
        (None, None) => row(f, line, 0, "Asking the service…".fg(p.muted)),
        (None, Some(at)) => {
            let repo = list.repo.as_ref().map_or("", |r| r.path.as_str());
            let mut text = format!("{repo} · {} issues", list.rows.len());
            if !list.typed.is_empty() {
                text += &format!(" · {}", subline_forge::text::line(&list.typed));
            }
            text += &format!(" · checked {}", ago(at));
            row(f, line, 0, beginning(&text, line.width).fg(p.muted));
        }
    }
    let mut body = Rect::new(area.x, area.y + 3, area.width, area.height - 3);
    if let Some(fix) = list.problem.as_ref().and_then(|p| p.fix()) {
        let text = format!("Run {fix}");
        row(
            f,
            cut(strip(area, 2), 1, area.width - 1),
            0,
            text.fg(p.gold),
        );
    }
    if list.rows.is_empty() {
        if list.problem.is_none() && list.checked.is_some() {
            row(f, body, 0, " No issues match".fg(p.muted));
        }
        return;
    }
    if list.rows.len() >= list.query.limit as usize && list.query.limit < MOST_ISSUES {
        body.height -= 1;
        let more = strip(area, area.height - 1);
        let button = cut(more, 1, 11);
        layout.button(
            f,
            button,
            "Show more",
            false,
            Action::Forge(ForgeAction::More),
        );
    }
    let height = usize::from(body.height);
    let first = list.list.first(list.rows.len(), height);
    for (r, (i, issue)) in body.rows().zip(list.rows.iter().enumerate().skip(first)) {
        let on = i == list.list.index;
        if on {
            paint(f, r, p.selected);
        }
        let age = clock::age(issue.updated, clock::now());
        let number = format!("#{}", issue.number);
        let mut end = age.width() as u16 + 1;
        row(
            f,
            cut(r, r.width.saturating_sub(end), end),
            0,
            age.fg(p.muted),
        );
        let labels = issue.labels.join(", ");
        if !labels.is_empty() && r.width >= 60 {
            let labels = beginning(&labels, r.width / 4);
            let width = labels.width() as u16 + 2;
            end += width;
            row(f, cut(r, r.width - end, width), 0, labels.fg(p.blue));
        }
        let head = Line::from(vec![
            if on { "› " } else { "  " }.fg(p.mint),
            number.clone().fg(if issue.open { p.mint } else { p.muted }),
            "  ".into(),
        ]);
        let taken = head.width() as u16;
        row(f, r, 0, head);
        let place = cut(r, taken, r.width.saturating_sub(taken + end + 1));
        let ink = Style::new().fg(if on { p.mint } else { p.text });
        row(
            f,
            place,
            0,
            Line::styled(beginning(&issue.title, place.width), ink),
        );
        layout.add(r, Action::Forge(ForgeAction::Issue(issue.number)));
    }
}

pub fn ago(at: u64) -> String {
    match clock::age(at, clock::now()).as_str() {
        "now" => "just now".into(),
        age => format!("{age} ago"),
    }
}

pub fn scroll(app: &mut App, delta: i32) {
    let project = app.current().tree.project.clone();
    app.forge.issues.list(&project).list.scroll(delta);
}
