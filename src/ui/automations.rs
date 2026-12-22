//! The page of automations and of the runs of one.
use super::*;
use crate::agents::options::NEVER;
use crate::automation::{
    page::{FILE, OPEN, Page, ROWS, RUN, Row, STOP, SWITCH},
    runs::{Outcome, Run},
    schedule,
};
use crate::keys::automations as keys;
use jiff::Timestamp;
use ratatui::widgets::{Paragraph, Wrap};

fn ink(outcome: Outcome) -> Color {
    let p = theme::get();
    match outcome {
        _ if outcome.failure() => p.red,
        _ if outcome.going() => p.blue,
        Outcome::Succeeded => p.mint,
        Outcome::Missed => p.gold,
        _ => p.muted,
    }
}

fn when(run: &Run, now: Timestamp) -> String {
    let at = run.end.unwrap_or(run.start);
    schedule::brief(schedule::second(at), now)
}

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, page: &Page) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let (width, height) = (a.width.min(96), a.height.min(24));
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(p.rule))
            .bg(p.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    let mut title = vec!["Automations".bold().fg(p.mint)];
    if let Some((name, _)) = &page.past {
        title.push("  /  ".fg(p.rule));
        title.push(name.clone().fg(p.text).bold());
    }
    row(f, r, 0, Line::from(title));
    let roomy = height >= 20;
    let first_row = if roomy { 2 } else { 1 };
    let foot = if roomy { 5 } else { 3 };
    let list = Rect::new(
        r.x,
        r.y + first_row,
        r.width,
        r.height.saturating_sub(first_row + foot),
    );
    let now = Timestamp::now();
    let (count, selected) = match &page.past {
        Some((_, i)) => (page.row().map_or(0, |row| row.runs.len()), *i),
        None => (page.rows.len(), page.selected),
    };
    let longest = page.rows.iter().map(|r| r.name.width() as u16 + 1).max();
    let longest = longest.unwrap_or(0);
    let shown = usize::from(list.height);
    let first = (selected + 1).saturating_sub(shown);
    for i in first..count.min(first + shown) {
        let line = strip(list, (i - first) as u16);
        let chosen = i == selected;
        if chosen {
            paint(f, line, p.selected);
        }
        match &page.past {
            None => automation(f, line, &page.rows[i], longest, chosen, now),
            Some(_) => past(f, line, &page.rows[page.selected].runs[i], chosen, now),
        }
        layout.add(line, Action::Choice(ROWS + i));
    }
    if count == 0 {
        let text = match (&page.past, page.loaded) {
            (_, false) => "Reading…",
            (Some(_), _) if page.row().is_some_and(|r| r.damaged.is_some()) => {
                "The list of its runs cannot be read."
            }
            (Some(_), _) => "No runs yet. n starts one now.",
            _ => {
                "Nothing here yet. slc auto add gives an agent or a program its times. \
                 See slc auto --help."
            }
        };
        let text = Paragraph::new(text.fg(p.muted)).wrap(Wrap { trim: true });
        f.render_widget(text, list);
    }

    let notes = Rect::new(r.x, r.bottom() - foot, r.width, foot - 1);
    let mut lines = notes_of(page);
    // The lines in order of importance. Each gets one row, and the last the
    // rest, because a problem can be long.
    if !roomy {
        lines.truncate(2);
    }
    let rows = foot - 1;
    for (i, line) in lines.iter().take(rows as usize).enumerate() {
        let i = i as u16;
        let last = usize::from(i) + 1 == lines.len();
        let area = Rect::new(
            notes.x,
            notes.y + i,
            notes.width,
            if last { rows - i } else { 1 },
        );
        let text = Paragraph::new(line.clone());
        let text = if last {
            text.wrap(Wrap { trim: true })
        } else {
            text
        };
        f.render_widget(text, area);
    }
    buttons(f, layout, strip(r, r.height - 1), page);
}

/// `longest` is the width of the longest name, with a space after it.
fn automation(f: &mut Frame, line: Rect, item: &Row, longest: u16, chosen: bool, now: Timestamp) {
    let p = theme::get();
    let ink_name = if chosen { p.mint } else { p.text };
    let (dot, ink_dot) = match &item.definition {
        Err(_) => ("!", p.red),
        Ok(d) if d.enabled => ("●", p.mint),
        Ok(_) => ("○", p.muted),
    };
    row(f, cut(line, 1, 1), 0, dot.fg(ink_dot));
    // The last result has its time where there is room, and the schedule gets
    // what the names leave.
    let wide = line.width >= 90;
    let last = if wide { 26 } else { 11 };
    let next = if line.width >= 60 { 13 } else { 12 };
    let room = line.width.saturating_sub(3 + next + last);
    let names = if room >= 30 {
        longest.clamp(8, room - 18)
    } else {
        room
    };
    let times = room - names;
    row(
        f,
        cut(line, 3, names.saturating_sub(1)),
        0,
        item.name.clone().fg(ink_name),
    );
    let d = match &item.definition {
        Ok(d) => d,
        Err(_) => {
            let area = cut(line, 3 + names, line.width);
            row(f, area, 0, "Cannot be read".fg(p.red));
            return;
        }
    };
    let mut x = 3 + names;
    if times > 0 {
        let key = clean(&d.schedule.key());
        row(f, cut(line, x, times - 1), 0, key.fg(p.muted));
        x += times;
    }
    let (text, ink_next) = match d.enabled {
        true => (item.next.clone(), p.text),
        false => ("off".into(), p.muted),
    };
    row(f, cut(line, x, next - 1), 0, text.fg(ink_next));
    x += next;
    if item.damaged.is_some() {
        row(f, cut(line, x, last), 0, "unreadable".fg(p.red));
        return;
    }
    let Some((run, _)) = item.runs.first() else {
        return;
    };
    let mut parts = vec![run.outcome.word().fg(ink(run.outcome))];
    if wide {
        parts.push(format!("  {}", when(run, now)).fg(p.muted));
    }
    row(f, cut(line, x, last), 0, Line::from(parts));
}

fn past(f: &mut Frame, line: Rect, item: &(Run, Option<u64>), chosen: bool, now: Timestamp) {
    let p = theme::get();
    let (run, session) = item;
    let main = if chosen { p.mint } else { p.text };
    row(f, cut(line, 1, 6), 0, format!("{}", run.id).fg(main));
    let at = schedule::brief(schedule::second(run.start), now);
    row(f, cut(line, 7, 12), 0, at.fg(p.text));
    let word = run.outcome.word();
    row(f, cut(line, 20, 11), 0, word.fg(ink(run.outcome)));
    row(f, cut(line, 32, 7), 0, run.took(now).fg(p.muted));
    let more = match session {
        Some(id) => format!("session #{id}"),
        None => clean(&run.note),
    };
    row(f, cut(line, 40, line.width), 0, more.fg(p.muted));
}

/// What there is to say about the chosen row, the most important first.
fn notes_of(page: &Page) -> Vec<Line<'static>> {
    let p = theme::get();
    let mut lines = vec![];
    if let Some(error) = &page.error {
        return vec![error.clone().fg(p.red).into()];
    }
    let Some(item) = page.row() else {
        return lines;
    };
    if let Err(e) = &item.definition {
        return vec![clean(&e.replace('\n', " ")).fg(p.red).into()];
    }
    if let Some(e) = &item.damaged {
        return vec![clean(e).fg(p.red).into()];
    }
    if page.past.is_none() && !page.on {
        let hint = "Timer off. Run slc auto service install.";
        lines.push(hint.fg(p.gold).into());
    }
    if let Some((run, _)) = page.run()
        && (page.past.is_some() || run.outcome.failure())
        && !run.note.is_empty()
    {
        let ink = if run.outcome.failure() {
            p.red
        } else {
            p.muted
        };
        let text = match page.past {
            Some(_) => clean(&run.note),
            None => format!("Run {}: {}", run.id, clean(&run.note)),
        };
        lines.push(text.fg(ink).into());
    }
    match (&page.past, page.run(), &item.definition) {
        (Some(_), Some((run, _)), _) => {
            let folder = run.folder.as_deref().map(clean);
            let resume = run.resume.as_deref().map(clean);
            for text in [resume, folder].into_iter().flatten() {
                lines.push(text.fg(p.muted).into());
            }
        }
        (None, _, Ok(d)) => {
            // The start of a long instruction is enough to know it by.
            let prompt = d.prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut what = clean(&d.summary());
            if !prompt.is_empty() {
                what = format!("{what}: {}", clean(&prompt));
            }
            if item.skips {
                lines.push(NEVER.fg(p.red).into());
            }
            lines.push(what.fg(p.text).into());
            let mut place = clean(&d.folder.to_string_lossy());
            if d.fresh {
                place += " · a new worktree for each run";
            }
            lines.push(place.fg(p.muted).into());
        }
        _ => {}
    }
    lines
}

fn buttons(f: &mut Frame, layout: &mut Layout, bar: Rect, page: &Page) {
    layout.shortcut(f, cut(bar, 0, 9), "Esc", "Back", false, Action::Cancel);
    let Some(item) = page.row() else { return };
    let mut right = bar.width;
    let mut button = |key: &str, title: &str, main, action| {
        let size = (key.width() + title.width()) as u16 + 4;
        // In a small window the last ones only have their key.
        if right < size + 1 + 9 {
            right = 0;
            return;
        }
        right -= size + 1;
        layout.shortcut(f, cut(bar, right + 1, size), key, title, main, action);
    };
    let session = page.open().is_some();
    let stop = page.stoppable().is_some();
    if page.past.is_some() {
        if page.run().is_some() {
            button("Enter", "Log", true, Action::Submit);
        }
        if session {
            button(&keys::OPEN.key(), "Open", false, Action::Choice(OPEN));
        }
        if stop {
            button(&keys::STOP.key(), "Stop", false, Action::Choice(STOP));
        }
        button(&keys::RUN.key(), "Run", false, Action::Choice(RUN));
        return;
    }
    button("Enter", "Runs", true, Action::Submit);
    if let Ok(d) = &item.definition {
        let title = if d.enabled { "Off" } else { "On" };
        button(&keys::SWITCH.key(), title, false, Action::Choice(SWITCH));
        button(&keys::RUN.key(), "Run", false, Action::Choice(RUN));
    }
    if session {
        button(&keys::OPEN.key(), "Open", false, Action::Choice(OPEN));
    } else if stop {
        button(&keys::STOP.key(), "Stop", false, Action::Choice(STOP));
    }
    button(&keys::FILE.key(), "File", false, Action::Choice(FILE));
}
