//! Pull requests of a project or of all of them, to compare and open.
use super::issues::ago;
use crate::{
    Action, App,
    app::RequestAction,
    forge::requests::{Address, Listing, role_word, tag},
    theme,
    ui::{Layout, cut, document::beginning, paint, pulls::mark, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
};
use subline_forge::{change::Role, clock, issue::Which};
use unicode_width::UnicodeWidthStr;

/// The services answer at most this many in one request.
pub const MOST: u32 = 100;

fn listing(app: &App) -> Option<&Listing> {
    app.forge.requests.lists.get(&app.current().tree.project)
}

pub fn selected(app: &App) -> Option<&Address> {
    let list = listing(app)?;
    list.rows.get(list.list.index).map(|(address, _)| address)
}

/// What an action names an entry by.
pub fn name(address: &Address) -> u64 {
    tag(&address.full())
}

pub fn controls(f: &mut Frame, layout: &mut Layout, crumb: Rect) -> Rect {
    let start = crumb.width.saturating_sub(8);
    let search = Action::Request(RequestAction::Search);
    layout.button(f, cut(crumb, start, 8), "Search", true, search);
    cut(crumb, 0, start)
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) {
    if area.height < 5 {
        return;
    }
    let p = theme::get();
    let blank = Listing::default();
    let list = listing(app).unwrap_or(&blank);
    let mut buttons = |line: u16, all: Vec<(&str, bool, RequestAction)>| {
        let mut x = 1;
        for (word, on, action) in all {
            let width = word.len() as u16 + 2;
            let button = cut(strip(area, line), x, width);
            layout.button(f, button, word, on, Action::Request(action));
            x += width + u16::from(area.width >= 40);
        }
    };
    let states = [Which::Open, Which::Closed, Which::All];
    let mut first: Vec<_> = states
        .map(|w| (w.word(), list.query.which == w, RequestAction::Which(w)))
        .into();
    let everywhere = RequestAction::Everywhere;
    first.push(("all projects", list.everywhere, everywhere));
    buttons(0, first);
    let roles = [Role::Any, Role::Author, Role::Reviewer];
    let roles = roles.map(|r| (role_word(r), list.query.role == r, RequestAction::Role(r)));
    buttons(1, roles.into());
    let line = cut(strip(area, 2), 1, area.width - 1);
    if let Some((name, problem)) = list.problems.first() {
        let more = match list.problems.len() {
            1 => String::new(),
            n => format!(" (and {} more)", n - 1),
        };
        let text = format!("{name}: {}{more}", problem.message());
        row(f, line, 0, beginning(&text, line.width).fg(p.red));
    } else if let Some(at) = list.checked {
        let mut text = format!("{} pull requests", list.rows.len());
        if !list.typed.is_empty() {
            text += &format!(" · {}", subline_forge::text::line(&list.typed));
        }
        text += &format!(" · checked {}", ago(at));
        row(f, line, 0, beginning(&text, line.width).fg(p.muted));
    } else {
        row(f, line, 0, "Asking the service…".fg(p.muted));
    }
    let mut body = Rect::new(area.x, area.y + 3, area.width, area.height - 3);
    if list.rows.is_empty() {
        let fix = list.problems.first().and_then(|(_, p)| p.fix());
        if let Some(fix) = fix {
            row(f, body, 0, format!(" Run {fix}").fg(p.gold));
        } else if list.problems.is_empty() && list.checked.is_some() {
            row(f, body, 0, " No pull requests match".fg(p.muted));
        }
        return;
    }
    if list.rows.len() >= list.query.limit as usize && list.query.limit < MOST {
        body.height -= 1;
        let more = cut(strip(area, area.height - 1), 1, 11);
        let action = Action::Request(RequestAction::More);
        layout.button(f, more, "Show more", false, action);
    }
    let first = list.list.first(list.rows.len(), usize::from(body.height));
    let rows = list.rows.iter().enumerate().skip(first);
    for (r, (i, (address, change))) in body.rows().zip(rows) {
        let on = i == list.list.index;
        if on {
            paint(f, r, p.selected);
        }
        let age = clock::age(change.updated, clock::now());
        let mut end = age.width() as u16 + 1;
        let at = cut(r, r.width.saturating_sub(end), end);
        row(f, at, 0, age.fg(p.muted));
        // The state in words, then who and where, as far as there is room.
        let mut column = |text: String, least: u16, ink| {
            if r.width < least || text.is_empty() {
                return;
            }
            let text = beginning(&text, r.width / 4);
            let width = text.width() as u16 + 2;
            end += width;
            row(f, cut(r, r.width - end, width), 0, text.fg(ink));
        };
        let (symbol, ink) = mark(change);
        column(change.author.clone(), 60, p.muted);
        if list.everywhere {
            column(change.repo.clone(), 60, p.blue);
        }
        column(change.summary(), 100, ink);
        let head = Line::from(vec![
            if on { "› " } else { "  " }.fg(p.mint),
            symbol.fg(ink).bold(),
            format!(" {}  ", address.short()).fg(p.muted),
        ]);
        let taken = head.width() as u16;
        row(f, r, 0, head);
        let place = cut(r, taken, r.width.saturating_sub(taken + end + 1));
        let ink = Style::new().fg(if on { p.mint } else { p.text });
        let title = Line::styled(beginning(&change.title, place.width), ink);
        row(f, place, 0, title);
        layout.add(r, Action::Request(RequestAction::Open(name(address))));
    }
}

pub fn scroll(app: &mut App, delta: i32) {
    let project = app.current().tree.project.clone();
    app.forge.requests.list(&project).list.scroll(delta);
}
