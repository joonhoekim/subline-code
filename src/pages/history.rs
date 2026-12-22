//! The list of commits with its search, and the message of the selected one.
use super::{Page, Saved, saved::relative};
use crate::{
    Action, App, Worktree,
    app::HistoryAction,
    files::breaks,
    history::{
        History,
        graph::Cell,
        log::{Commit, LIMIT, Ref},
    },
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, label, paint, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Stylize},
    text::{Line, Span},
};
use std::path::{Path, PathBuf};
use subline_forge::clock;
use unicode_width::UnicodeWidthStr;

pub fn title(dir: &Path) -> String {
    if dir.as_os_str().is_empty() {
        "History".into()
    } else {
        format!("History {}", label(dir))
    }
}

pub fn heading(w: &Worktree, dir: &Path) -> String {
    let branches = match w.histories.get(dir) {
        Some(history) if history.all => "All branches and tags",
        _ => "What is checked out",
    };
    if dir.as_os_str().is_empty() {
        format!("History  /  {branches}")
    } else {
        format!("{}  /  {branches}", clean(&dir.to_string_lossy()))
    }
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, dir: &Path, area: Rect) {
    let w = app.current();
    let Some(history) = w.histories.get(dir).filter(|_| area.height > 2) else {
        return;
    };
    let focused = w.active == Some(index) && !app.focus_right && !app.overlay.is_open();
    search(f, layout, history, focused, strip(area, 0));
    status(f, history, strip(area, 1));
    let body = Rect::new(area.x, area.y + 2, area.width, area.height - 2);
    let keys = app.show_keys();
    if let (Some(top), Some(commit)) = (history.message, history.selected()) {
        return message(f, layout, history, commit, top, keys, body);
    }
    let below = if body.height >= 14 {
        body.height * 2 / 5
    } else {
        0
    };
    let list = Rect {
        height: body.height - below,
        ..body
    };
    commits(f, layout, history, focused && !history.typing, list);
    if let Some(commit) = history.selected().filter(|_| below > 0) {
        let line = strip(body, list.height);
        row(
            f,
            line,
            0,
            "─".repeat(line.width.into()).fg(theme::get().rule),
        );
        let area = Rect::new(body.x, line.y + 1, body.width, below - 1);
        message(f, layout, history, commit, 0, keys, area);
    }
}

fn search(f: &mut Frame, layout: &mut Layout, history: &History, focused: bool, line: Rect) {
    let p = theme::get();
    let typing = focused && history.typing;
    let buttons = if line.width >= 50 { 14 } else { 5 };
    let field = cut(line, 0, line.width - buttons);
    paint(f, field, if typing { p.selected } else { p.rule });
    row(f, field, 0, " ⌕ ".fg(if typing { p.mint } else { p.muted }));
    let input = cut(field, 3, field.width);
    if history.query.is_empty() {
        let hint = "Message, commit ID, author:NAME or path:NAME";
        row(f, cut(input, 1, input.width), 0, hint.fg(p.muted));
    }
    history.query.draw(f, input, typing, p.text);
    layout.add(field, Action::History(HistoryAction::Search));
    let name = if buttons > 5 { "All branches" } else { "All" };
    let button = cut(line, line.width - buttons, buttons);
    let action = Action::History(HistoryAction::All(!history.all));
    layout.button(f, button, name, history.all, action);
}

fn status(f: &mut Frame, history: &History, line: Rect) {
    let p = theme::get();
    let count = history.commits.len();
    let found = match count {
        1 => "1 commit".to_owned(),
        n => format!("{n} commits"),
    };
    let searched = !history.query.is_empty();
    let text = match &history.result {
        Some(Err(error)) => error.clone().fg(p.red),
        Some(Ok(true)) => {
            format!("The newest {LIMIT} commits. A search goes further back.").fg(p.gold)
        }
        Some(Ok(false)) if count == 0 && searched => "No commits match".fg(p.muted),
        Some(Ok(false)) if count == 0 => "No commits yet".fg(p.muted),
        Some(Ok(false)) => found.fg(p.muted),
        None if history.running() && searched => format!("Searching… {found}").fg(p.gold),
        None if history.running() => "Reading…".fg(p.muted),
        // More are read when they come into sight.
        None => format!("{} of {count}+", history.list.index + 1).fg(p.muted),
    };
    row(f, cut(line, 1, line.width - 1), 0, text);
}

fn lane(index: u8) -> Color {
    let p = theme::get();
    [p.mint, p.blue, p.gold, p.red][usize::from(index) % 4]
}

fn graph(cells: &[Cell], width: usize) -> Vec<Span<'static>> {
    let mut spans: Vec<_> = cells
        .iter()
        .take(width)
        .map(|&(symbol, index)| symbol.to_string().fg(lane(index)))
        .collect();
    if cells.len() > width && width > 0 {
        spans[width - 1] = "…".fg(theme::get().muted);
    }
    let rest = width.saturating_sub(cells.len());
    spans.push(" ".repeat(rest + 1).into());
    spans
}

fn badges(refs: &[Ref], room: usize) -> Vec<Span<'static>> {
    let p = theme::get();
    let mut spans = vec![];
    let mut left = room;
    for name in refs {
        let (text, ink) = match name {
            Ref::Head(name) => (format!("[{name}]"), p.mint),
            Ref::Branch(name) => (format!("[{name}]"), p.blue),
            Ref::Remote(name) => (format!("[{name}]"), p.muted),
            Ref::Tag(name) => (format!("<{name}>"), p.gold),
        };
        let text = tree::fit(&text, left.min(28) as u16);
        if left < 6 {
            spans.push("… ".fg(p.muted));
            break;
        }
        left = left.saturating_sub(text.width() + 1);
        spans.push(text.fg(ink));
        spans.push(" ".into());
    }
    spans
}

fn commits(f: &mut Frame, layout: &mut Layout, history: &History, focused: bool, area: Rect) {
    let p = theme::get();
    let count = history.commits.len();
    let first = history.list.first(count, area.height.into());
    let shown = history.commits.iter().enumerate().skip(first);
    let shown: Vec<_> = shown.take(area.height.into()).collect();
    let widest = shown.iter().map(|(_, c)| c.graph.len()).max().unwrap_or(0);
    let lanes = widest.min(usize::from(area.width) / 4);
    let now = clock::now();
    for (line, (i, commit)) in area.rows().zip(shown) {
        let on = i == history.list.index;
        if on {
            paint(f, line, if focused { p.selected } else { p.rule });
        }
        layout.add(line, Action::History(HistoryAction::Row(i)));
        let mut end = line.width;
        let mut column = |f: &mut Frame, width: u16, text: String, ink: Color| {
            end -= width;
            let text = tree::fit(&text, width - 1);
            row(f, cut(line, end, width), 0, text.fg(ink));
        };
        column(f, 5, clock::age(commit.time, now), p.muted);
        if line.width >= 64 {
            column(f, 16, commit.author.to_string(), p.muted);
        }
        if line.width >= 90 {
            let id = commit.id.get(..8).unwrap_or(&commit.id);
            column(f, 10, id.to_owned(), p.blue);
        }
        let mut spans = vec![if on { "›" } else { " " }.fg(p.mint)];
        if lanes > 0 {
            spans.extend(graph(&commit.graph, lanes));
        }
        let taken: usize = spans.iter().map(Span::width).sum();
        let room = usize::from(end).saturating_sub(taken + 1);
        spans.extend(badges(&commit.refs, room / 2));
        let ink = if on { p.mint } else { p.text };
        spans.push(commit.subject.to_string().fg(ink));
        row(f, cut(line, 0, end.saturating_sub(1)), 0, Line::from(spans));
    }
}

/// The commit as Git keeps it, with what can be done with it.
fn message(
    f: &mut Frame,
    layout: &mut Layout,
    history: &History,
    commit: &Commit,
    top: usize,
    shown: bool,
    area: Rect,
) {
    use crate::keys::history as keys;
    let p = theme::get();
    let whole = history.message.is_some();
    let mut x = 0;
    for (key, name, action) in [
        ("↵".into(), "Changes", HistoryAction::Open),
        (
            keys::MESSAGE.key(),
            if whole { "List" } else { "Message" },
            HistoryAction::Message,
        ),
        (keys::COPY.key(), "Copy ID", HistoryAction::Copy),
        (
            keys::WORKTREE.key(),
            "New worktree",
            HistoryAction::Worktree,
        ),
    ] {
        let key = if shown && area.width >= 76 {
            key.as_str()
        } else {
            ""
        };
        let keycap = if key.is_empty() { 0 } else { key.width() + 3 };
        let width = (name.width() + keycap + 2) as u16;
        if x + width > area.width {
            break;
        }
        let button = cut(strip(area, 0), x, width);
        layout.shortcut(f, button, key, name, false, Action::History(action));
        x += width;
    }
    // The subject comes first, since a small window shows few lines.
    let mut lines = vec![(commit.subject.to_string(), p.text)];
    match history.detail() {
        None => lines.push(("Reading…".into(), p.muted)),
        Some(Err(error)) => lines.push((clean(error), p.red)),
        Some(Ok(detail)) => {
            lines.push((format!("{}, {}", detail.author, detail.date), p.muted));
            if let Some(committer) = &detail.committer {
                lines.push((format!("Committed by {committer}"), p.muted));
            }
            lines.push((commit.id.to_string(), p.blue));
            if detail.parents.len() > 1 {
                lines.push((format!("Merges {}", detail.parents.join(" and ")), p.muted));
            }
            let body = detail.message.iter().skip(1);
            lines.extend(body.map(|l| (l.clone(), p.text)));
        }
    }
    let text = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
    let width = usize::from(text.width).saturating_sub(2).max(1);
    let mut rows = vec![];
    for (line, ink) in lines {
        let mut starts = vec![0];
        breaks(&line, width, |byte| starts.push(byte));
        for (i, &start) in starts.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(line.len());
            rows.push(line[start..end].to_owned().fg(ink));
        }
    }
    // Past the end the last lines stay.
    let height = usize::from(text.height);
    let last = rows.len().saturating_sub(height);
    history.last_line.set(last);
    let top = top.min(last);
    let more = rows.len() > top + height;
    for (r, line) in text.rows().zip(rows.into_iter().skip(top)) {
        row(f, cut(r, 1, r.width), 0, line);
    }
    if more && !whole {
        let last = strip(text, text.height - 1);
        paint(f, last, p.base);
        // Over the text that is there.
        let more = format!("{:1$}", "…", last.width.into());
        row(f, cut(last, 1, last.width), 0, more.fg(p.muted));
    }
}

/// The program starts once the page is on screen.
pub fn show(app: &mut App, dir: &Path) {
    let histories = &mut app.current_mut().histories;
    histories
        .entry(dir.to_owned())
        .or_insert_with(|| History::new(true));
}

pub fn scroll(app: &mut App, dir: &Path, delta: i32) {
    if let Some(history) = app.current_mut().histories.get_mut(dir) {
        match &mut history.message {
            Some(top) => {
                let last = history.last_line.get();
                *top = (*top)
                    .min(last)
                    .saturating_add_signed(delta as isize)
                    .min(last);
            }
            None => history.list.scroll(delta),
        }
    }
}

pub fn save(dir: &Path) -> Option<Saved> {
    dir.to_str().map(|dir| Saved::History(dir.into()))
}

pub fn restore(dir: &Path) -> Option<Page> {
    let valid = dir.as_os_str().is_empty() || relative(dir);
    valid.then(|| Page::History(PathBuf::from(dir)))
}
