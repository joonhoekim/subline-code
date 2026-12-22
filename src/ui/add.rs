//! The form for a new or existing worktree.
use super::{projects::tail, *};
use crate::{
    add::{Field, Form},
    agents::options::NEVER,
};

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, form: &Form) {
    let a = f.area();
    layout.targets.clear();
    let palette = theme::get();
    let request = &form.request;
    let w = a.width.min(70);
    // The smallest window has room for the rows but not for a border.
    let h = if a.height >= 21 { 21 } else { a.height.min(12) };
    let framed = h >= 12;
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(ClearOverlay, r);
    paint(f, r, palette.side);
    if framed {
        f.render_widget(
            Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::new().fg(palette.rule))
                .bg(palette.side),
            r,
        );
    }
    let inner = inset(r, if w < 52 { 2 } else { 3 }, u16::from(framed));
    let gap = if h == 21 { 2 } else { 1 };
    row(
        f,
        inner,
        0,
        Line::from(vec![
            "Add worktree".bold().fg(palette.mint),
            "   /   ".fg(palette.rule),
            label(&request.source.project).fg(palette.text).bold(),
        ]),
    );
    let toggle = strip(inner, gap);
    layout.button(
        f,
        cut(toggle, 0, 14),
        "New branch",
        !request.existing,
        Action::Existing(false),
    );
    layout.button(
        f,
        cut(toggle, 14, 18),
        "Existing branch",
        request.existing,
        Action::Existing(true),
    );
    row(
        f,
        toggle,
        0,
        Line::from(keycap(&crate::keys::new_worktree::EXISTING.key())).right_aligned(),
    );
    let path = if request.branch.is_empty() {
        "Suggested from the branch".into()
    } else {
        form.settings
            .as_ref()
            .map_or_else(String::new, |s| clean(&request.target(s).to_string_lossy()))
    };
    let base = match form.settings.as_ref().and_then(|s| s.base()) {
        Some(base) => clean(base),
        None => format!("HEAD · {}", clean(&request.source.branch)),
    };
    for (i, (field, title, value, hint)) in [
        (
            Field::Branch,
            "Branch",
            &request.branch,
            if request.existing {
                "Local branch name"
            } else {
                "feature/search, #12 or an issue's address"
            },
        ),
        (Field::Base, "From", &request.base, base.as_str()),
        (Field::Path, "Folder", &request.path, path.as_str()),
        (Field::Agent, "Agent", &form.prompt, ""),
        (
            Field::Prompt,
            "Task",
            &form.prompt,
            "First instruction, optional",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = strip(inner, (i as u16 + 2) * gap);
        if request.existing && field == Field::Base {
            row(f, r, 0, "Uses the local branch tip".fg(palette.muted));
            continue;
        }
        if form.agent.is_none() && field == Field::Prompt {
            row(
                f,
                r,
                0,
                "Choose an agent to give it a task".fg(palette.muted),
            );
            continue;
        }
        if let Some(brief) = form.brief.as_ref().filter(|_| field == Field::Prompt) {
            row(f, r, 0, title.fg(palette.muted));
            let first = clean(brief.lines().next().unwrap_or_default());
            let place = cut(r, 10, r.width.saturating_sub(10));
            let line = super::document::beginning(&first, place.width);
            row(f, place, 0, line.fg(palette.text));
            continue;
        }
        let focus = form.field == field && !form.busy();
        row(
            f,
            r,
            0,
            title.fg(if focus { palette.mint } else { palette.muted }),
        );
        let box_area = cut(r, 9, r.width - 9);
        if field == Field::Agent {
            layout.add(r, Action::Input(field));
            agent(f, layout, form, box_area, focus);
            continue;
        }
        paint(f, box_area, if focus { palette.rule } else { palette.base });
        let slot = inset(box_area, 1, 0);
        if value.is_empty() {
            let limit = slot.width;
            let hint = if field == Field::Path && hint.width() > usize::from(limit) {
                format!("…{}", tail(hint, limit - 1))
            } else {
                hint.to_owned()
            };
            row(f, slot, 0, hint.fg(palette.muted));
        }
        value.draw(f, slot, focus, palette.text);
        layout.add(r, Action::Input(field));
    }
    let message = Rect::new(
        inner.x,
        inner.y + 7 * gap,
        inner.width,
        if gap == 2 { 4 } else { 2 },
    );
    let hint: Line = if let Some(err) = &form.error {
        err.clone().fg(palette.red).into()
    } else if form.busy() {
        layout
            .indicators
            .progress(message, &form.status, palette.blue)
    } else if let Some(problem) = form.settings.as_ref().and_then(|s| s.problems.first()) {
        clean(&problem.short()).fg(palette.gold).into()
    } else if request.existing && request.path.is_empty() {
        "Already checked out? Open its worktree."
            .to_owned()
            .fg(palette.muted)
            .into()
    } else {
        "Leave Folder blank for the suggested path."
            .to_owned()
            .fg(palette.muted)
            .into()
    };
    f.render_widget(
        ratatui::widgets::Paragraph::new(hint).wrap(ratatui::widgets::Wrap { trim: false }),
        message,
    );
    let footer = strip(inner, inner.height - 1);
    if !form.busy() {
        if footer.width > 50 {
            row(
                f,
                footer,
                0,
                Line::from(vec![keycap("Tab"), "  Next field".fg(palette.muted)]),
            )
        }
        layout.shortcut(
            f,
            cut(footer, footer.width - 30, 13),
            "Esc",
            "Cancel",
            false,
            Action::Cancel,
        );
        layout.shortcut(
            f,
            cut(footer, footer.width - 16, 16),
            "Enter",
            if request.existing { "Open" } else { "Create" },
            true,
            Action::Submit,
        );
    } else if form.copying() {
        let area = cut(footer, footer.width - 20, 20);
        layout.shortcut(f, area, "Esc", "Stop copying", false, Action::Cancel);
    }
}

fn agent(f: &mut Frame, layout: &mut Layout, form: &Form, area: Rect, focus: bool) {
    let palette = theme::get();
    paint(f, area, if focus { palette.rule } else { palette.base });
    let name = match form.agent {
        Some(i) => form.agents[i].name.as_str(),
        None if form.settings.is_some() && form.agents.is_empty() => {
            row(
                f,
                inset(area, 1, 0),
                0,
                "None found on PATH".fg(palette.muted),
            );
            return;
        }
        None => "None",
    };
    if form.busy() {
        row(f, inset(area, 1, 0), 0, name.fg(palette.text));
        return;
    }
    layout.button(f, cut(area, 0, 3), "‹", false, Action::Choice(0));
    row(
        f,
        cut(area, 4, 12),
        0,
        Line::from(name.fg(palette.text)).centered(),
    );
    layout.button(f, cut(area, 17, 3), "›", false, Action::Choice(1));
    let chosen = form.agent.map(|i| &form.agents[i]);
    let skips = chosen.zip(form.settings.as_ref());
    let asks = form.request.asks;
    if !asks && skips.is_some_and(|(a, s)| s.agent(&a.id).skips(a)) {
        let rest = cut(area, 21, area.width.saturating_sub(21));
        row(
            f,
            rest,
            0,
            crate::tree::fit(NEVER, rest.width).fg(palette.red),
        );
    }
}
