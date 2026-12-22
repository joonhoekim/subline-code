//! The query and its results as a tree of files.
use crate::{
    Action, App, Worktree,
    app::SearchAction,
    search::{Focus, LIMIT, Search, Toggle},
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, paint, row, strip},
    widgets::TextField,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::Stylize,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

pub fn title(w: &Worktree) -> String {
    if w.search.query.is_empty() {
        "Search".into()
    } else {
        format!("⌕ {}", &*w.search.query)
    }
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, area: Rect) {
    let w = app.current();
    let search = &w.search;
    let typing = w.active == Some(index) && !app.focus_right && !app.overlay.is_open();
    let mut y = 0;
    let mut line = || {
        y += 1;
        (y <= area.height).then(|| strip(area, y - 1))
    };
    let wide = area.width >= 56;
    let Some(first) = line() else { return };
    let query = if wide {
        cut(first, 0, area.width - 17)
    } else {
        first
    };
    field(
        f,
        layout,
        search,
        typing,
        Focus::Query,
        "⌕ ",
        "Text to find",
        query,
    );
    let options = if wide {
        cut(first, area.width - 16, 16)
    } else {
        let Some(line) = line() else { return };
        line
    };
    let mut x = 0;
    for (label, width, on, option) in [
        ("Aa", 4, search.case, Toggle::Case),
        ("Word", 6, search.word, Toggle::Word),
        (".*", 4, search.regex, Toggle::Regex),
    ] {
        let action = Action::Search(SearchAction::Toggle(option));
        layout.button(f, cut(options, x, width), label, on, action);
        x += width + 1;
    }
    let Some(first) = line() else { return };
    let (include, exclude) = if wide {
        let half = area.width / 2;
        (cut(first, 0, half - 1), cut(first, half, area.width))
    } else {
        let Some(second) = line() else { return };
        (first, second)
    };
    let hint = "*.rs, src/ui";
    field(
        f,
        layout,
        search,
        typing,
        Focus::Include,
        "Only in ",
        hint,
        include,
    );
    field(
        f,
        layout,
        search,
        typing,
        Focus::Exclude,
        "Leave out ",
        "tests",
        exclude,
    );
    let Some(status) = line() else { return };
    summary(f, layout, search, status);
    let top = status.y + 1 - area.y;
    let list = Rect::new(area.x, area.y + top, area.width, area.height - top);
    results(
        f,
        layout,
        search,
        typing && search.focus == Focus::Results,
        list,
    );
}

#[allow(clippy::too_many_arguments)]
fn field(
    f: &mut Frame,
    layout: &mut Layout,
    search: &Search,
    typing: bool,
    focus: Focus,
    label: &str,
    hint: &str,
    area: Rect,
) {
    let p = theme::get();
    let text: &TextField = match focus {
        Focus::Include => &search.include,
        Focus::Exclude => &search.exclude,
        _ => &search.query,
    };
    let focused = typing && search.focus == focus;
    paint(f, area, if focused { p.selected } else { p.rule });
    let ink = if focused { p.mint } else { p.muted };
    let width = label.width() as u16;
    row(f, area, 0, format!(" {label}").fg(ink));
    let input = cut(area, width + 1, area.width);
    if text.is_empty() {
        row(
            f,
            cut(input, 1, input.width),
            0,
            hint.to_owned().fg(p.muted),
        );
    }
    text.draw(f, input, focused, p.text);
    layout.add(area, Action::Search(SearchAction::Focus(focus)));
}

fn summary(f: &mut Frame, layout: &mut Layout, search: &Search, line: Rect) {
    let p = theme::get();
    let mut end = line.width;
    if search.count > 0 {
        for (label, step) in [("›", 1), ("‹", -1)] {
            end = end.saturating_sub(3);
            let action = Action::Search(SearchAction::Step(step));
            layout.button(f, cut(line, end, 3), label, false, action);
        }
    }
    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let found = || {
        let files = plural(search.groups.len(), "file");
        format!("{} in {files}", plural(search.count, "line"))
    };
    let text = if search.query.is_empty() {
        "Searches every file Git does not ignore".fg(p.muted)
    } else if search.running() {
        format!("Searching… {}", found()).fg(p.gold)
    } else {
        match &search.result {
            Some(Err(error)) => error.clone().fg(p.red),
            Some(Ok(true)) => format!("First {LIMIT} lines. Add a word or a pattern.").fg(p.gold),
            Some(Ok(false)) if search.count == 0 => "No matches".fg(p.muted),
            _ => format!("{} · {}", found(), search.tool).fg(p.muted),
        }
    };
    row(f, cut(line, 1, end.saturating_sub(1)), 0, text);
}

fn results(f: &mut Frame, layout: &mut Layout, search: &Search, focused: bool, area: Rect) {
    let p = theme::get();
    let rows = search.rows();
    let selected = rows.iter().position(|r| *r == search.cursor).unwrap_or(0);
    let first = search.view.layout(rows.len(), area.height.into(), selected);
    for (line, &(file, hit)) in area.rows().zip(rows.iter().skip(first)) {
        let group = &search.groups[file];
        let current = (file, hit) == search.cursor;
        if current {
            paint(f, line, if focused { p.selected } else { p.rule });
        }
        layout.add(line, Action::Search(SearchAction::Row((file, hit))));
        let Some(hit) = hit.map(|i| &group.hits[i]) else {
            let count = format!(" {}", group.hits.len());
            let room = line.width.saturating_sub(count.len() as u16 + 3);
            let path = clean(&group.path.to_string_lossy());
            let mark = if group.folded { "▸ " } else { "▾ " };
            let spans = vec![
                mark.fg(p.muted),
                tree::fit(&path, room).to_string().fg(p.blue).bold(),
                count.fg(p.muted),
            ];
            row(f, line, 0, Line::from(spans));
            continue;
        };
        let number = format!("{:>6}  ", hit.line + 1);
        let room = usize::from(line.width).saturating_sub(number.len());
        let mut spans = vec![number.fg(p.muted)];
        spans.extend(excerpt(&hit.text, &hit.ranges, room, current && focused));
        row(f, line, 0, Line::from(spans));
    }
}

/// A line with its matches marked. When the first one would not fit, the text
/// starts a little before it.
fn excerpt(
    text: &str,
    ranges: &[std::ops::Range<usize>],
    room: usize,
    current: bool,
) -> Vec<Span<'static>> {
    let p = theme::get();
    let mut from = 0;
    if let Some(range) = ranges.first()
        && text[..range.end].width() > room
    {
        from = range.start;
        for (i, c) in text[..range.start].char_indices().rev().take(room / 4) {
            from = i;
            if c == ' ' && range.start - i > room / 5 {
                break;
            }
        }
    }
    let ink = if current { p.mint } else { p.text };
    let mut spans = vec![];
    if from > 0 {
        spans.push("…".fg(p.muted));
    }
    let mut at = from;
    for range in ranges {
        let start = range.start.max(at);
        spans.push(text[at..start].to_owned().fg(ink));
        spans.push(
            text[start..range.end.max(start)]
                .to_owned()
                .fg(p.gold)
                .bold(),
        );
        at = range.end.max(start);
    }
    spans.push(text[at..].to_owned().fg(ink));
    spans
}

pub fn scroll(app: &mut App, delta: i32) {
    app.current_mut().search.view.scroll(delta);
}
