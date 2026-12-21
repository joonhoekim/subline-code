use crate::{
    Action, App,
    add::{Field, Form},
    panes::{Geometry, Passive},
    pointer::Drag,
    sessions::{Session, clean},
    tasks::Card,
    theme,
    workspace::{Page, Panel, Worktree},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Clear},
};
use std::path::Path;
use subline_terminal_proto::activity::State;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

fn status(s: &Session) -> (Color, String) {
    let palette = theme::get();
    let Some(state) = s.activity.state else {
        return (palette.muted, "session".into());
    };
    let ink = match state {
        State::Working | State::Monitoring => palette.blue,
        State::Waiting => palette.gold,
        State::Done => palette.mint,
        State::Error => palette.red,
        State::Idle => palette.muted,
    };
    let prefix = if s.activity.source.0 != s.id {
        "↳ "
    } else if s.activity.inferred {
        "~"
    } else {
        ""
    };
    (ink, format!("{prefix}{}", state.word()))
}

fn tcp_label(ports: &[u16], width: u16) -> String {
    let mut label = String::new();
    for (i, port) in ports.iter().enumerate() {
        let next = if i == 0 {
            format!("TCP {port}")
        } else {
            format!(", {port}")
        };
        let more = i + 1 < ports.len();
        if label.len() + next.len() + usize::from(more) > width as usize {
            if !label.is_empty() {
                label.push('…');
            }
            break;
        }
        label.push_str(&next);
    }
    label
}

#[test]
fn narrow_tcp_labels_keep_whole_port_numbers() {
    assert_eq!(tcp_label(&[8000, 8080], 8), "");
    assert_eq!(tcp_label(&[8000, 8080], 12), "TCP 8000…");
    assert_eq!(tcp_label(&[8000, 8080], 14), "TCP 8000, 8080");
}

fn session_detail(s: &Session, detail: &str, width: u16) -> String {
    let label = tcp_label(&s.ports, width);
    if label.is_empty() {
        detail.to_owned()
    } else {
        format!("{label}  ·  {detail}")
    }
}

fn link_source(layout: &mut Layout, area: Rect, s: &Session) {
    if s.activity.source.0 != s.id {
        let width = s
            .activity
            .state
            .map_or(0, |state| state.word().width() as u16 + 2);
        let target = cut(
            strip(area, 0),
            area.width.saturating_sub(width),
            width.min(area.width),
        );
        layout.add(target, Action::Session(s.activity.source.0));
    }
}
fn task_color(card: &Card) -> Color {
    let palette = theme::get();
    match card.state.as_str() {
        "pending" | "waiting" | "blocked" => palette.gold,
        "starting" | "running" => palette.blue,
        "answered" | "review" => palette.mint,
        "stopped" => palette.red,
        _ => palette.muted,
    }
}
fn label(path: &Path) -> String {
    clean(
        &path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy(),
    )
}
fn paint(f: &mut Frame, a: Rect, bg: Color) {
    let palette = theme::get();
    f.render_widget(Block::new().fg(palette.text).bg(bg), a)
}
fn row(f: &mut Frame, a: Rect, n: u16, line: impl Into<Line<'static>>) {
    if n < a.height {
        f.render_widget(line.into(), Rect::new(a.x, a.y + n, a.width, 1))
    }
}
fn inset(a: Rect, x: u16, y: u16) -> Rect {
    Rect::new(
        a.x + x,
        a.y + y,
        a.width.saturating_sub(x * 2),
        a.height.saturating_sub(y * 2),
    )
}

#[derive(Default)]
pub struct Layout {
    pub inbox: crate::inbox::Layout,
    pub visible_trees: Vec<usize>,
    pub picker_list: Rect,
    pub tabs: Rect,
    pub geometry: Geometry,
    pub grips: [Rect; 2],
    pub body: Rect,
    pub task_end: usize,
    pub left: Rect,
    pub right: Rect,
    targets: Vec<(Rect, Action)>,
}

impl Layout {
    fn add(&mut self, a: Rect, action: Action) {
        self.targets.push((a, action))
    }
    pub fn hit(&self, p: Position) -> Option<Action> {
        self.targets
            .iter()
            .rev()
            .find(|(a, _)| a.contains(p))
            .map(|(_, action)| *action)
    }
    fn button(&mut self, f: &mut Frame, a: Rect, text: &str, selected: bool, action: Action) {
        let palette = theme::get();
        if selected {
            paint(f, a, palette.selected)
        }
        let line = Line::from(text.to_owned()).centered().fg(if selected {
            palette.mint
        } else {
            palette.text
        });
        row(f, a, 0, line);
        self.add(a, action);
    }
}
fn strip(a: Rect, n: u16) -> Rect {
    Rect::new(a.x, a.y + n, a.width, 1)
}
fn cut(a: Rect, x: u16, w: u16) -> Rect {
    Rect::new(
        a.x + x.min(a.width),
        a.y,
        w.min(a.width.saturating_sub(x)),
        a.height,
    )
}
mod sidebar;
mod source_control;

fn right_panel(f: &mut Frame, layout: &mut Layout, app: &App) {
    let palette = theme::get();
    let a = layout.right;
    let w = app.current();
    paint(f, a, palette.side);
    let third = a.width / 3;
    for (i, (panel, title)) in [
        (Panel::Files, "Files"),
        (Panel::Agents, "Agents"),
        (Panel::Changes, "Changes"),
    ]
    .into_iter()
    .enumerate()
    {
        let slot = cut(
            strip(a, 0),
            i as u16 * third,
            if i == 2 { a.width } else { third },
        );
        layout.button(f, slot, title, w.panel == panel, Action::Select(panel));
    }
    let body = Rect::new(a.x, a.y + 3, a.width, a.height - 3);
    let title = match w.panel {
        Panel::Files => "EXPLORER",
        Panel::Agents if !w.tasks.is_empty() => "TASKS & SESSIONS",
        Panel::Agents => "CONVERSATIONS",
        Panel::Changes => "SOURCE CONTROL",
    };
    row(
        f,
        a,
        1,
        format!("  {title}")
            .fg(if app.focus_right {
                palette.mint
            } else {
                palette.muted
            })
            .bold(),
    );
    layout.button(
        f,
        cut(strip(a, 1), a.width - 4, 4),
        "↻",
        false,
        Action::Refresh,
    );
    let message = match w.panel {
        Panel::Files => {
            w.files.draw_tree(f, inset(body, 1, 0), app.focus_right);
            for (i, r) in body.rows().enumerate() {
                layout.add(r, Action::Open(i))
            }
            return;
        }
        Panel::Agents if app.offline => "slt offline",
        Panel::Agents => "No sessions",
        Panel::Changes => return source_control::draw(f, layout, app, body),
    };
    if let Some(error) = &w.task_error {
        row(
            f,
            a,
            2,
            format!("  Tasks unavailable  {error}").fg(palette.red),
        );
    } else if !crate::tasks::is_member() {
        layout.button(f, strip(a, 2), &app.inbox.label(), false, Action::Inbox);
    }
    let (count, index, step, view) = (w.agent_count(), w.agent, 2, &w.agent_view);
    if count == 0 {
        row(f, body, 0, format!("  {message}").fg(palette.muted));
        return;
    }
    let height = body.height as usize / step;
    let first = view.layout(count, height, index);
    for (n, i) in (first..count).take(height).enumerate() {
        let r = Rect::new(body.x, body.y + (n * step) as u16, body.width, step as u16);
        let marked = app.focus_right && i == index;
        if marked {
            paint(f, r, palette.selected)
        }
        let color = if marked { palette.mint } else { palette.text };
        let marker = if marked { "› " } else { "  " };
        if let Some(card) = w.tasks.get(i) {
            row(
                f,
                r,
                0,
                Line::from(vec![
                    marker.fg(color),
                    format!("T{}  ", card.id).fg(color).bold(),
                    if card.state == "waiting" {
                        "waiting for reply".fg(palette.gold)
                    } else {
                        card.state.clone().fg(task_color(card))
                    },
                ]),
            );
            row(f, r, 1, format!("    {}", card.title).fg(color));
        } else if let Some(s) = w.sessions.get(i - w.tasks.len()) {
            let (tone, state) = status(s);
            let detail = if !s.note.is_empty() {
                &s.note
            } else if !s.title.is_empty() {
                &s.title
            } else if !s.agents.is_empty() {
                "Conversation"
            } else if s.windows > 0 {
                "Attached"
            } else {
                "Detached"
            };
            row(
                f,
                cut(r, 0, r.width.saturating_sub(state.width() as u16 + 1)),
                0,
                Line::from(vec![
                    marker.fg(color),
                    "● ".fg(tone),
                    s.name.clone().fg(color).bold(),
                ]),
            );
            row(f, r, 0, Line::from(state.fg(tone)).right_aligned());
            row(
                f,
                r,
                1,
                format!(
                    "    {}",
                    session_detail(s, detail, r.width.saturating_sub(4))
                )
                .fg(palette.muted),
            );
            layout.add(r, Action::Open(i));
            link_source(layout, r, s);
            continue;
        } else {
            let rec = &w.history[i - w.tasks.len() - w.sessions.len()];
            row(
                f,
                r,
                0,
                format!("{marker}○ {}  ·  past", rec.session).fg(color),
            );
            let name = rec
                .transcript
                .as_ref()
                .map(|p| label(Path::new(p)))
                .unwrap_or_else(|| format!("#{}", rec.at));
            row(f, r, 1, format!("    {name}").fg(palette.muted))
        }
        layout.add(r, Action::Open(i))
    }
}

fn tab_name(w: &Worktree, page: &Page) -> String {
    match page {
        Page::Task(id) => format!("Task T{id}"),
        Page::Terminal(id) => w.session(*id).map_or_else(
            || format!("#{}", id),
            |s| format!("> {}", w.session_label(s)),
        ),
        Page::File(p) => label(p),
        Page::Diff(key) => {
            let path = if w.tree.git {
                label(&key.path)
            } else {
                clean(&key.path.to_string_lossy())
            };
            let prefix = match key.kind {
                crate::changes::Kind::Changes => "±",
                crate::changes::Kind::Staged => "Staged",
                crate::changes::Kind::Committed => "Committed",
                crate::changes::Kind::Conflicts => "Conflict",
            };
            format!("{prefix} {path}")
        }
        Page::Conversation(r) => format!("○ {}", r.session),
    }
}
fn tabs(f: &mut Frame, layout: &mut Layout, a: Rect, w: &Worktree) {
    layout.tabs = a;
    let palette = theme::get();
    paint(f, a, palette.side);
    layout.button(f, cut(a, 0, 4), "⌂", w.active.is_none(), Action::Home);
    layout.button(f, cut(a, a.width - 4, 4), "+", false, Action::New);
    if w.tabs.is_empty() {
        row(f, cut(a, 5, a.width - 9), 0, "Overview".fg(palette.muted));
        return;
    }
    let room = a.width - 8;
    let overflow = w.tabs.len() * 11 > room as usize;
    let inset = if overflow { 3 } else { 0 };
    let space = room - 2 * inset;
    let capacity = (space as usize / 11).max(1).min(w.tabs.len());
    let first = w
        .tab_view
        .layout(w.tabs.len(), capacity, w.active.unwrap_or(0));
    let width = (space / capacity as u16).min(22);
    for (slot, (index, tab)) in w
        .tabs
        .iter()
        .enumerate()
        .skip(first)
        .take(capacity)
        .enumerate()
    {
        let r = cut(a, 4 + inset + slot as u16 * width, width);
        let active = w.active == Some(index);
        if active {
            paint(f, r, palette.rule)
        } else if w.active.is_some() && w.dock.as_ref().is_some_and(|tree| tree.contains(index)) {
            paint(f, r, palette.selected)
        }
        let name = tab_name(w, &tab.page);
        row(
            f,
            cut(r, 1, width.saturating_sub(if active { 4 } else { 2 })),
            0,
            name.fg(if active { palette.mint } else { palette.text }),
        );
        layout.add(r, Action::Tab(index));
        if active {
            layout.button(f, cut(r, width - 3, 3), "×", false, Action::Close)
        }
    }
    if overflow {
        layout.button(f, cut(a, 4, 3), "‹", false, Action::Cycle(-1));
        layout.button(f, cut(a, a.width - 7, 3), "›", false, Action::Cycle(1));
    }
}

fn overview(f: &mut Frame, layout: &mut Layout, app: &App) {
    let palette = theme::get();
    let w = app.current();
    let inner = inset(layout.body, 1, 1);
    row(
        f,
        inner,
        0,
        Line::from(vec![
            label(&w.tree.project).bold(),
            "  /  ".fg(palette.rule),
            clean(&w.tree.branch).fg(palette.mint),
        ]),
    );
    row(
        f,
        inner,
        1,
        clean(&w.tree.root.to_string_lossy()).fg(palette.muted),
    );
    if w.sessions.is_empty() {
        let message = if app.offline {
            "No session service connected"
        } else {
            "No active sessions"
        };
        row(f, inner, 3, message.fg(palette.muted));
        if inner.height > 5 {
            layout.button(
                f,
                cut(strip(inner, 5), 0, 14),
                "Browse files",
                true,
                Action::Select(Panel::Files),
            );
            if inner.width >= 30 {
                layout.button(
                    f,
                    cut(strip(inner, 5), 16, 13),
                    "+ New shell",
                    true,
                    Action::New,
                )
            }
        }
        return;
    }
    let total = |state| {
        w.sessions
            .iter()
            .filter(|s| s.activity.counted() == Some(state))
            .count()
    };
    let mut totals = vec![format!("{} open", w.sessions.len()).fg(palette.text)];
    for (state, ink) in [
        (State::Waiting, palette.gold),
        (State::Error, palette.red),
        (State::Working, palette.blue),
        (State::Monitoring, palette.blue),
        (State::Done, palette.mint),
    ] {
        let count = total(state);
        if count > 0 {
            totals.push("  /  ".fg(palette.rule));
            totals.push(format!("{count} {}", state.word()).fg(ink));
        }
    }
    row(f, inner, 3, Line::from(totals));
    row(
        f,
        inner,
        4,
        "─".repeat(inner.width as usize).fg(palette.rule),
    );
    let capacity = inner.height.saturating_sub(5) as usize / 3;
    let first = w.overview.layout(w.sessions.len(), capacity, 0);
    for (i, s) in w.sessions.iter().skip(first).enumerate() {
        let y = 6 + 3 * i;
        if y + 1 >= inner.height as usize {
            break;
        }
        let r = Rect::new(inner.x, inner.y + y as u16, inner.width, 2);
        let (color, state) = status(s);
        row(
            f,
            cut(r, 0, r.width.saturating_sub(state.width() as u16 + 1)),
            0,
            Line::from(vec!["● ".fg(color), s.name.clone().bold()]),
        );
        row(f, r, 0, Line::from(state.fg(color)).right_aligned());
        let detail = if !s.note.is_empty() {
            &s.note
        } else if s.windows > 0 {
            "Attached"
        } else {
            "Detached"
        };
        row(
            f,
            r,
            1,
            format!("  {}", session_detail(s, detail, r.width.saturating_sub(2))).fg(palette.muted),
        );
        layout.add(r, Action::Session(s.id));
        link_source(layout, r, s);
    }
}

pub(crate) fn wrap_lines(lines: &mut Vec<Line<'static>>, columns: u16, text: &str, color: Color) {
    for part in text.split('\n') {
        let mut line = String::new();
        let mut width = 0;
        for g in Span::raw(part).styled_graphemes(Style::default()) {
            let size = g.symbol.width();
            if width + size > columns as usize {
                lines.push(Line::from(line).fg(color));
                line = String::new();
                width = 0;
            }
            line.push_str(g.symbol);
            width += size;
        }
        lines.push(Line::from(line).fg(color));
    }
}

fn task_detail(f: &mut Frame, layout: &mut Layout, w: &Worktree, id: i64, index: usize) {
    let palette = theme::get();
    let a = layout.body;
    let Some(card) = w.tasks.iter().find(|c| c.id == id) else {
        row(f, a, 0, format!("Task T{id} unavailable").fg(palette.muted));
        return;
    };
    let mut lines = Vec::new();
    let mut wrap = |text: &str, color| wrap_lines(&mut lines, a.width, text, color);
    wrap(&card.title, palette.mint);
    wrap("", palette.text);
    for line in &card.detail {
        wrap(line, palette.text);
    }
    let height = a.height as usize - 1;
    layout.task_end = lines.len().saturating_sub(height);
    let top = w.tabs[index].top.min(layout.task_end);
    if let Some(error) = &w.task_error {
        row(f, a, 0, format!("Stale task data  {error}").fg(palette.red));
    } else {
        row(
            f,
            a,
            0,
            format!("T{id}  {}", card.state).fg(task_color(card)).bold(),
        );
    }
    if layout.task_end > 0 && w.task_error.is_none() {
        let hint = if a.width >= 36 {
            format!("PgUp/PgDn  {}/{}", top + 1, layout.task_end + 1)
        } else if top == layout.task_end {
            "PgUp".into()
        } else {
            "PgDn".into()
        };
        row(f, a, 0, Line::from(hint.fg(palette.muted)).right_aligned());
    }
    for (r, line) in a.rows().skip(1).zip(lines.into_iter().skip(top)) {
        f.render_widget(line, r);
    }
}

fn content(f: &mut Frame, layout: &mut Layout, app: &App, index: usize) {
    let palette = theme::get();
    let a = layout.body;
    let w = app.current();
    let passive = app.passive.get(&index);
    if let Some(Passive::Error(err)) = passive {
        row(f, a, 0, err.clone().fg(palette.red));
        return;
    }
    match &w.tabs[index].page {
        Page::Task(id) => task_detail(f, layout, w, *id, index),
        Page::File(_) => {
            if let Some(Passive::File(file)) = passive {
                file.draw(f, a)
            } else {
                w.files.draw_file(f, a)
            }
        }
        Page::Terminal(id) => {
            if w.session(*id).is_none() {
                row(
                    f,
                    a,
                    1,
                    "  Session unavailable. Select a session in Agents.".fg(palette.muted),
                )
            } else if let Some(Passive::Terminal(live)) = passive {
                live.draw(f, a)
            } else {
                app.live.draw(f, a)
            }
        }
        Page::Diff(_) => {
            let diff = if let Some(Passive::Diff(diff)) = passive {
                diff
            } else {
                &app.diff
            };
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
        Page::Conversation(rec) => {
            row(
                f,
                a,
                1,
                format!("  {}  ·  Previous conversation", rec.session).bold(),
            );
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let minutes = now.saturating_sub(rec.at / 1000) / 60;
            let age = match minutes {
                0 => "just now".into(),
                1..60 => format!("{minutes}m ago"),
                60..1440 => format!("{}h ago", minutes / 60),
                _ => format!("{}d ago", minutes / 1440),
            };
            row(f, a, 3, format!("  Last reported {age}").fg(palette.muted));
            row(f, a, 5, "  Transcript path".fg(palette.mint));
            row(
                f,
                a,
                6,
                format!("  {}", rec.transcript.as_deref().unwrap_or("Unavailable"))
                    .fg(palette.text),
            );
        }
    }
}

fn help(f: &mut Frame, a: Rect) {
    let palette = theme::get();
    let w = a.width.min(61);
    let h = a.height.min(23);
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(palette.mint))
            .bg(palette.side),
        r,
    );
    let inner = inset(r, 2, 1);
    row(f, inner, 0, "Keyboard shortcuts".fg(palette.mint).bold());
    for (i, (key, action)) in [
        ("p  /  -", "Add / remove a shared project"),
        ("w  /  +", "Add a worktree to this project"),
        ("↑ ↓  /  k j", "Navigate the active sidebar"),
        ("← →  /  h l", "Switch worktree"),
        ("Tab", "Switch sidebar"),
        ("1  2  3", "Files, Agents, Changes"),
        ("i", "Inbox across projects"),
        ("Enter", "Open or focus the terminal"),
        ("F6", "Move focus back to the workbench"),
        ("[  ]  /  x", "Previous tab, next tab / close"),
        ("v  /  s  /  u", "Split right, below / unsplit"),
        ("Drag tab", "Reorder or dock at a pane edge"),
        ("Drag border", "Resize a pane or sidebar"),
        ("e", "Edit the current file"),
        ("t", "Switch slt / terminal colours"),
        ("PgUp PgDn", "Scroll task, file or diff"),
        ("n  /  r", "New shell / refresh worktree"),
        ("Space", "Toggle full width"),
        ("Esc  /  q", "Overview / quit"),
    ]
    .into_iter()
    .enumerate()
    {
        row(
            f,
            inner,
            i as u16 + 2,
            Line::from(vec![
                format!("{key:<15}").fg(palette.blue),
                action.fg(palette.text),
            ]),
        )
    }
}

// Keep complete labels together. In a narrow window show the more heavily
// used limit for each CLI, retaining the period even when only one fits.
fn usage_line(usage: crate::usage::Usage, available: u16) -> Line<'static> {
    let p = theme::get();
    for compact in [false, true] {
        let mut parts = vec![];
        for (name, limits) in [("Codex", usage.codex), ("Claude", usage.claude)] {
            let windows = [("5h", limits.short), ("7d", limits.week)];
            let mut visible = windows
                .into_iter()
                .filter_map(|(period, value)| value.map(|w| (period, w.used)))
                .collect::<Vec<_>>();
            if visible.is_empty() {
                continue;
            }
            if compact {
                visible.sort_by_key(|(_, used)| std::cmp::Reverse(*used));
                visible.truncate(1);
            }
            parts.push(format!("  {name}").fg(p.text));
            for (period, used) in visible {
                let ink = match used {
                    100 => p.red,
                    80.. => p.gold,
                    _ => p.mint,
                };
                parts.push(format!(" {period} ").fg(p.muted));
                parts.push(format!("{used}%").fg(ink).bold());
            }
        }
        if parts.is_empty() {
            break;
        }
        parts.push(Span::raw(" "));
        let line = Line::from(parts);
        if line.width() <= available as usize {
            return line.right_aligned();
        }
    }
    Line::default()
}

pub fn draw(f: &mut Frame, app: &App) -> Layout {
    let palette = theme::get();
    let a = f.area();
    let mut layout = Layout::default();
    paint(f, a, palette.base);
    if app.inbox.open {
        layout.inbox = app.inbox.draw(f);
        return layout;
    }
    if app.interrupted {
        row(f, a, 0, "Terminal input stopped".fg(palette.gold));
        row(f, a, 2, "Session or project unavailable.".fg(palette.text));
        row(f, a, 3, "Click or press Esc to continue.".fg(palette.mint));
        return layout;
    }
    if a.width < 44 || a.height < 10 {
        row(f, a, 0, "Resize to 44 × 10 or larger".fg(palette.gold));
        if app.attached {
            row(f, a, 1, "Input paused. F6 for workbench.".fg(palette.muted))
        }
        return layout;
    }
    if app.trees.is_empty() {
        let r = Rect::new(a.x + (a.width - 40) / 2, a.y + (a.height - 7) / 2, 40, 7);
        row(f, r, 0, "WORKSPACE".fg(palette.mint).bold());
        row(f, r, 2, "Open a project to get started".fg(palette.text));
        row(
            f,
            r,
            3,
            "All windows share the project list.".fg(palette.muted),
        );
        layout.button(
            f,
            cut(strip(r, 5), 0, 18),
            "+ Open project",
            true,
            Action::Project,
        );
        row(
            f,
            strip(a, a.height - 1),
            0,
            "  p Open project    q Quit".fg(palette.muted),
        );
        row(
            f,
            strip(a, a.height - 1),
            0,
            usage_line(app.usage, a.width.saturating_sub(27)),
        );
        if let Some(e) = &app.error {
            row(f, a, a.height - 2, e.clone().fg(palette.red))
        }
        project_dialog(f, &mut layout, a, app);
        return layout;
    }
    let both = a.width >= 100;
    let full = app.wide || (a.width < 74 && app.attached);
    let left = if full || (!both && app.focus_right) {
        0
    } else {
        app.widths[0]
            .unwrap_or((a.width / 5).clamp(18, 32))
            .min(a.width - if both { 55 } else { 20 })
    };
    let right = if full || (!both && !app.focus_right) {
        0
    } else {
        app.widths[1]
            .unwrap_or((a.width / 4).clamp(24, 42))
            .min(a.width - left - if both { 32 } else { 20 })
    };
    let area = Rect {
        height: a.height - 1,
        ..a
    };
    let main = cut(area, left, a.width - left - right);
    if left > 0 {
        layout.left = cut(area, 0, left);
        sidebar::draw(f, &mut layout, app)
    }
    if right > 0 {
        layout.right = cut(area, a.width - right, right);
        right_panel(f, &mut layout, app)
    }
    let w = app.current();
    tabs(f, &mut layout, strip(main, 0), w);
    let area = Rect::new(main.x, main.y + 1, main.width, main.height - 1);
    if let (Some(active), Some(root)) = (w.active, &w.dock) {
        layout.geometry.build(root, active, area);
        let mut focus = None;
        for i in 0..layout.geometry.panes.len() {
            let pane = layout.geometry.panes[i];
            let selected = pane.tab == active;
            let page = &w.tabs[pane.tab].page;
            let name = match page {
                Page::File(path) => clean(
                    &path
                        .strip_prefix(&w.tree.root)
                        .unwrap_or(path)
                        .to_string_lossy(),
                ),
                Page::Diff(key) => format!(
                    "{}  /  {}",
                    key.kind.label(),
                    clean(&key.path.to_string_lossy())
                ),
                Page::Task(id) => format!("T{id}  ·  Read only"),
                Page::Terminal(id)
                    if let Some(s) = w.session(*id)
                        && w.session_label(s) != s.name =>
                {
                    format!("> {}  ·  {}", s.name, w.session_label(s))
                }
                _ => tab_name(w, page),
            };
            let crumb = strip(pane.area, 0);
            let multi = layout.geometry.panes.len() > 1;
            if multi && selected {
                paint(f, crumb, palette.selected)
            }
            let detail = if multi || crumb.width < 32 {
                format!(" {name}")
            } else {
                format!("  {}  /  {name}", clean(&w.tree.branch))
            };
            let title = if matches!(page, Page::File(_)) {
                let width = if crumb.width >= 24 { 9 } else { 6 };
                let edit = cut(crumb, crumb.width - width, width);
                layout.button(
                    f,
                    edit,
                    if width == 9 { "e Edit" } else { "Edit" },
                    true,
                    Action::Edit(pane.tab),
                );
                cut(crumb, 0, crumb.width - width)
            } else if let Page::Terminal(id) = page
                && let Some(s) = w.session(*id)
                && !s.ports.is_empty()
                && crumb.width >= 20
            {
                let label = tcp_label(&s.ports, crumb.width - 10);
                let width = label.width() as u16;
                row(
                    f,
                    cut(crumb, crumb.width - width, width),
                    0,
                    label.fg(palette.blue),
                );
                cut(crumb, 0, crumb.width - width - 1)
            } else {
                crumb
            };
            row(
                f,
                title,
                0,
                detail.fg(if selected {
                    palette.mint
                } else {
                    palette.muted
                }),
            );
            layout.body = pane.body();
            layout.task_end = 0;
            content(f, &mut layout, app, pane.tab);
            layout.geometry.panes[i].task_end = layout.task_end;
            if selected {
                focus = Some((layout.body, layout.task_end));
            }
        }
        if let Some((body, end)) = focus {
            layout.body = body;
            layout.task_end = end;
        }
        for divider in &layout.geometry.dividers {
            let dragging = matches!(&app.drag,Some(Drag::Border(d)) if d.path==divider.path);
            let ink = if dragging {
                palette.mint
            } else {
                palette.muted
            };
            for r in divider.line.rows() {
                let bar = if divider.horizontal {
                    "│".into()
                } else {
                    "─".repeat(r.width as usize)
                };
                row(f, r, 0, bar.fg(ink));
            }
        }
        if let Some(Drag::Tab { at: Some(p), .. }) = &app.drag
            && let Some(target) = layout.geometry.at(*p)
        {
            let (edge, zone) = target.drop_zone(*p);
            let label = match edge {
                Some(crate::dock::Edge::Top) => " ↑ Dock ",
                Some(crate::dock::Edge::Bottom) => " ↓ Dock ",
                Some(crate::dock::Edge::Left) => " ← Dock ",
                Some(crate::dock::Edge::Right) => " Dock → ",
                None => " Place tab ",
            };
            f.render_widget(
                Block::bordered()
                    .title(label)
                    .border_style(Style::new().fg(palette.mint)),
                zone,
            );
        }
    } else {
        layout.body = Rect::new(main.x + 1, main.y + 2, main.width - 2, main.height - 2);
        overview(f, &mut layout, app);
    }
    for (i, show) in [left > 0, right > 0].into_iter().enumerate() {
        if show {
            let grip = Rect::new(
                if i == 0 { main.x } else { main.right() - 1 },
                layout.body.y.min(main.y + 2),
                1,
                main.height - 2,
            );
            layout.grips[i] = grip;
            let ink = if matches!(app.drag,Some(Drag::Sidebar(n)) if n==i) {
                palette.mint
            } else {
                palette.rule
            };
            for r in grip.rows() {
                row(f, r, 0, "│".fg(ink))
            }
        }
    }
    let bottom = strip(a, a.height - 1);
    paint(f, bottom, palette.rule);
    let usage = usage_line(app.usage, bottom.width.saturating_sub(48));
    let button_end = bottom.width - usage.width() as u16;
    row(f, bottom, 0, usage);
    let (mode, color) = if app.starting.is_some() || app.pending.is_some() {
        (" STARTING ", palette.gold)
    } else if app.attached {
        (" Terminal ", palette.mint)
    } else if app.terminal().is_some() {
        (" Workbench ", palette.blue)
    } else if app.offline {
        (" OFFLINE ", palette.gold)
    } else {
        (" ● slt ", palette.mint)
    };
    let mut x = mode.chars().count() as u16;
    row(f, bottom, 0, mode.fg(palette.base).bg(color).bold());
    let mut buttons = vec![];
    if !app.attached && app.terminal().is_some() {
        buttons.push(("Enter Terminal", Action::Connect))
    }
    let inbox_label = app.inbox.label();
    if !crate::tasks::is_member() {
        buttons.push((inbox_label.as_str(), Action::Inbox));
    }
    if app.wide {
        buttons.push(("Restore", Action::Wide))
    } else {
        if left == 0 {
            buttons.push(("Workspace", Action::Workspace))
        }
        if right == 0 && a.width < 65 {
            buttons.push(("Panels", Action::Select(w.panel)));
        } else if right == 0 {
            buttons.push(("1 Files", Action::Select(Panel::Files)));
            buttons.push(("2 Agents", Action::Select(Panel::Agents)));
            buttons.push(("3 Changes", Action::Select(Panel::Changes)))
        }
    }
    buttons.extend([("? Keys", Action::Help), ("n Shell", Action::New)]);
    if !app.wide {
        buttons.push(("Space Focus", Action::Wide));
    }
    if w.active.is_some()
        && let Some(tree) = &w.dock
    {
        if matches!(tree, crate::dock::Dock::Split { .. }) {
            buttons.push(("u Unsplit", Action::Unsplit));
        }
        if (0..w.tabs.len()).any(|i| !tree.contains(i)) {
            buttons.push(("v Right", Action::Split(crate::dock::Edge::Right)));
            buttons.push(("s Below", Action::Split(crate::dock::Edge::Bottom)));
        }
    }
    let theme_label = format!("t Theme · {}", theme::source());
    buttons.extend([
        (theme_label.as_str(), Action::Theme),
        ("q Quit", Action::Quit),
    ]);
    for (title, action) in buttons {
        let title = if app.attached {
            title.split_once(' ').map_or(title, |(_, label)| label)
        } else {
            title
        };
        let len = title.chars().count() as u16 + 3;
        if x + len > button_end {
            break;
        }
        layout.button(f, cut(bottom, x, len), title, false, action);
        x += len;
    }
    if let Some(error) = &app.error {
        let line = strip(main, main.height - 1);
        paint(f, line, palette.rule);
        row(f, line, 0, format!(" {error}").fg(palette.red))
    }
    if app.help {
        help(f, a)
    }
    if let Some(form) = &app.form {
        layout.targets.clear();
        add_dialog(f, &mut layout, a, form);
    }
    project_dialog(f, &mut layout, a, app);
    layout
}

fn tail(text: &str, width: u16) -> String {
    let mut remaining = usize::from(width);
    let mut from = text.len();
    for (i, c) in text.char_indices().rev() {
        let size = c.width().unwrap_or(0);
        if size > remaining {
            break;
        }
        remaining -= size;
        from = i;
    }
    text[from..].to_owned()
}

fn project_dialog(f: &mut Frame, layout: &mut Layout, a: Rect, app: &App) {
    use crate::{
        catalog::Prompt,
        picker::{Command as C, View},
    };
    let Some(prompt) = &app.project else { return };
    layout.targets.clear();
    let palette = theme::get();
    let width = a.width.min(76);
    let height = if matches!(prompt, Prompt::Open(_)) {
        a.height.saturating_sub(2).clamp(10, 24)
    } else {
        10
    };
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(Clear, dialog);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(palette.mint))
            .bg(palette.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    let bar = strip(r, r.height - 1);
    let note = strip(r, r.height - 2);
    let field = strip(r, 1);
    let button = |c| Action::Picker(c);
    match prompt {
        Prompt::Importing(..) => row(f, r, 2, "Adding repositories…".fg(palette.mint)),
        Prompt::Remove(path) => {
            let grouped = app
                .trees
                .iter()
                .any(|w| w.tree.project == *path && w.tree.folder.is_some());
            row(
                f,
                r,
                0,
                if grouped {
                    "Remove separate registration?"
                } else {
                    "Remove project from all windows?"
                }
                .fg(palette.mint)
                .bold(),
            );
            row(
                f,
                r,
                2,
                if grouped {
                    "Still visible under its parent folder."
                } else {
                    "Files and sessions stay available."
                }
                .fg(palette.muted),
            );
            row(
                f,
                r,
                3,
                tail(&clean(&path.to_string_lossy()), r.width).fg(palette.text),
            );
            layout.button(f, cut(bar, 0, 12), "Esc Cancel", false, Action::Cancel);
            layout.button(
                f,
                cut(bar, bar.width - 14, 14),
                "Enter Remove",
                true,
                Action::Submit,
            );
        }
        Prompt::Open(p) => {
            let title = match p.view {
                View::Review(_) => "Select repositories",
                View::Searching(_) => "Finding Git repositories",
                _ => "Add projects",
            };
            row(f, r, 0, title.fg(palette.mint).bold());
            layout.button(
                f,
                cut(strip(r, 0), r.width - 10, 10),
                if matches!(p.view, View::Folders) {
                    "Esc Close"
                } else {
                    "× Close"
                },
                false,
                Action::Cancel,
            );
            paint(f, field, palette.base);
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
            let location = home
                .as_ref()
                .and_then(|h| p.folder.strip_prefix(h).ok())
                .map(|rel| Path::new("~").join(rel));
            row(
                f,
                field,
                0,
                tail(
                    &clean(&location.as_ref().unwrap_or(&p.folder).to_string_lossy()),
                    r.width,
                )
                .fg(palette.text),
            );
            let visible = usize::from(r.height - 5);
            layout.picker_list = Rect::new(r.x, r.y + 3, r.width, visible as u16);
            let start = p.first(visible);
            let draw_entry = |f: &mut Frame,
                              layout: &mut Layout,
                              i: usize,
                              prefix: &str,
                              name: String,
                              color: Color| {
                let area = strip(r, 3 + (i - start) as u16);
                let selected = i == p.index;
                if selected {
                    paint(f, area, palette.selected);
                }
                let name = tail(&name, area.width.saturating_sub(prefix.width() as u16 + 2));
                row(
                    f,
                    area,
                    0,
                    Line::from(vec![
                        (if selected { "› " } else { "  " }).fg(palette.mint),
                        prefix.to_owned().fg(color),
                        name.fg(if selected { palette.mint } else { color }),
                    ]),
                );
                layout.add(area, button(C::Row(i)));
            };
            match &p.view {
                View::Folders => {
                    layout.add(field, button(C::Edit));
                    let nav = strip(r, 2);
                    layout.button(f, cut(nav, 0, 7), "↑ Up", false, button(C::Up));
                    layout.button(f, cut(nav, 8, 7), "Home", false, button(C::Home));
                    layout.button(f, cut(nav, 16, 10), ". Hidden", p.hidden, button(C::Hidden));
                    layout.button(f, cut(nav, 27, 12), "F2 Path", false, button(C::Edit));
                    for (i, path) in p.folders.iter().enumerate().skip(start).take(visible) {
                        draw_entry(
                            f,
                            layout,
                            i,
                            "▸ ",
                            format!("{}/", label(path)),
                            palette.text,
                        );
                    }
                    if p.folders.is_empty() {
                        row(f, r, 3, "  No visible subfolders".fg(palette.muted));
                    }
                    row(f, note, 0, "Enter Open   Backspace Up".fg(palette.muted));
                    if !p.folders.is_empty() {
                        let pos = format!("{}/{}", p.index + 1, p.folders.len());
                        row(
                            f,
                            note,
                            0,
                            Line::from(pos).right_aligned().fg(palette.muted),
                        );
                    }
                    layout.button(f, cut(bar, 0, 16), "a Add folder", false, Action::Submit);
                    layout.button(
                        f,
                        cut(bar, r.width - 18, 18),
                        "s Find repos",
                        true,
                        button(C::Scan),
                    );
                }
                View::Edit(text) => {
                    let input = strip(r, 4);
                    row(
                        f,
                        r,
                        3,
                        "Go to folder · absolute, relative or ~/".fg(palette.muted),
                    );
                    paint(f, input, palette.base);
                    let value = tail(text, input.width - 1);
                    f.set_cursor_position((input.x + value.width() as u16, input.y));
                    row(f, input, 0, value.fg(palette.text));
                    layout.button(f, cut(bar, 0, 12), "Esc Back", false, button(C::Back));
                    layout.button(
                        f,
                        cut(bar, r.width - 14, 14),
                        "Enter Go",
                        true,
                        Action::Submit,
                    );
                }
                View::Searching(_) => {
                    row(f, r, 3, "Searching subfolders…".fg(palette.text));
                    layout.button(f, cut(bar, 0, 14), "Esc Stop", true, button(C::Back));
                }
                View::Review(rows) => {
                    let n = rows.iter().filter(|row| row.checked).count();
                    let available = rows.iter().filter(|row| !row.registered).count();
                    row(
                        f,
                        r,
                        2,
                        format!("{n} selected · {} found", rows.len()).fg(palette.muted),
                    );
                    if available > 0 {
                        layout.button(
                            f,
                            cut(strip(r, 2), r.width - 15, 15),
                            if n == available {
                                "a Clear all"
                            } else {
                                "a Select all"
                            },
                            false,
                            button(C::All),
                        );
                    }
                    if rows.is_empty() {
                        row(f, r, 3, "No Git repositories found".fg(palette.gold));
                    }
                    for (i, choice) in rows.iter().enumerate().skip(start).take(visible) {
                        let path = choice
                            .path
                            .strip_prefix(&p.folder)
                            .ok()
                            .filter(|path| !path.as_os_str().is_empty())
                            .unwrap_or(&choice.path);
                        let (mark, color) = if choice.registered {
                            ("Added  ", palette.muted)
                        } else if choice.checked {
                            ("[x] ", palette.mint)
                        } else {
                            ("[ ] ", palette.text)
                        };
                        draw_entry(f, layout, i, mark, clean(&path.to_string_lossy()), color);
                    }
                    layout.button(f, cut(bar, 0, 12), "Esc Back", false, button(C::Back));
                    if available > 0 {
                        row(f, note, 0, "Space Toggle selection".fg(palette.muted));
                    }
                    if n > 0 {
                        layout.button(
                            f,
                            cut(bar, r.width - 20, 20),
                            &format!("Enter Add {n}"),
                            true,
                            Action::Submit,
                        );
                    }
                }
            }
        }
    }
    if let Some(error) = &app.error {
        paint(f, note, palette.side);
        row(f, note, 0, error.clone().fg(palette.red));
    }
}

fn add_dialog(f: &mut Frame, layout: &mut Layout, a: Rect, form: &Form) {
    let palette = theme::get();
    let request = &form.request;
    let w = a.width.min(70);
    let h = if a.height >= 17 { 17 } else { 10 };
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    f.render_widget(
        Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(palette.rule))
            .bg(palette.side),
        r,
    );
    let inner = inset(r, if w < 52 { 2 } else { 3 }, 1);
    let gap = if h == 17 { 2 } else { 1 };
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
        Line::from("F2".fg(palette.muted)).right_aligned(),
    );
    let path = if request.branch.is_empty() {
        "Auto · next to project".into()
    } else {
        clean(&request.target().to_string_lossy())
    };
    let base = format!("HEAD · {}", clean(&request.source.branch));
    let mut cursor = None;
    for (i, (field, title, value, hint)) in [
        (
            Field::Branch,
            "Branch",
            request.branch.as_str(),
            if request.existing {
                "Local branch name"
            } else {
                "feature/search"
            },
        ),
        (Field::Base, "From", request.base.as_str(), base.as_str()),
        (Field::Path, "Folder", request.path.as_str(), path.as_str()),
    ]
    .into_iter()
    .enumerate()
    {
        let r = strip(inner, (i as u16 + 2) * gap);
        if request.existing && field == Field::Base {
            row(f, r, 0, "Uses the local branch tip".fg(palette.muted));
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
        paint(f, box_area, if focus { palette.rule } else { palette.base });
        let slot = inset(box_area, 1, 0);
        let limit = slot.width as usize;
        let before = if focus { &value[..form.cursor] } else { value };
        let mut prefix = before;
        let mut shift = 0;
        let mut n = prefix.width();
        while n >= limit {
            let Some(c) = prefix.chars().next() else {
                break;
            };
            shift += c.len_utf8();
            prefix = &before[shift..];
            n = n.saturating_sub(c.width().unwrap_or(0));
        }
        if focus {
            cursor = Some((slot.x + n as u16, slot.y))
        }
        if value.is_empty() {
            if field == Field::Path && hint.width() > limit {
                let mut remaining = limit - 1;
                let mut text = &hint[hint.len()..];
                for (j, ch) in hint.char_indices().rev() {
                    let width = ch.width().unwrap_or(0);
                    if width > remaining {
                        break;
                    }
                    remaining -= width;
                    text = &hint[j..];
                }
                row(f, slot, 0, format!("…{text}").fg(palette.muted))
            } else {
                row(f, slot, 0, hint.to_owned().fg(palette.muted))
            }
        } else {
            row(f, slot, 0, value[shift..].to_owned().fg(palette.text))
        }
        layout.add(r, Action::Input(field));
    }
    if let Some(p) = cursor {
        f.set_cursor_position(p)
    }
    let message = Rect::new(
        inner.x,
        inner.y + 5 * gap,
        inner.width,
        if h == 17 { 3 } else { 2 },
    );
    let hint = if let Some(err) = &form.error {
        err.clone().fg(palette.red)
    } else if form.busy() {
        "Creating worktree…".to_owned().fg(palette.blue)
    } else if request.existing && request.path.is_empty() {
        "Already checked out? Open its worktree."
            .to_owned()
            .fg(palette.muted)
    } else {
        "Leave Folder blank for the suggested path."
            .to_owned()
            .fg(palette.muted)
    };
    f.render_widget(
        ratatui::widgets::Paragraph::new(hint).wrap(ratatui::widgets::Wrap { trim: false }),
        message,
    );
    let footer = strip(inner, inner.height - 1);
    if !form.busy() {
        if footer.width > 50 {
            row(f, footer, 0, "Tab  Next field".fg(palette.muted))
        }
        layout.button(
            f,
            cut(footer, footer.width - 30, 13),
            "Esc  Cancel",
            false,
            Action::Cancel,
        );
        layout.button(
            f,
            cut(footer, footer.width - 16, 16),
            if request.existing {
                "Enter  Open"
            } else {
                "Enter  Create"
            },
            true,
            Action::Submit,
        );
    }
}
