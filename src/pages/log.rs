//! The log of a job. It opens at the failure, with the rest one press away.
use crate::{
    Action, App,
    app::{HandAction, RequestAction},
    forge::requests::{Address, JobLog},
    theme,
    ui::{Layout, cut, inset, paint, row, strip},
};
use ratatui::{Frame, layout::Rect, style::Stylize};
use subline_forge::pull::Job;

fn view<'a>(app: &'a App, address: &Address, id: &str) -> Option<&'a JobLog> {
    let key = (address.clone(), id.to_owned());
    app.forge.requests.logs.get(&key)
}

fn job<'a>(app: &'a App, address: &Address, id: &str) -> Option<&'a Job> {
    let pull = app.forge.requests.pull(address)?;
    pull.jobs.iter().find(|j| j.id == id)
}

pub fn heading(app_name: &Address, id: &str) -> String {
    format!("Log of job {id}  /  {}", app_name.short())
}

/// The numbers of the first line and the one after the last.
fn range(view: &JobLog) -> std::ops::Range<usize> {
    match &view.log {
        Some(log) if view.all => 0..log.lines.len(),
        Some(log) => log.excerpt(),
        None => 0..0,
    }
}

pub fn controls(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    index: usize,
    (address, id): (&Address, &str),
    crumb: Rect,
) -> Rect {
    let crumb = match app.can_hand_log(index) {
        true => {
            let wide = crumb.width >= 48;
            let title = if wide {
                "Hand to an agent…"
            } else {
                "Fix…"
            };
            let width = title.chars().count() as u16 + 2;
            let start = crumb.width.saturating_sub(width);
            let action = Action::Hand(HandAction::Log(index));
            layout.button(f, cut(crumb, start, width), title, false, action);
            cut(crumb, 0, start)
        }
        false => crumb,
    };
    let Some(view) = view(app, address, id) else {
        return crumb;
    };
    let Some(log) = view
        .log
        .as_ref()
        .filter(|l| l.excerpt() != (0..l.lines.len()))
    else {
        return crumb;
    };
    let title = if view.all {
        "Failure only"
    } else {
        "Whole log"
    };
    let title = if log.failure.is_none() && view.all {
        "End only"
    } else {
        title
    };
    let width = title.len() as u16 + 2;
    let start = crumb.width.saturating_sub(width);
    let action = Action::Request(RequestAction::WholeLog(index));
    layout.button(f, cut(crumb, start, width), title, true, action);
    cut(crumb, 0, start)
}

pub fn draw(f: &mut Frame, app: &App, index: usize, (address, id): (&Address, &str), area: Rect) {
    let p = theme::get();
    let area = inset(area, 1, 0);
    let job = job(app, address, id);
    let head = strip(area, 0);
    if let Some(job) = job {
        row(f, head, 0, format!("{} · {}", job.name, job.word).bold());
    }
    let body = Rect::new(
        area.x,
        area.y + 1,
        area.width,
        area.height.saturating_sub(1),
    );
    let blank = JobLog::default();
    let view = view(app, address, id).unwrap_or(&blank);
    if let Some(problem) = &view.problem {
        let lines = crate::ui::ask::wrap(&problem.message(), usize::from(body.width.max(1)));
        for (r, line) in body.rows().zip(lines) {
            row(f, r, 0, line.fg(p.red));
        }
        return;
    }
    let Some(log) = &view.log else {
        let known = app.forge.requests.pull(address).is_some();
        let text = match job {
            Some(job) if !job.has_log() => "The log appears when the job has ended",
            None if known => "This run of the job was replaced by a newer one",
            _ => "Reading the log…",
        };
        row(f, body, 0, text.fg(p.muted));
        return;
    };
    let range = range(view);
    let digits = range.end.to_string().len();
    let top = app.current().tabs[index]
        .top
        .min(range.len().saturating_sub(1));
    let width = usize::from(body.width.saturating_sub(digits as u16 + 1)).max(1);
    let lines = range.clone().skip(top).flat_map(|i| {
        let parts = crate::ui::ask::wrap(&log.lines[i], width);
        let parts = parts.into_iter().enumerate();
        parts.map(move |(n, text)| (i, n == 0, text))
    });
    for (r, (i, first, text)) in body.rows().zip(lines) {
        let bad = Some(i) == log.failure;
        if bad {
            paint(f, r, p.selected);
        }
        if first {
            row(f, r, 0, format!("{:>digits$}", i + 1).fg(p.rule));
        }
        let place = cut(r, digits as u16 + 1, r.width);
        row(f, place, 0, text.fg(if bad { p.red } else { p.text }));
    }
    if log.cut && view.all && top == 0 {
        let note = " The beginning is only in the browser ";
        let width = (note.len() as u16).min(head.width);
        row(f, cut(head, head.width - width, width), 0, note.fg(p.gold));
    }
}

pub fn scroll(app: &mut App, index: usize, (address, id): (&Address, &str), delta: i32) {
    let Some(view) = view(app, address, id) else {
        return;
    };
    let last = range(view).len().saturating_sub(1);
    let tab = &mut app.current_mut().tabs[index];
    let top = tab.top.min(last).saturating_add_signed(delta as isize);
    tab.top = top.min(last);
}
