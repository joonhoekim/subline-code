//! A read-only view of a text file.
use super::{Page, Saved, saved::relative};
use crate::{
    Action, App, Worktree,
    app::{BlameAction, FileAction, ReviewAction, SelectionAction, command},
    files::Preview,
    find::{Control, Text},
    live,
    notes::Side,
    panes::Passive,
    sessions::clean,
    theme,
    ui::{Layout, cut, label, row},
    workspace::Tab,
};
use ratatui::{Frame, layout::Rect, style::Stylize};
use std::path::Path;
use unicode_width::UnicodeWidthStr;

pub fn title(path: &Path) -> String {
    label(path)
}

pub fn heading(w: &Worktree, path: &Path) -> String {
    clean(
        &path
            .strip_prefix(&w.tree.root)
            .unwrap_or(path)
            .to_string_lossy(),
    )
}

pub fn text(app: &App, index: usize) -> Option<&dyn Text> {
    app.file_preview(index).map(|file| file as &dyn Text)
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, area: Rect) {
    let area = app.draw_find(f, layout, index, area);
    if let Some(file) = app.file_preview(index) {
        // A picture would be drawn over a dialog.
        let pictures = !app.overlay.is_open() && live::supports_web();
        let root = pictures.then(|| app.current().files.root());
        if let Some(picture) = file.picture() {
            let shown = app.pictures.shown(&file.source());
            return picture.draw(f, area, crate::pictures::cell(), shown);
        }
        for (at, link) in file.draw_marked(f, area, app.find_marks(index), root) {
            layout.add(at, Action::Files(FileAction::Link(index, link)));
        }
        draw_notes(f, layout, app, file);
    } else {
        app.current().files.draw_file(f, area)
    }
}

/// Mark the first visible line of every open note beside the text. A click
/// opens the note.
fn draw_notes(f: &mut Frame, layout: &mut Layout, app: &App, file: &Preview) {
    let path = file.path().strip_prefix(&app.current().tree.root);
    let notes = app.book().open().filter(|note| {
        note.side == Side::New && !note.outdated && path.as_ref() == Ok(&note.path.as_path())
    });
    let mut notes = notes.peekable();
    if notes.peek().is_none() {
        return;
    }
    let shown = file.rows_on_screen();
    for note in notes {
        let first = (note.line as usize).saturating_sub(1);
        let last = first + note.code.len().max(1) - 1;
        let row = shown.iter().find(|r| r.first <= last && r.last >= first);
        // In the reading view the mark stands in the margin.
        let margin = u16::from(file.is_reading());
        let Some(at) = row.filter(|r| r.row.x >= margin).map(|r| Rect {
            x: r.row.x - margin,
            width: 1,
            ..r.row
        }) else {
            continue;
        };
        f.render_widget("●".fg(theme::get().gold), at);
        layout.add(at, Action::Review(ReviewAction::Edit(note.id)));
    }
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, crumb: Rect) -> Rect {
    let compact = crumb.width < 32;
    let mut end = crumb.width;
    let mut control = |width: u16, label: &str, selected, action| {
        // Every button has a key, so a narrow pane can leave some out.
        if end < width {
            return;
        }
        end -= width;
        let key = if app.show_keys() && label == "Edit" && !compact {
            command::files::EDIT.key()
        } else {
            String::new()
        };
        layout.shortcut(f, cut(crumb, end, width), &key, label, selected, action);
    };
    if app.file_preview(index).is_some_and(Preview::has_selection) {
        use SelectionAction::{Copy, Send};
        control(7, "Send…", true, Action::Selection(Send(index)));
        control(6, "Copy", false, Action::Selection(Copy(index)));
    }
    let picture = app
        .file_preview(index)
        .is_some_and(|f| f.picture().is_some());
    if picture {
        // There is no text to edit.
    } else if compact || !app.show_keys() {
        control(5, "Edit", true, Action::Files(FileAction::Edit(index)));
    } else {
        let key = command::files::EDIT.key().width() as u16;
        control(
            if key == 0 { 6 } else { 7 + key },
            "Edit",
            true,
            Action::Files(FileAction::Edit(index)),
        );
    }
    if !compact && !picture {
        let note = Action::Review(ReviewAction::Note(index));
        control(6, "Note", false, note);
    }
    if let Some(file) = app.file_preview(index)
        && let Some(picture) = file.picture()
    {
        let percent = format!("{}%", picture.percent());
        let fit = Action::Files(FileAction::Fit(index));
        control(3, "+", false, Action::Files(FileAction::Zoom(index, true)));
        control(6, &percent, picture.is_fitted(), fit);
        control(3, "−", false, Action::Files(FileAction::Zoom(index, false)));
        return cut(crumb, 0, end);
    }
    if let Some(file) = app.file_preview(index) {
        let (width, label) = if compact { (3, "⌕") } else { (6, "Find") };
        let show = Action::Files(FileAction::Find(Control::Show(index)));
        control(width, label, false, show);
        if file.is_markdown() {
            let on = file.is_reading();
            let label = if on && !compact { "✓ Read" } else { "Read" };
            let read = Action::Files(FileAction::Read(index));
            control(if compact { 5 } else { 8 }, label, on, read);
        }
        if file.is_table() {
            let on = file.shows_table();
            let label = if on && !compact { "✓ Table" } else { "Table" };
            let table = Action::Files(FileAction::Read(index));
            control(if compact { 6 } else { 9 }, label, on, table);
        }
        if file.shows_table() {
            if file.table_columns() > 1 {
                control(3, "›", false, Action::Files(FileAction::Pan(index, 1)));
                control(3, "‹", false, Action::Files(FileAction::Pan(index, -1)));
            }
            if let Some(status) = file.table_status().filter(|_| crumb.width >= 64) {
                let width = status.chars().count() as u16;
                end = end.saturating_sub(width + 2);
                row(f, cut(crumb, end, width), 0, status.fg(theme::get().muted));
            }
            return cut(crumb, 0, end);
        }
        if file.is_reading() {
            return cut(crumb, 0, end);
        }
        let wrap = file.view().wrap;
        control(
            if compact { 5 } else { 8 },
            if wrap && !compact { "✓ Wrap" } else { "Wrap" },
            wrap,
            Action::Files(FileAction::Wrap(index)),
        );
        if file.max_left() > 0 {
            let width = if compact { 2 } else { 3 };
            control(width, "›", false, Action::Files(FileAction::Pan(index, 8)));
            control(width, "‹", false, Action::Files(FileAction::Pan(index, -8)));
            if file.view().left > 0 && crumb.width >= 48 {
                let position = format!("Col {}", file.view().left + 1);
                end = end.saturating_sub(position.len() as u16 + 1);
                row(
                    f,
                    cut(crumb, end, position.len() as u16),
                    0,
                    position.fg(theme::get().mint),
                );
            }
        }
    }
    // Last, so that a narrow pane keeps the controls of the text.
    let lines = app.file_preview(index);
    if end >= 32 && lines.is_none_or(Preview::has_lines) {
        end -= 7;
        let blame = Action::Blame(BlameAction::Tab(index));
        layout.button(f, cut(crumb, end, 7), "Blame", false, blame);
    }
    cut(crumb, 0, end)
}

pub fn show(app: &mut App, index: usize, path: &Path) -> Result<(), String> {
    let follow = app.preferences.on(&crate::app::explorer::FOLLOW);
    let w = app.current_mut();
    if follow {
        w.files.reveal(path, false);
    }
    let tab = &mut w.tabs[index];
    w.files.show(Some(path), tab.top)?;
    if let Some(preview) = w.files.preview() {
        preview.set_view(tab.text_view);
        if let Some(place) = tab.goal.take() {
            preview.go(place);
        }
    }
    Ok(())
}

pub fn beside(path: &Path, tab: &Tab) -> Result<Passive, String> {
    let file = Preview::load(path, tab.top)?;
    file.set_view(tab.text_view);
    if let Some(place) = tab.goal {
        file.go(place);
    }
    Ok(Passive::File(Box::new(file)))
}

pub fn scroll(app: &mut App, index: usize, delta: i32) {
    if app.current().active == Some(index) {
        return app.current_mut().files.scroll(delta);
    }
    let tab = &mut app.trees[app.selected].tabs[index];
    if let Some(Passive::File(file)) = app.passive.get(&index) {
        file.scroll(delta);
        tab.goal = None;
        tab.top = file.top();
        tab.text_view = file.view();
    }
}

pub fn save(w: &Worktree, path: &Path) -> Option<Saved> {
    let path = path.strip_prefix(&w.tree.root).ok()?.to_str()?;
    Some(Saved::File(path.into()))
}

pub fn restore(w: &Worktree, path: &Path) -> Option<Page> {
    let file = w.tree.root.join(path);
    let here = relative(path) && file.canonicalize().ok()? == file && file.is_file();
    here.then_some(Page::File(file))
}
