//! Words to look for in all conversations of this machine and what has them.
use crate::{
    Action, App,
    app::PastAction,
    past::{
        WORDS,
        query::{Conversation, Found, Hit, day},
        scan::Who,
        state::{LIMIT, Narrow, Part},
    },
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, document::beginning, paint, row, strip},
};
use ratatui::{Frame, layout::Rect, style::Stylize, text::Line};
use unicode_width::UnicodeWidthStr;

pub fn controls(f: &mut Frame, layout: &mut Layout, line: Rect) -> Rect {
    let end = line.width.saturating_sub(8);
    let action = Action::Past(PastAction::Tokens);
    layout.button(f, cut(line, end, 8), "Tokens", false, action);
    cut(line, 0, end)
}

/// For a page that reads no records until the user does something there.
pub const RESTS: &str = "Click here or press a key to read what is new";

/// The buttons that narrow both pages. Each click goes to the next choice.
pub fn narrow(f: &mut Frame, layout: &mut Layout, narrow: &Narrow, line: Rect) {
    let project = if narrow.here {
        "This project"
    } else {
        "All projects"
    };
    let agent = narrow.agent.map_or("All agents", |a| a.name());
    let mut x = 0;
    for (label, on, part) in [
        (project, narrow.here, Part::Project),
        (agent, narrow.agent.is_some(), Part::Agent),
        (
            narrow.span.name(),
            narrow.span != Default::default(),
            Part::Time,
        ),
    ] {
        let width = label.width() as u16 + 2;
        let action = Action::Past(PastAction::Change(part));
        layout.button(f, cut(line, x, width), label, on, action);
        x += width + 1;
    }
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, area: Rect) {
    let p = theme::get();
    let past = &app.past;
    if area.height < 4 {
        return;
    }
    if !app.preferences.on(&WORDS) {
        let text = "  Searching conversations is off, and there is no index of them.";
        row(f, area, 1, text.fg(p.muted));
        layout.button(
            f,
            cut(strip(area, 3), 2, 16),
            "Open Settings",
            true,
            Action::Settings,
        );
        return;
    }
    let active = app.current().active == Some(index) && !app.focus_right;
    let typing = active && !app.overlay.is_open();
    let first = strip(area, 0);
    let focused = typing && !past.in_list;
    paint(f, first, if focused { p.selected } else { p.rule });
    row(
        f,
        first,
        0,
        " ⌕ ".fg(if focused { p.mint } else { p.muted }),
    );
    let input = cut(first, 3, first.width);
    if past.query.is_empty() {
        let hint = "Words of you or an agent, \"in quotes\" as a phrase";
        row(f, cut(input, 1, input.width), 0, hint.fg(p.muted));
    }
    past.query.draw(f, input, focused, p.text);
    layout.add(first, Action::Past(PastAction::Field));
    narrow(f, layout, &past.narrow, strip(area, 1));
    row(f, cut(area, 1, area.width), 2, status(app));
    if past.rests() {
        layout.add(strip(area, 2), Action::Past(PastAction::Field));
    }
    let Some(Ok(found)) = past.found() else {
        return;
    };
    let list = Rect::new(area.x, area.y + 3, area.width, area.height - 3);
    // Two rows for each: which conversation, and its words.
    let count = past.count();
    let height = usize::from(list.height / 2).max(1);
    let top = past.view.layout(count, height, past.index);
    for (n, i) in (top..count).take(height).enumerate() {
        let y = list.y + n as u16 * 2;
        let r = Rect::new(list.x, y, list.width, 2.min(list.bottom() - y));
        let selected = i == past.index;
        if selected {
            let focused = typing && past.in_list;
            paint(f, r, if focused { p.selected } else { p.rule });
        }
        match found.hits.get(i) {
            Some(hit) => {
                let of = &found.conversations[hit.conversation];
                about(f, r, of, hit.time);
                words(f, r, hit);
            }
            None => {
                let of = &found.conversations[i];
                about(f, r, of, of.updated);
                let title = clean(of.title.as_deref().unwrap_or_default());
                let title = beginning(&title, r.width.saturating_sub(4));
                row(f, r, 1, format!("    {title}").fg(p.text));
            }
        }
        layout.add(r, Action::Past(PastAction::Row(i)));
    }
}

fn status(app: &App) -> Line<'static> {
    let p = theme::get();
    let past = &app.past;
    let progress = match past.progress.percent() {
        Some(percent) if past.progress.runs() => format!("Reading records {percent}% · "),
        _ => String::new(),
    };
    let text = match past.found() {
        _ if past.trouble.is_some() => {
            let trouble = past.trouble.as_deref().unwrap_or_default();
            return Line::from(format!("Cannot index · {}", clean(trouble)).fg(p.red));
        }
        Some(Err(error)) => return Line::from(clean(error).fg(p.red)),
        _ if past.rests() => RESTS.into(),
        None => "Reading…".into(),
        Some(Ok(_)) if !past.answers() => "Searching…".into(),
        Some(Ok(found)) => counted(found, past.query.trim().is_empty(), past.complete),
    };
    let line = Line::from(format!("{progress}{text}"));
    if progress.is_empty() {
        line.fg(p.muted)
    } else {
        line.fg(p.gold)
    }
}

fn counted(found: &Found, recent: bool, complete: bool) -> String {
    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    let mut text = match (found.total, recent) {
        (0, _) if !complete => "Nothing yet".into(),
        (0, true) => "No conversations".into(),
        (0, false) => "No matches".into(),
        (n, true) => plural(n, "conversation"),
        (n, false) => plural(n, "message"),
    };
    if found.total > LIMIT {
        text += &format!(", the newest {LIMIT} are listed");
    }
    if found.left_out > 0 {
        text += &format!(" · {} older not searched", found.left_out);
    }
    text
}

fn about(f: &mut Frame, area: Rect, of: &Conversation, time: u64) {
    let p = theme::get();
    let (day, agent) = (day(time), of.kind.name());
    let used = 2 + day.len() + 2 + agent.width() + 2;
    let room = area.width.saturating_sub(used as u16 + 1);
    let project = clean(of.project.rsplit('/').next().unwrap_or_default());
    row(
        f,
        area,
        0,
        Line::from(vec![
            format!("  {day}  ").fg(p.muted),
            agent.fg(p.blue).bold(),
            "  ".into(),
            tree::fit(&project, room).fg(p.muted),
        ]),
    );
}

fn words(f: &mut Frame, area: Rect, hit: &Hit) {
    let p = theme::get();
    let who = match hit.who {
        Who::User => "You ".fg(p.mint),
        Who::Agent => "    ".fg(p.muted),
    };
    // The match has to be on screen, however little stands before it.
    let before = clean(&hit.before);
    let room = usize::from(area.width / 3);
    let mut from = before.len();
    for (at, _) in before.char_indices().rev() {
        if before[at..].width() > room {
            break;
        }
        from = at;
    }
    let cut = if from > 0 { "…" } else { "" };
    let before = format!("{cut}{}", &before[from..]);
    row(
        f,
        area,
        1,
        Line::from(vec![
            "    ".into(),
            who,
            before.fg(p.text),
            clean(&hit.matched).fg(p.gold).bold(),
            clean(&hit.after).fg(p.text),
        ]),
    );
}

pub fn scroll(app: &mut App, delta: i32) {
    app.past.view.scroll(delta);
}
