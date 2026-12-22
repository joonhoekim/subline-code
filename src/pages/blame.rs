//! A file with the commit of each line beside it, and that of the selected
//! line below.
use crate::{
    Action, App,
    app::BlameAction,
    blame::{Blame, Subject, Version},
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, paint, row, strip},
};
use ratatui::{Frame, layout::Rect, style::Stylize, text::Line};
use subline_forge::clock;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn version(version: &Version) -> Option<String> {
    match version {
        Version::Worktree => None,
        Version::Index => Some("staged".into()),
        Version::Commit(id) => {
            let (id, before) = id.strip_suffix('^').map_or((&**id, ""), |id| (id, "^"));
            Some(format!("{}{before}", id.get(..8).unwrap_or(id)))
        }
    }
}

pub fn title(subject: &Subject) -> String {
    let name = clean(&subject.name().to_string_lossy());
    format!("Blame {name}")
}

pub fn heading(subject: &Subject) -> String {
    let path = clean(&subject.full().to_string_lossy());
    match version(&subject.version) {
        Some(version) => format!("Blame  /  {path}  ·  {version}"),
        None => format!("Blame  /  {path}"),
    }
}

pub fn draw(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    index: usize,
    subject: &Subject,
    area: Rect,
) {
    let p = theme::get();
    let w = app.current();
    let Some(blame) = w.blame(subject).filter(|_| area.height > 3) else {
        return;
    };
    let focused = w.active == Some(index) && !app.focus_right && !app.overlay.is_open();
    let text = Rect {
        height: area.height - 2,
        ..area
    };
    match (&blame.text, &blame.result) {
        (Some(_), _) => lines(f, layout, blame, focused, text),
        (None, Some(Err(error))) => row(f, area, 0, format!("  {error}").fg(p.red)),
        (None, _) => row(f, area, 0, "  Reading the file…".fg(p.muted)),
    }
    if blame.text.is_some() {
        let bar = Rect::new(area.x, area.bottom() - 2, area.width, 2);
        paint(f, bar, p.side);
        commit(f, layout, app, blame, bar);
    }
}

fn lines(f: &mut Frame, layout: &mut Layout, blame: &Blame, focused: bool, area: Rect) {
    let p = theme::get();
    let Some(text) = &blame.text else { return };
    let count = text.lines.len();
    if count == 0 {
        return row(f, area, 0, "  This file is empty".fg(p.muted));
    }
    let first = blame.list.first(count, area.height.into());
    let digits = count.to_string().len().max(3);
    let named = area.width >= 70;
    let who = if named { 20 } else { 5 };
    let now = clock::now();
    for (n, (line, i)) in area.rows().zip(first..count).enumerate() {
        let on = i == blame.list.index;
        if on {
            paint(f, line, if focused { p.selected } else { p.rule });
        }
        layout.add(line, Action::Blame(BlameAction::Row(i)));
        if let Some(commit) = blame.commit(i)
            // What the rows belong to stays on screen.
            && (n == 0 || blame.begins(i))
        {
            let new = commit.id.is_empty();
            let age = if new {
                "new".into()
            } else {
                clock::age(commit.time, now)
            };
            let ink = if new { p.gold } else { p.muted };
            if named && !new {
                let name = tree::fit(&commit.author, who - 6);
                row(f, cut(line, 0, who - 5), 0, format!(" {name}").fg(p.blue));
            }
            row(f, cut(line, who - 5, 5), 0, format!("{age:>4}").fg(ink));
        }
        let number = format!("{:>digits$} ", i + 1);
        let start = who + 1 + number.len() as u16;
        let ink = if on { p.mint } else { p.muted };
        row(f, cut(line, who, start), 0, format!("│{number}").fg(ink));
        let room = cut(line, start, line.width);
        let (byte, gap) = skip(&text.lines[i], blame.left);
        let visible = &text.lines[i][byte..];
        let buffer = f.buffer_mut();
        let x = (room.x + gap as u16).min(room.right());
        let (stop, _) = buffer.set_stringn(x, room.y, visible, (room.right() - x).into(), p.text);
        let drawn = Rect::new(x, room.y, stop - x, 1);
        if i < text.colours.covered() {
            text.colours.paint(buffer, drawn, i, byte, visible);
        }
    }
}

/// The first byte at a horizontal offset, and the cells a wide character that
/// crosses it leaves empty.
fn skip(text: &str, left: usize) -> (usize, usize) {
    let mut column = 0;
    for (byte, glyph) in text.grapheme_indices(true) {
        if column >= left {
            return (byte, column - left);
        }
        column += glyph.width();
    }
    (text.len(), 0)
}

fn commit(f: &mut Frame, layout: &mut Layout, app: &App, blame: &Blame, bar: Rect) {
    use crate::keys::blame as keys;
    let p = theme::get();
    let (above, below) = (strip(bar, 0), strip(bar, 1));
    let commit = blame.commit(blame.list.index);
    let mut end = below.width;
    if let Some(commit) = commit.filter(|c| !c.id.is_empty()) {
        let mut buttons = vec![(keys::COPY.key(), "Copy ID", BlameAction::Copy)];
        if commit.previous.is_some() {
            buttons.insert(0, (keys::BEFORE.key(), "Before", BlameAction::Before));
        }
        buttons.insert(0, ("↵".into(), "Commit", BlameAction::Open));
        let shown = app.show_keys() && below.width >= 80;
        let widths = buttons.iter().map(|(key, name, _)| {
            (name.len() + if shown { key.width().max(1) + 5 } else { 2 }) as u16
        });
        let widths: Vec<_> = widths.collect();
        let mut x = below.width.saturating_sub(widths.iter().sum());
        end = x;
        for ((key, name, action), width) in buttons.into_iter().zip(widths) {
            let key = if shown { key.as_str() } else { "" };
            layout.shortcut(
                f,
                cut(below, x, width),
                key,
                name,
                false,
                Action::Blame(action),
            );
            x += width;
        }
        let id = commit.id.get(..8).unwrap_or(&commit.id);
        let line = Line::from(vec![
            format!(" {id} ").fg(p.blue),
            commit.summary.clone().fg(p.text),
        ]);
        row(f, above, 0, line);
        let who = format!(
            " {}, {}",
            commit.author,
            clock::age(commit.time, clock::now())
        );
        row(f, cut(below, 0, end.saturating_sub(1)), 0, who.fg(p.muted));
    } else if commit.is_some() {
        row(f, above, 0, " Not committed yet".fg(p.gold));
    }
    let text = blame.text.as_ref();
    let state = match &blame.result {
        Some(Err(error)) => format!(" {error}").fg(p.red),
        None if blame.running() => " Asking Git…".fg(p.gold),
        _ if text.is_some_and(|t| t.cut) => {
            " Only the first lines of this file are shown".fg(p.gold)
        }
        _ if text.is_some_and(|t| t.skips) => " Skips .git-blame-ignore-revs".fg(p.muted),
        _ => return,
    };
    // An error matters more than the commit, and the rest only where it fits.
    if matches!(&blame.result, Some(Err(_))) || commit.is_none() {
        row(f, above, 0, state);
    } else if usize::from(end) > state.width() + 40 {
        let at = end - state.width() as u16 - 1;
        row(f, cut(below, at, end - at), 0, state);
    }
}

pub fn scroll(app: &mut App, subject: &Subject, delta: i32) {
    if let Some(blame) = app.current_mut().blame_mut(subject) {
        blame.list.scroll(delta);
    }
}
