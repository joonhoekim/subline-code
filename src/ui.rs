use crate::{
    Action, App,
    add::{Field, Form},
    panes::{Geometry, Passive},
    pointer::Drag,
    sessions::{Session, clean},
    theme,
    workspace::{Page, Panel, Worktree},
};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::Block,
};
use std::{path::Path, time::Instant};
use subline_terminal_proto::activity::{Motion, State};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use controls::keycap;

fn status(s: &Session) -> (Color, String) {
    let palette = theme::get();
    let Some(state) = s.activity.state else {
        return (palette.muted, String::new());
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

fn session_labels(
    f: &mut Frame,
    layout: &mut Layout,
    area: Rect,
    indent: u16,
    session: &Session,
    (tone, state): (Color, String),
    detail: &str,
) {
    let status_area = cut(
        strip(area, 0),
        area.width.saturating_sub(state.width() as u16),
        area.width,
    );
    let report = !session.note.is_empty() && session.activity.source.0 == session.id;
    let animated = session.activity.state;
    let line = layout.indicators.label(
        status_area,
        if report { None } else { animated },
        state,
        tone,
    );
    row(f, status_area, 0, line.right_aligned());

    let description = cut(strip(area, 1), indent, area.width);
    let ports = tcp_label(&session.ports, description.width);
    let prefix = if ports.is_empty() {
        ports
    } else {
        format!("{ports}  ·  ")
    };
    let ink = theme::get().muted;
    let note = cut(description, prefix.width() as u16, description.width);
    row(f, description, 0, prefix.fg(ink));
    let line = layout.indicators.label(
        note,
        if report { animated } else { None },
        detail.to_owned(),
        ink,
    );
    row(f, note, 0, line);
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
fn row<'a>(f: &mut Frame, a: Rect, n: u16, line: impl Into<Line<'a>>) {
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
    pub next_frame: Option<Instant>,
    indicators: Indicators,
    pub usage_area: Rect,
    pub screen: Rect,
    pub picker_list: Rect,
    pub tab_strips: Vec<(Rect, Option<usize>)>,
    pub geometry: Geometry,
    pub grips: [Rect; 2],
    pub body: Rect,
    pub left: Rect,
    pub right: Rect,
    pub targets: Vec<(Rect, Action)>,
}

impl Layout {
    // Overview and the compact fallback use a combined strip.
    pub fn tab_strip(&self, p: Position) -> Option<Option<usize>> {
        self.tab_strips
            .iter()
            .find(|(r, _)| r.contains(p))
            .map(|(_, pane)| *pane)
    }
    fn add(&mut self, a: Rect, action: Action) {
        self.targets.push((a, action))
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
mod controls;
mod motion;
mod overlay;
pub(crate) use controls::Feedback;
use motion::Indicators;
pub(crate) use overlay::ClearOverlay;
mod saved;
mod settings;
mod sidebar;
mod source_control;
mod usage;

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
        let key = if app.show_keys() {
            ["1", "2", "3"][i]
        } else {
            ""
        };
        layout.shortcut(f, slot, key, title, w.panel == panel, Action::Select(panel));
    }
    let body = Rect::new(a.x, a.y + 2, a.width, a.height - 2);
    if w.panel == Panel::Changes {
        source_control::toolbar(f, layout, app);
    } else {
        let title = if w.panel == Panel::Files {
            "EXPLORER"
        } else {
            "CONVERSATIONS"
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
    }
    layout.button(
        f,
        cut(strip(a, 1), a.width - 4, 4),
        "↻",
        false,
        Action::Refresh,
    );
    let message = match w.panel {
        Panel::Files => {
            // Separate the tree lines from the resizable pane divider.
            w.files
                .draw_tree(f, cut(body, 1, body.width), app.focus_right);
            for (i, r) in body.rows().enumerate() {
                if w.files.entry_at(i).is_none() {
                    break;
                }
                layout.add(r, Action::Open(i))
            }
            return;
        }
        Panel::Agents if app.offline => "slt offline",
        Panel::Agents => "No sessions",
        Panel::Changes => return source_control::draw(f, layout, app, body),
    };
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
        if let Some(s) = w.sessions.get(i) {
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
                    layout.indicators.session(s, cut(r, 2, 1)).fg(tone),
                    s.name.clone().fg(color).bold(),
                ]),
            );
            session_labels(f, layout, r, 4, s, (tone, state), detail);
            layout.add(r, Action::Open(i));
            link_source(layout, r, s);
            continue;
        } else {
            let rec = &w.history[i - w.sessions.len()];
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
        Page::Terminal(id) => w
            .session(*id)
            .map_or_else(|| format!("#{}", id), |s| format!("> {}", s.label())),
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
fn tabs(f: &mut Frame, layout: &mut Layout, a: Rect, w: &Worktree, pane: Option<usize>) {
    let home = layout.tab_strips.is_empty();
    layout.tab_strips.push((a, pane));
    let palette = theme::get();
    paint(f, a, palette.side);
    let button = if a.width < 27 { 2 } else { 3 };
    let start = if home { button } else { 0 };
    if home {
        layout.button(f, cut(a, 0, button), "⌂", w.active.is_none(), Action::Home);
    }
    let new = pane
        .filter(|&i| Some(i) != w.active)
        .map_or(Action::New, Action::NewIn);
    layout.button(f, cut(a, a.width - button, button), "+", false, new);
    if w.tabs.is_empty() {
        row(
            f,
            cut(a, start + 1, a.width - start - button - 1),
            0,
            "Overview".fg(palette.muted),
        );
        return;
    }
    let (indices, view) = match pane {
        Some(i) => (w.group_tabs(i), &w.tabs[i].view),
        None => ((0..w.tabs.len()).collect(), &w.tab_view),
    };
    let current = pane.or(w.active);
    let selected = indices
        .iter()
        .position(|&i| Some(i) == current)
        .unwrap_or(0);
    let room = a.width - start - button;
    let overflow = indices.len() > 1 && indices.len() * 11 > room as usize;
    let inset = if overflow { button } else { 0 };
    let space = room - 2 * inset;
    let capacity = (space as usize / 11).max(1).min(indices.len());
    let first = view.layout(indices.len(), capacity, selected);
    let limit = (space / capacity as u16).min(24);
    let mut x = start + inset;
    for &index in indices.iter().skip(first).take(capacity) {
        let name = tab_name(w, &w.tabs[index].page);
        let width = (name.width() + 5).clamp(11, 24).min(usize::from(limit)) as u16;
        let r = cut(a, x, width);
        x += width;
        let active = w.active == Some(index);
        let shown = current == Some(index);
        let marked = w.marked.contains(&index);
        if marked {
            paint(f, r, palette.selected);
            row(f, cut(r, 0, 1), 0, "✓".fg(palette.mint));
        } else if active {
            paint(f, r, palette.rule);
            row(f, cut(r, 0, 1), 0, "▎".fg(palette.mint));
        } else if shown {
            paint(f, r, palette.selected)
        }
        let text = cut(r, 1, width.saturating_sub(if shown { 4 } else { 2 }));
        let name = crate::tree::fit(&name, text.width);
        let ink = if active {
            palette.mint
        } else if shown {
            palette.text
        } else {
            palette.muted
        };
        let line = if let Page::Terminal(id) = w.tabs[index].page
            && let Some(session) = w.session(id)
            && matches!(
                session.activity.state,
                Some(State::Working | State::Waiting)
            )
            && let Some(label) = name.strip_prefix("> ")
        {
            let mark = if session.activity.state == Some(State::Waiting) {
                "? ".fg(palette.gold)
            } else {
                format!("{} ", layout.indicators.busy(text, ">")).fg(ink)
            };
            let mut line = layout.indicators.label(
                cut(text, 2, text.width),
                session.activity.state,
                label.to_owned(),
                ink,
            );
            line.spans.insert(0, mark);
            line
        } else {
            Line::from(name.fg(ink))
        };
        row(f, text, 0, if active || shown { line.bold() } else { line });
        layout.add(r, Action::Tab(index));
        if shown {
            let close = if active {
                Action::Close
            } else {
                Action::CloseTab(index)
            };
            layout.button(f, cut(r, width - 3, 3), "×", false, close)
        }
    }
    if overflow {
        let count = indices.len();
        let previous = indices[(selected + count - 1) % count];
        let next = indices[(selected + 1) % count];
        layout.button(
            f,
            cut(a, start, inset),
            "‹",
            false,
            Action::ShowTab(previous),
        );
        layout.button(
            f,
            cut(a, a.width - button - inset, inset),
            "›",
            false,
            Action::ShowTab(next),
        );
    }
}

mod overview;
use overview::overview;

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
            } else {
                let live = match passive {
                    Some(Passive::Terminal(live)) => live,
                    _ => &app.live,
                };
                let obscured = app.settings.is_some()
                    || app.usage_open
                    || app.saved.is_some()
                    || app.menu.is_some()
                    || app.help
                    || app.form.is_some()
                    || app.project.is_some();
                live.draw(f, a, obscured, theme::terminal(&app.preferences))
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

fn help(f: &mut Frame, a: Rect, has_tools: bool) {
    let palette = theme::get();
    let w = a.width.min(61);
    let h = a.height.min(30);
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(ClearOverlay, r);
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
        ("o", "Expand or fold teams in Workspace"),
        ("o / Backspace", "List or tree / fold parent in Changes"),
        ("Enter", "Open or focus the terminal"),
        ("F6 / F7", "Focus workbench / next pane"),
        ("[ ] / Ctrl+W", "Previous, next / close selected tabs"),
        ("Shift click/←→", "Select range · Ctrl or Alt click toggles"),
        ("Right click", "Context menu · Esc dismisses"),
        ("v  /  s  /  u", "Split right, below / unsplit"),
        ("Drag tab", "Reorder or dock at a pane edge"),
        ("Drag border", "Resize a pane or sidebar"),
        ("i", "Browse saved project artifacts"),
        ("e", "Edit the current file"),
        ("Ctrl+←→", "Pan file horizontally · Shift+wheel"),
        ("Ctrl+Shift+G", "Toggle word wrap in a file"),
        (",  /  t", "Settings / switch colours"),
        ("U", "Usage details when available"),
        ("PgUp PgDn", "Scroll file or diff"),
        if has_tools {
            ("n  /  r  /  b", "New shell / refresh / first tool")
        } else {
            ("n  /  r", "New shell / refresh")
        },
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
                keycap(key),
                " ".repeat(15usize.saturating_sub(key.width())).into(),
                action.fg(palette.text),
            ]),
        )
    }
}

fn status_area(f: &mut Frame, layout: &mut Layout, app: &App, bar: Rect, reserved: u16) -> u16 {
    let show = app.show_keys() && bar.width >= 65;
    let start = bar.width - if show { 15 } else { 10 };
    layout.shortcut(
        f,
        cut(bar, start, bar.width),
        if show { "," } else { "" },
        "Settings",
        true,
        Action::Settings,
    );
    if !app.preferences.usage {
        return start;
    }
    let x = reserved.min(start.saturating_sub(5));
    start - usage::badges(f, layout, cut(bar, x, start - x), app.usage)
}

pub fn draw(f: &mut Frame, app: &App) -> Layout {
    draw_at(f, app, Instant::now())
}

pub(crate) fn draw_at(f: &mut Frame, app: &App, now: Instant) -> Layout {
    let elapsed = now.saturating_duration_since(app.motion_start);
    let motion = app.preferences.motion.then(|| {
        Motion::at(elapsed)
            .with_style(app.preferences.activity_style)
            .with_text(app.preferences.text_effect, app.preferences.waiting_effect)
    });
    let mut layout = workbench(f, app, motion);
    if !app.interrupted && layout.screen.width >= 44 && layout.screen.height >= 10 {
        if app.usage_open {
            layout.usage_area = usage::details(f, &mut layout, app.usage);
        }
        if !app.help && app.menu.is_none() {
            app.feedback.draw(f, &layout);
        }
    }
    if layout.indicators.visible(f) {
        layout.next_frame = Some(now + Motion::until_next(elapsed));
    }
    layout
}

fn workbench(f: &mut Frame, app: &App, motion: Option<Motion>) -> Layout {
    let palette = theme::get();
    let a = f.area();
    let mut layout = Layout {
        indicators: Indicators::new(motion),
        screen: a,
        ..Default::default()
    };
    paint(f, a, palette.base);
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
        let bottom = strip(a, a.height - 1);
        paint(f, bottom, palette.rule);
        layout.shortcut(
            f,
            cut(bottom, 0, 9),
            if app.show_keys() { "q" } else { "" },
            "Quit",
            false,
            Action::Quit,
        );
        status_area(f, &mut layout, app, bottom, 10);
        if let Some(e) = &app.error {
            row(f, a, a.height - 2, e.clone().fg(palette.red))
        }
        project_dialog(f, &mut layout, a, app);
        if let Some(dialog) = &app.settings {
            settings::draw(f, &mut layout, app, dialog);
        }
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
    if let (Some(active), Some(root)) = (w.active, &w.dock) {
        layout.geometry.build(root, active, main);
        let compact =
            layout.geometry.panes.len() == 1 && matches!(root, crate::dock::Dock::Split { .. });
        let mut focus = None;
        for i in 0..layout.geometry.panes.len() {
            let pane = layout.geometry.panes[i];
            tabs(
                f,
                &mut layout,
                strip(pane.area, 0),
                w,
                (!compact).then_some(pane.tab),
            );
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
                Page::Terminal(id)
                    if let Some(s) = w.session(*id)
                        && s.label() != s.name =>
                {
                    format!("> {}  ·  {}", s.name, s.label())
                }
                _ => tab_name(w, page),
            };
            layout.body = pane.body();
            content(f, &mut layout, app, pane.tab);
            let crumb = strip(pane.area, 1);
            let multi = layout.geometry.panes.len() > 1;
            if multi && selected {
                paint(f, crumb, palette.selected)
            }
            let detail = if multi || crumb.width < 32 {
                format!(" {name}")
            } else {
                format!("  {}  /  {name}", clean(&w.tree.branch))
            };
            let title = if selected
                && let Page::Terminal(id) = page
                && let Some((session, link)) = &app.reply
                && session == id
                && crumb.width >= 10
            {
                saved::link(f, cut(crumb, crumb.width - 7, 7), " Reply ", link);
                cut(crumb, 0, crumb.width - 7)
            } else if matches!(page, Page::File(_)) {
                let compact = crumb.width < 32;
                let mut end = crumb.width;
                let mut control = |width, label, selected, action| {
                    end = end.saturating_sub(width);
                    let key = if app.show_keys() && label == "Edit" && !compact {
                        "e"
                    } else {
                        ""
                    };
                    layout.shortcut(f, cut(crumb, end, width), key, label, selected, action);
                };
                if compact || !app.show_keys() {
                    control(5, "Edit", true, Action::Edit(pane.tab));
                } else {
                    control(8, "Edit", true, Action::Edit(pane.tab));
                }
                if let Some(file) = app.file_preview(pane.tab) {
                    let wrap = file.view().wrap;
                    control(
                        if compact { 5 } else { 8 },
                        if wrap && !compact { "✓ Wrap" } else { "Wrap" },
                        wrap,
                        Action::Wrap(pane.tab),
                    );
                    if file.max_left() > 0 {
                        let width = if compact { 2 } else { 3 };
                        control(width, "›", false, Action::Pan(pane.tab, 8));
                        control(width, "‹", false, Action::Pan(pane.tab, -8));
                        if file.view().left > 0 && crumb.width >= 48 {
                            let position = format!("Col {}", file.view().left + 1);
                            end -= position.len() as u16 + 1;
                            row(
                                f,
                                cut(crumb, end, position.len() as u16),
                                0,
                                position.fg(palette.mint),
                            );
                        }
                    }
                }
                cut(crumb, 0, end)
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
            if selected {
                focus = Some(layout.body);
            }
        }
        if let Some(body) = focus {
            layout.body = body;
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
            && layout.tab_strip(*p).is_none()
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
        tabs(f, &mut layout, strip(main, 0), w, None);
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
                if layout.tab_strip((r.x, r.y).into()).is_none() {
                    row(f, r, 0, "│".fg(ink))
                }
            }
        }
    }
    let bottom = strip(a, a.height - 1);
    paint(f, bottom, palette.rule);
    let button_end = status_area(f, &mut layout, app, bottom, 32);
    let label;
    let (mode, color) = if app.starting.is_some() || app.pending.is_some() {
        label = format!(
            " {} STARTING ",
            layout.indicators.busy(cut(bottom, 1, 1), " ")
        );
        (label.as_str(), palette.gold)
    } else if app.attached {
        (" Terminal ", palette.mint)
    } else if !w.marked.is_empty() {
        label = format!(" {} selected ", w.marked.len());
        (label.as_str(), palette.mint)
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
        buttons.push(("Enter", "Terminal", Action::Connect))
    }
    if app.wide {
        buttons.push(("Space", "Restore", Action::Wide))
    } else if left == 0 {
        buttons.push(("Tab", "Workspace", Action::Workspace))
    } else if right == 0 {
        buttons.push(("Tab", "Panels", Action::Select(w.panel)));
    }
    buttons.extend([
        ("i", "Saved", Action::Saved),
        ("?", "Keys", Action::Help),
        ("n", "Shell", Action::New),
    ]);
    if let Some(tool) = app.tools.first() {
        buttons.push(("b", tool.name.as_str(), Action::Tool(0)));
    }
    if !app.wide {
        buttons.push(("Space", "Focus", Action::Wide));
    }
    if w.active.is_some()
        && let Some(tree) = &w.dock
    {
        if matches!(tree, crate::dock::Dock::Split { .. }) {
            buttons.push(("u", "Unsplit", Action::Unsplit));
        }
        if w.active.is_some_and(|i| w.group_tabs(i).len() > 1) {
            buttons.push(("v", "Split right", Action::Split(crate::dock::Edge::Right)));
            buttons.push(("s", "Split below", Action::Split(crate::dock::Edge::Bottom)));
        }
    }
    buttons.push(("t", "Theme", Action::Theme));
    // Keep a pointer path back to the host terminal even in a narrow window.
    let show = app.show_keys() && bottom.width >= 65;
    let quit_width = if show { 10 } else { 6 };
    let room = button_end.saturating_sub(quit_width);
    for (key, title, action) in buttons {
        let key_len = if show { key.width() + 3 } else { 0 };
        let len = title.width() + key_len + 2;
        if len > room.saturating_sub(x) as usize {
            break;
        }
        let rect = cut(bottom, x, len as u16);
        layout.shortcut(f, rect, if show { key } else { "" }, title, false, action);
        x += len as u16;
    }
    layout.shortcut(
        f,
        cut(bottom, x, quit_width),
        if show { "q" } else { "" },
        "Quit",
        false,
        Action::Quit,
    );
    if let Some(error) = &app.error {
        let line = strip(main, main.height - 1);
        paint(f, line, palette.rule);
        row(f, line, 0, format!(" {error}").fg(palette.red))
    }
    if let Some(browser) = &app.saved {
        layout.targets.clear();
        saved::draw(f, &mut layout, a, browser);
    }
    if app.help {
        help(f, a, !app.tools.is_empty())
    }
    if let Some(form) = &app.form {
        layout.targets.clear();
        add_dialog(f, &mut layout, a, form);
    }
    project_dialog(f, &mut layout, a, app);
    if let Some(menu) = &app.menu {
        menu.draw(f);
    }
    if let Some(dialog) = &app.settings {
        settings::draw(f, &mut layout, app, dialog);
    }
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
    let height = if matches!(prompt, Prompt::Open(p) if matches!(p.view, View::Folders | View::Review(_)))
    {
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
    f.render_widget(ClearOverlay, dialog);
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
        Prompt::Importing(..) => {
            let line =
                layout
                    .indicators
                    .progress(strip(r, 2), "Adding repositories…", palette.mint);
            row(f, r, 2, line);
        }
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
            layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
            layout.shortcut(
                f,
                cut(bar, bar.width - 14, 14),
                "Enter",
                "Remove",
                true,
                Action::Submit,
            );
        }
        Prompt::Open(p) => {
            let title = match p.view {
                View::Review(_) => "Select repositories",
                View::Searching(_) => "Finding Git repositories",
                View::NewFolder(_) => "New folder",
                View::Edit(_) => "Go to folder",
                View::Folders => "Add to Workspace",
            };
            row(f, r, 0, title.fg(palette.mint).bold());
            layout.shortcut(
                f,
                cut(strip(r, 0), r.width - 10, 10),
                if matches!(p.view, View::Folders) {
                    "Esc"
                } else {
                    ""
                },
                if matches!(p.view, View::Folders) {
                    "Close"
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
                    layout.button(f, cut(nav, 0, 7), "← Up", false, button(C::Up));
                    layout.shortcut(f, cut(nav, 8, 7), "h", "Home", false, button(C::Home));
                    layout.shortcut(
                        f,
                        cut(nav, 16, 10),
                        ".",
                        "Hidden",
                        p.hidden,
                        button(C::Hidden),
                    );
                    layout.shortcut(f, cut(nav, 27, 12), "F2", "Path", false, button(C::Edit));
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
                    row(
                        f,
                        note,
                        0,
                        Line::from(vec![
                            keycap("Enter"),
                            " Open   ".fg(palette.muted),
                            keycap("Backspace"),
                            " Up".fg(palette.muted),
                        ]),
                    );
                    if !p.folders.is_empty() {
                        let pos = format!("{}/{}", p.index + 1, p.folders.len());
                        row(
                            f,
                            note,
                            0,
                            Line::from(pos).right_aligned().fg(palette.muted),
                        );
                    }
                    // Three equal actions fit in one row down to the minimum window.
                    let width = (bar.width - 2) / 3;
                    let actions = [
                        ("a", "Add folder", Action::Submit),
                        ("n", "New folder", button(C::NewFolder)),
                        ("s", "Find repos", button(C::Scan)),
                    ];
                    for (slot, (key, label, action)) in actions.into_iter().enumerate() {
                        let x = [0, (bar.width - width) / 2, bar.width - width][slot];
                        let area = cut(bar, x, width);
                        paint(f, area, palette.base);
                        layout.shortcut(f, area, key, label, slot == 0, action);
                    }
                }
                View::Edit(text) | View::NewFolder(text) => {
                    let create = matches!(p.view, View::NewFolder(_));
                    let input = strip(r, 4);
                    let hint = if create {
                        "Name of the new folder"
                    } else {
                        "Path · absolute, relative or ~/"
                    };
                    row(f, r, 3, hint.fg(palette.muted));
                    paint(f, input, palette.base);
                    let value = tail(text, input.width - 1);
                    f.set_cursor_position((input.x + value.width() as u16, input.y));
                    row(f, input, 0, value.fg(palette.text));
                    if create {
                        row(
                            f,
                            note,
                            0,
                            "Adds an empty folder to Workspace.".fg(palette.muted),
                        );
                    }
                    layout.shortcut(f, cut(bar, 0, 12), "Esc", "Back", false, button(C::Back));
                    layout.shortcut(
                        f,
                        cut(bar, r.width - 22, 22),
                        "Enter",
                        if create { "Create & add" } else { "Go" },
                        true,
                        Action::Submit,
                    );
                }
                View::Searching(_) => {
                    let line = layout.indicators.progress(
                        strip(r, 3),
                        "Searching subfolders…",
                        palette.text,
                    );
                    row(f, r, 3, line);
                    layout.shortcut(f, cut(bar, 0, 14), "Esc", "Stop", true, button(C::Back));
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
                        layout.shortcut(
                            f,
                            cut(strip(r, 2), r.width - 15, 15),
                            "a",
                            if n == available {
                                "Clear all"
                            } else {
                                "Select all"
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
                    layout.shortcut(f, cut(bar, 0, 12), "Esc", "Back", false, button(C::Back));
                    if available == 0 && !rows.is_empty() {
                        row(
                            f,
                            note,
                            0,
                            "All repositories already added.".fg(palette.muted),
                        );
                    } else if available > 0 {
                        row(
                            f,
                            note,
                            0,
                            Line::from(vec![
                                keycap("Space"),
                                " Toggle selection".fg(palette.muted),
                            ]),
                        );
                    }
                    if n > 0 {
                        layout.shortcut(
                            f,
                            cut(bar, r.width - 20, 20),
                            "Enter",
                            &format!("Add {n}"),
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
    f.render_widget(ClearOverlay, r);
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
    row(f, toggle, 0, Line::from(keycap("F2")).right_aligned());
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
    let hint: Line = if let Some(err) = &form.error {
        err.clone().fg(palette.red).into()
    } else if form.busy() {
        layout
            .indicators
            .progress(message, "Creating worktree…", palette.blue)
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
    }
}
