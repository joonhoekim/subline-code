//! The message of a commit above the files it would record or the output of
//! its hooks.
use super::Saved;
use crate::app::command;
use crate::{
    Action, App, Worktree,
    app::{
        CommitAction, HandAction,
        commit::{Desk, Report, root},
        staging::files,
    },
    changes::commit::{Snapshot, State},
    instructions::draft::Drafting,
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, label, paint, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Paragraph, Wrap},
};
use std::path::{Component, Path};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub fn title(dir: &Path) -> String {
    if dir.as_os_str().is_empty() {
        "✎ Commit".into()
    } else {
        format!("✎ {}", label(dir))
    }
}

pub fn heading(w: &Worktree, dir: &Path) -> String {
    format!("Commit  /  {}", label(&root(w, dir)))
}

pub fn save(dir: &Path) -> Option<Saved> {
    dir.to_str().map(|dir| Saved::Commit(dir.into()))
}

pub fn restore(w: &Worktree, dir: &Path) -> Option<super::Page> {
    let mut parts = dir.components();
    let fits = match (parts.next(), parts.next()) {
        (None, _) => w.tree.git,
        (Some(Component::Normal(_)), None) => !w.tree.git,
        _ => false,
    };
    fits.then(|| super::Page::Commit(dir.to_owned()))
}

pub fn scroll(app: &App, dir: &Path, delta: i32) {
    if let Some(desk) = app.commits.desk(&root(app.current(), dir)) {
        desk.scroll(delta);
    }
}

fn situation(shown: &Snapshot) -> (String, Color) {
    let p = theme::get();
    let place = match (&shown.branch, &shown.last) {
        (Some(branch), _) => clean(branch),
        (None, Some(last)) => format!("No branch, at {}", last.short),
        (None, None) => "No branch".into(),
    };
    let what = match shown.state {
        State::Clean => None,
        State::Merge => Some("merging"),
        State::CherryPick => Some("cherry-picking"),
        State::Revert => Some("reverting"),
        State::RebaseEdit | State::Rebase => Some("rebasing"),
    };
    let staged = if shown.conflicts > 0 {
        format!("{} in conflict", files(shown.conflicts))
    } else {
        format!("{} staged", files(shown.staged.len()))
    };
    let special = what.is_some() || shown.branch.is_none();
    let ink = if special { p.gold } else { p.text };
    let what = what.map(|w| format!(" · {w}")).unwrap_or_default();
    (format!("{place}{what} · {staged}"), ink)
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, dir: &Path, a: Rect) {
    let p = theme::get();
    let Some(desk) = app.commits.desk(&root(app.current(), dir)) else {
        return;
    };
    desk.area.set(Rect::default());
    if a.height < 3 {
        return;
    }
    let act = |action: fn(usize) -> CommitAction| Action::Commit(action(index));
    let busy = desk.run.is_some();
    let typing = app.is_writing() && app.current().active == Some(index);

    // The first line of the message is what most lists show, often cut at 72.
    let subject = desk.text().borrow().lines()[0].graphemes(true).count();
    let ink = match subject {
        0..=50 => p.muted,
        51..=72 => p.gold,
        _ => p.red,
    };
    let counter = format!("{subject}/72");
    let (text, tone) = match &desk.shown {
        None => ("Reading the repository…".into(), p.muted),
        Some(Err(error)) => (clean(error), p.red),
        Some(Ok(shown)) => situation(shown),
    };
    let room = a.width.saturating_sub(counter.len() as u16 + 1);
    row(f, a, 0, tree::fit(&text, room).fg(tone));
    row(f, a, 0, Line::from(counter.fg(ink)).right_aligned());

    let space = a.height - 2;
    let height = if a.height <= 8 {
        // What a commit says is more important here than its message.
        let drafts = desk.drafting.says().is_some();
        let says = busy || drafts || desk.report.is_some() || desk.amend.is_some();
        let below = if says { 4 } else { 2 };
        space.saturating_sub(below).max(1)
    } else if busy || !desk.output.is_empty() {
        4
    } else {
        (space / 2).clamp(4, 12)
    };
    let field = Rect::new(a.x, a.y + 1, a.width, height);
    paint(f, field, if typing { p.rule } else { p.side });
    let area = Rect::new(field.x + 1, field.y, field.width.saturating_sub(2), height);
    message(f, desk, area, typing);
    layout.add(field, act(CommitAction::Write));

    let bar = strip(a, 1 + height);
    let hand = |action: fn(usize) -> HandAction| Action::Hand(action(index));
    let mut x = 0;
    let mut button = |f: &mut Frame, key: &str, title: &str, on: bool, action| {
        let key = if app.show_keys() && a.width >= 50 {
            key
        } else {
            ""
        };
        let keys = if key.is_empty() { 0 } else { key.width() + 3 };
        let width = (title.width() + 2 + keys) as u16;
        if x + width <= bar.width {
            layout.shortcut(f, cut(bar, x, width), key, title, on, action);
            x += width + 1;
        }
    };
    let failed = matches!(desk.report, Some(Report::Failed(_)));
    if busy {
        button(
            f,
            &command::commit::END.key(),
            "Cancel commit",
            true,
            act(CommitAction::Stop),
        );
    } else {
        let ready = desk.obstacle().is_none();
        let title = if desk.amend.is_some() {
            "Amend commit"
        } else {
            "Commit"
        };
        let key = command::commit::COMMIT.key();
        button(f, &key, title, ready, act(CommitAction::Commit));
        let amends = desk.amend.is_some();
        let title = if amends { "[x] Amend" } else { "[ ] Amend" };
        button(f, "", title, amends, act(CommitAction::Amend));
        if failed && !desk.output.is_empty() {
            let title = if a.width >= 50 { "Copy output" } else { "Copy" };
            button(f, "", title, false, act(CommitAction::Copy));
        }
        if desk.report.is_some() {
            button(f, "", "Dismiss", false, act(CommitAction::Dismiss));
        }
        if failed {
            if desk.refused().is_some() && app.hands.takes_work() {
                let wide = a.width >= 60;
                let title = if wide {
                    "Hand to an agent…"
                } else {
                    "Fix…"
                };
                button(f, "", title, false, hand(HandAction::Commit));
            }
        } else if desk.drafts() && app.hands.drafts() {
            let title = match desk.placed() {
                true => "Undo draft",
                false => desk.drafting.button(),
            };
            button(f, "", title, false, hand(HandAction::DraftMessage));
        }
    }

    let mut rest = Rect::new(a.x, bar.y + 1, a.width, a.height - height - 2);
    let mut say = |f: &mut Frame, text: &str, ink: Color| {
        let text = Paragraph::new(text.fg(ink)).wrap(Wrap { trim: true });
        // Leave a row for the list where there is more than one.
        // A question whom to give the code has to be there in full.
        let asks = matches!(desk.drafting, Drafting::Told { .. });
        let most = if rest.height > 1 && !asks {
            rest.height - 1
        } else {
            rest.height
        };
        let height = (text.line_count(rest.width) as u16)
            .min(most)
            .min(rest.height);
        f.render_widget(text, Rect { height, ..rest });
        rest.y += height;
        rest.height -= height;
    };
    let shown = desk.snapshot();
    if let Some(run) = &desk.run {
        let text = if run.stopping() {
            "Stopping…"
        } else {
            "Committing…"
        };
        say(f, text, p.blue);
        if shown.is_some_and(|s| s.signs.is_some()) && !run.stopping() {
            let text = "Signing may open a window for a passphrase. If none appears, cancel and unlock the key in a shell.";
            say(f, text, p.muted);
        }
    } else if let Some((text, good)) = desk.drafting.says() {
        let ink = match good {
            Some(true) => p.mint,
            Some(false) => p.red,
            None => p.gold,
        };
        say(f, &text, ink);
    } else if let Some(report) = &desk.report {
        match report {
            Report::Done { text, note } => {
                say(f, &format!("✓ Committed {text}"), p.mint);
                if let Some(note) = note {
                    say(f, note, p.gold);
                }
            }
            Report::Changed(text) => say(f, text, p.gold),
            Report::Failed(text) => say(f, text, p.red),
        }
    } else if desk.amend.is_some()
        && let Some(last) = shown.and_then(|s| s.last.as_ref())
    {
        match &last.published {
            Some(name) => {
                let name = clean(name);
                let text = format!(
                    "{} is already on {name}. Amending replaces it here only.",
                    last.short
                );
                say(f, &text, p.gold);
            }
            None => say(f, &format!("Replaces {}", last.short), p.muted),
        }
    } else if shown.is_some_and(|s| s.branch.is_none() && s.state == State::Clean) {
        say(f, "The commit will belong to no branch.", p.gold);
    }
    lower(f, desk, rest);
}

/// The message, wrapped, with the terminal's cursor while it is edited.
fn message(f: &mut Frame, desk: &Desk, area: Rect, typing: bool) {
    let p = theme::get();
    let mut text = desk.text().borrow_mut();
    text.set_style(Style::new().fg(p.text));
    text.set_selection_style(Style::new().bg(p.selected));
    f.render_widget(&*text, area);
    if text.is_empty() {
        row(f, area, 0, "Message".fg(p.muted));
    }
    desk.area.set(area);
    if typing && desk.run.is_none() {
        let (y, x) = text.scroll_offset();
        let at = text.screen_cursor();
        let column = (at.col as u16)
            .saturating_sub(x)
            .min(area.width.saturating_sub(1));
        let line = (at.row as u16).saturating_sub(y);
        if line < area.height {
            f.set_cursor_position((area.x + column, area.y + line));
        }
    }
}

fn lower(f: &mut Frame, desk: &Desk, area: Rect) {
    let p = theme::get();
    let height = usize::from(area.height);
    let output = &desk.output;
    let staged = desk.snapshot().map_or(&[][..], |s| &s.staged);
    // A long line of a hook continues below, so that all of it can be read.
    let wrapped: Vec<&str> = if output.is_empty() {
        vec![]
    } else {
        let width = usize::from(area.width).max(1);
        output.iter().flat_map(|line| pieces(line, width)).collect()
    };
    let count = if output.is_empty() {
        staged.len()
    } else {
        wrapped.len()
    };
    desk.last.set(count.saturating_sub(height));
    let top = desk.top.get().min(desk.last.get());
    for (i, line) in area.rows().enumerate() {
        let n = top + i;
        if !output.is_empty() {
            if let Some(text) = wrapped.get(n) {
                row(f, line, 0, (*text).fg(p.text));
            }
        } else if let Some(file) = staged.get(n) {
            let ink = match file.status.as_str() {
                "A" => p.mint,
                "D" => p.red,
                _ => p.gold,
            };
            let name = clean(&file.path.to_string_lossy());
            let name = tree::fit(&name, line.width.saturating_sub(2));
            let parts = vec![format!("{} ", file.status).fg(ink), name.fg(p.text)];
            row(f, line, 0, Line::from(parts));
        }
    }
}

fn pieces(line: &str, width: usize) -> Vec<&str> {
    let (mut from, mut used, mut parts) = (0, 0, vec![]);
    for (i, g) in line.grapheme_indices(true) {
        if used + g.width() > width && i > from {
            parts.push(&line[from..i]);
            (from, used) = (i, 0);
        }
        used += g.width();
    }
    parts.push(&line[from..]);
    parts
}
