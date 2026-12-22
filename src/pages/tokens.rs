//! The tokens that conversations took, and what they would cost by the list.
use super::past::{RESTS, narrow};
use crate::{
    Action, App,
    app::PastAction,
    past::{
        query::Sum,
        state::{By, Counted, arrange, total, unpriced},
    },
    sessions::clean,
    theme, tree,
    ui::{Layout, cut, document::beginning, row, strip},
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Span,
};
use unicode_width::UnicodeWidthStr;

pub fn controls(f: &mut Frame, layout: &mut Layout, line: Rect) -> Rect {
    let end = line.width.saturating_sub(8);
    let action = Action::Past(PastAction::Search);
    layout.button(f, cut(line, end, 8), "Search", false, action);
    cut(line, 0, end)
}

/// A count in at most five characters.
pub fn short(n: u64) -> String {
    let scaled = |unit: f64, name: &str| {
        let n = n as f64 / unit;
        let digits = if n < 9.95 { 1 } else { 0 };
        format!("{n:.digits$}{name}")
    };
    match n {
        0..1000 => n.to_string(),
        1000..999_500 => scaled(1e3, "k"),
        999_500..999_500_000 => scaled(1e6, "M"),
        _ => scaled(1e9, "G"),
    }
}

/// The cost of the requests with a price. A plus says that there are others.
pub fn dollars(sum: &Sum) -> String {
    if sum.unpriced == sum.requests {
        return "–".into();
    }
    let more = if sum.unpriced > 0 { "+" } else { "" };
    format!("${:.2}{more}", sum.cost)
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) {
    let p = theme::get();
    let past = &app.past;
    if area.height < 5 {
        return;
    }
    let mut x = 0;
    for by in By::ALL {
        let width = by.name().len() as u16 + 2;
        let action = Action::Past(PastAction::By(by));
        layout.button(
            f,
            cut(strip(area, 0), x, width),
            by.name(),
            by == past.by,
            action,
        );
        x += width + 1;
    }
    narrow(f, layout, &past.narrow, strip(area, 1));
    let counted = match past.counted() {
        None if past.rests() => {
            layout.add(strip(area, 3), Action::Past(PastAction::Tokens));
            return row(f, area, 3, format!("  {RESTS}").fg(p.muted));
        }
        None => return row(f, area, 3, "  Reading…".fg(p.muted)),
        Some(Err(error)) => return row(f, area, 3, format!("  {}", clean(error)).fg(p.red)),
        Some(Ok(counted)) => counted,
    };
    let rows = arrange(&counted.groups, past.by);
    line(f, strip(area, 2), past.by.name(), &heads(), p.muted.into());
    let list = Rect::new(area.x, area.y + 3, area.width, area.height - 5);
    let end = rows.len().saturating_sub(list.height.into());
    let top = past.tokens_top.min(end);
    for (r, (name, sum)) in list.rows().zip(rows.iter().skip(top)) {
        let name = match name.as_str() {
            "" => "Unknown".into(),
            name => clean(name),
        };
        line(f, r, &name, &cells(sum), p.text.into());
    }
    if rows.is_empty() {
        let text = if past.complete {
            "No tokens"
        } else {
            "Nothing yet"
        };
        row(f, list, 0, format!("  {text}").fg(p.muted));
    }
    let bottom = area.height - 2;
    if past.rests() {
        layout.add(strip(area, bottom + 1), Action::Past(PastAction::Tokens));
    }
    let sum = cells(&total(&counted.groups));
    line(
        f,
        strip(area, bottom),
        "Total",
        &sum,
        Style::new().fg(p.mint).bold(),
    );
    let note = note(app, counted, rows.len() > list.height.into());
    let text = beginning(&note, area.width.saturating_sub(2));
    row(f, area, bottom + 1, format!("  {text}").fg(p.muted));
}

type Cells = [String; 5];

fn heads() -> Cells {
    ["Requests", "Input", "Cached", "Output", "Cost"].map(str::to_owned)
}

fn cells(sum: &Sum) -> Cells {
    let t = &sum.tokens;
    [
        short(sum.requests),
        short(t.input + t.write + t.write_long),
        short(t.cached),
        short(t.output),
        dollars(sum),
    ]
}

/// A name and its numbers at the right. A narrow page has the last ones.
fn line(f: &mut Frame, area: Rect, name: &str, cells: &Cells, style: Style) {
    // A day needs ten columns beside the cost.
    let cost = if area.width < 40 { 10 } else { 12 };
    let widths = [10, 8, 8, 8, cost];
    let first = match area.width {
        70.. => 0,
        54.. => 1,
        40.. => 3,
        _ => 4,
    };
    let mut end = area.width.saturating_sub(1);
    for i in (first..5).rev() {
        end = end.saturating_sub(widths[i]);
        let text = format!("{:>1$}", cells[i], usize::from(widths[i]));
        row(f, cut(area, end, widths[i]), 0, Span::styled(text, style));
    }
    let room = end.saturating_sub(3);
    let name = if name.width() > room.into() {
        tree::fit(name, room)
    } else {
        name.to_owned()
    };
    row(f, area, 0, Span::styled(format!("  {name}"), style));
}

fn note(app: &App, counted: &Counted, scrolls: bool) -> String {
    let past = &app.past;
    if let Some(trouble) = &past.trouble {
        return format!("Cannot read the records · {}", clean(trouble));
    }
    if past.rests() {
        return RESTS.into();
    }
    if let Some(percent) = past.progress.percent().filter(|_| past.progress.runs()) {
        return format!("Reading records {percent}%");
    }
    let mut text = clean(&counted.prices);
    let without = unpriced(&counted.groups);
    if !without.is_empty() {
        text += &format!(" · no price for {}", clean(&without.join(", ")));
    }
    if scrolls {
        text = format!("↑↓ more · {text}");
    }
    text
}

pub fn scroll(app: &mut App, delta: i32) {
    let top = &mut app.past.tokens_top;
    *top = top.saturating_add_signed(delta as isize);
    let rows = match app.past.counted() {
        Some(Ok(counted)) => arrange(&counted.groups, app.past.by).len(),
        _ => 0,
    };
    let height = usize::from(app.layout.body.height.saturating_sub(5));
    app.past.tokens_top = app.past.tokens_top.min(rows.saturating_sub(height));
}
