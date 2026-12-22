//! The patch of one changed file.
use super::{Page, Saved, saved::relative};
use crate::{
    App, Worktree,
    changes::{Key, Kind},
    panes::Passive,
    sessions::clean,
    theme,
    ui::{label, row},
};
use ratatui::{Frame, layout::Rect, style::Stylize, text::Line};
use std::path::Path;

pub fn title(w: &Worktree, key: &Key) -> String {
    let path = if w.tree.git {
        label(&key.path)
    } else {
        clean(&key.path.to_string_lossy())
    };
    let prefix = match key.kind {
        Kind::Changes => "±",
        Kind::Staged => "Staged",
        Kind::Committed => "Committed",
        Kind::Conflicts => "Conflict",
    };
    format!("{prefix} {path}")
}

pub fn heading(key: &Key) -> String {
    format!(
        "{}  /  {}",
        key.kind.label(),
        clean(&key.path.to_string_lossy())
    )
}

fn lines(app: &App, index: usize) -> &[String] {
    match app.passive.get(&index) {
        Some(Passive::Diff(lines)) => lines,
        _ => &app.diff,
    }
}

pub fn draw(f: &mut Frame, app: &App, index: usize, a: Rect) {
    let palette = theme::get();
    let w = app.current();
    let diff = lines(app, index);
    let top = w.tabs[index]
        .top
        .min(diff.len().saturating_sub(a.height as usize));
    if diff.is_empty() {
        row(f, a, 1, "  No patch to display".fg(palette.muted))
    }
    for (r, line) in a.rows().zip(diff.iter().skip(top)) {
        let color = if line.starts_with('+') {
            palette.mint
        } else if line.starts_with('-') {
            palette.red
        } else if line.starts_with("@@") {
            palette.blue
        } else if line.starts_with("diff ") || line.starts_with("index ") {
            palette.muted
        } else {
            palette.text
        };
        f.render_widget(Line::from(line.as_str()).fg(color), r)
    }
}

pub fn show(app: &mut App, key: &Key) -> Result<(), String> {
    let w = app.current();
    let lines = w.changes.diff(&w.tree.root, key);
    app.diff = lines.unwrap_or_else(|e| vec![clean(&e)]);
    Ok(())
}

pub fn scroll(app: &mut App, index: usize, height: u16, delta: i32) {
    if app.current().active != Some(index) && !app.passive.contains_key(&index) {
        return;
    }
    let end = lines(app, index).len().saturating_sub(usize::from(height));
    let tab = &mut app.current_mut().tabs[index];
    let top = tab.top.min(end).saturating_add_signed(delta as isize);
    tab.top = top.min(end);
}

pub fn save(key: &Key) -> Option<Saved> {
    Some(Saved::Diff {
        path: key.path.to_str()?.into(),
        section: key.kind.label().into(),
    })
}

pub fn restore(path: &Path, section: &str) -> Option<Page> {
    let kinds = [
        Kind::Conflicts,
        Kind::Changes,
        Kind::Staged,
        Kind::Committed,
    ];
    let kind = kinds.into_iter().find(|k| k.label() == section)?;
    let path = path.to_owned();
    relative(&path).then_some(Page::Diff(Key { path, kind }))
}
