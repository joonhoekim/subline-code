//! The changes of one file, or of a whole section.
use super::{Page, Saved, saved::relative};
use crate::{
    Action, App, Worktree,
    app::{HistoryAction, ReviewAction},
    changes::{
        Key, Kind,
        load::{Scope, Set},
    },
    diff::{Pane, SPLIT_WIDTH, View},
    sessions::clean,
    theme,
    ui::{Layout, cut, label, row},
};
use ratatui::{Frame, layout::Rect, style::Stylize};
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

pub fn review_title(scope: &Scope) -> String {
    let set = scope.set.label();
    if scope.dir.as_os_str().is_empty() {
        format!("± {set}")
    } else {
        format!("± {} · {set}", label(&scope.dir))
    }
}

pub fn review_heading(w: &Worktree, scope: &Scope) -> String {
    let mut text = scope.set.label();
    if !scope.dir.as_os_str().is_empty() {
        text = format!("{}  /  {text}", clean(&scope.dir.to_string_lossy()));
    }
    let base = match scope.set {
        Set::Branch => w.changes.within(scope).next(),
        _ => None,
    };
    if let Some(base) = base.and_then(|c| c.comparison.as_ref()) {
        text.push_str(&format!(" since {}", clean(&base.label)));
    }
    text
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, crumb: Rect) -> Rect {
    let mut end = crumb.width;
    // The menu has every action, so the line keeps what fits.
    let mut control = |name: &str, on, action, least: u16| {
        let width = name.chars().count() as u16 + 2;
        if end < width + least {
            return;
        }
        end -= width;
        layout.button(f, cut(crumb, end, width), name, on, action);
    };
    control("⋯", false, Action::Review(ReviewAction::Menu(index)), 0);
    let view = app.view(index);
    let text = app.current().tabs[index].text_view;
    if view.is_some_and(View::single) {
        control("All", false, Action::Review(ReviewAction::All(index)), 16);
    } else if view.is_some() {
        control(
            "Files",
            false,
            Action::Review(ReviewAction::Outline(index)),
            16,
        );
    }
    if let Page::Review(scope) = &app.current().tabs[index].page
        && let Set::Commit(_) = scope.set
    {
        let action = Action::History(HistoryAction::Commit(index));
        control("Message", false, action, 16);
    }
    if text.hide_space {
        control(
            "Space hidden",
            true,
            Action::Review(ReviewAction::Space(index)),
            4,
        );
    }
    let open = app.book().open().count();
    if open > 0 {
        control(
            &format!("Notes {open}"),
            false,
            Action::Review(ReviewAction::AllNotes),
            20,
        );
    }
    control(
        "Wrap",
        text.wrap,
        Action::Review(ReviewAction::Wrap(index)),
        20,
    );
    if crumb.width >= SPLIT_WIDTH {
        control(
            "Split",
            text.split,
            Action::Review(ReviewAction::Split(index)),
            20,
        );
    }
    if view.is_some_and(|v| v.max_left() > 0) {
        control("›", false, Action::Review(ReviewAction::Pan(index, 8)), 24);
        control("‹", false, Action::Review(ReviewAction::Pan(index, -8)), 24);
    }
    cut(crumb, 0, end)
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, area: Rect) {
    let tab = &app.current().tabs[index];
    let Some(view) = app.view(index) else {
        row(f, area, 0, "  Reading changes…".fg(theme::get().muted));
        return;
    };
    let pane = Pane {
        tab: index,
        scope: match &tab.page {
            Page::Review(scope) => Some(scope),
            _ => None,
        },
        text: tab.text_view,
        book: app.book(),
        focus: app.reading() && app.current().active == Some(index),
    };
    view.draw(f, layout, area, pane);
}

/// The reader brings the text. What it brought before stays until then.
pub fn show(app: &mut App) -> Result<(), String> {
    app.diffs.request();
    Ok(())
}

pub fn scroll(app: &mut App, index: usize, delta: i32) {
    app.look(Some(index), |view| view.scroll(delta));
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

pub fn save_review(scope: &Scope) -> Option<Saved> {
    scope.dir.to_str()?;
    Some(Saved::Review(scope.clone()))
}

pub fn restore_review(scope: &Scope) -> Option<Page> {
    let here = scope.dir.as_os_str().is_empty() || relative(&scope.dir);
    (here && scope.set.valid()).then(|| Page::Review(scope.clone()))
}
