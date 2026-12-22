use crate::app::{
    AgentAction, ChangeAction, Command, DecisionAction, ExplorerAction, FileAction, ForgeAction,
    IncomingAction, ListingAction, PastAction, ProjectAction, ResourceAction, SearchAction,
    SessionAction, TabAction, ViewAction, WorktreeAction, command,
};
use crate::{
    Action, App,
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
use unicode_width::UnicodeWidthStr;

pub(crate) use controls::keycap;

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

pub(crate) fn tcp_label(ports: &[u16], width: u16) -> String {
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
        layout.add(
            target,
            Action::Sessions(SessionAction::Open(s.activity.source.0)),
        );
    }
}

pub(crate) fn label(path: &Path) -> String {
    clean(
        &path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy(),
    )
}
pub(crate) fn paint(f: &mut Frame, a: Rect, bg: Color) {
    let palette = theme::get();
    f.render_widget(Block::new().fg(palette.text).bg(bg), a)
}
pub(crate) fn row<'a>(f: &mut Frame, a: Rect, n: u16, line: impl Into<Line<'a>>) {
    if n < a.height {
        f.render_widget(line.into(), Rect::new(a.x, a.y + n, a.width, 1))
    }
}
pub(crate) fn inset(a: Rect, x: u16, y: u16) -> Rect {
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
    pub fn add(&mut self, a: Rect, action: Action) {
        self.targets.push((a, action))
    }
}
pub(crate) fn strip(a: Rect, n: u16) -> Rect {
    Rect::new(a.x, a.y + n, a.width, 1)
}
pub(crate) fn cut(a: Rect, x: u16, w: u16) -> Rect {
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
pub(crate) use ask::wrap;
pub(crate) use controls::{Feedback, tint};
use motion::Indicators;
pub(crate) use overlay::ClearOverlay;
pub(crate) mod add;
pub(crate) mod ask;
pub(crate) mod automations;
mod branch;
pub(crate) mod card;
pub(crate) mod confirm;
pub(crate) mod document;
mod help;
pub(crate) mod project_settings;
pub(crate) mod projects;
pub(crate) mod prompt;
pub(crate) mod pulls;
pub(crate) mod saved;
pub(crate) mod settings;
mod sidebar;
mod source_control;
mod staging;
pub(crate) mod usage;
pub(crate) use help::Help;

/// Buttons beside the title of the Files panel. Returns what is left for the
/// title, nothing when it would be cut.
fn files_toolbar(f: &mut Frame, layout: &mut Layout, line: Rect, copying: bool) -> Rect {
    // Only one change runs at a time, so a new file has to wait anyway.
    let (label, action) = if copying {
        ("Stop", ExplorerAction::Stop)
    } else {
        ("New", ExplorerAction::New)
    };
    let buttons = [
        ("Search", Action::Search(SearchAction::Show)),
        ("Open", Action::Files(FileAction::Open)),
        (label, Action::Explorer(action)),
    ];
    // The title tells how far the copy is, and needs their room.
    let skipped = if copying { 2 } else { 0 };
    let mut end = line.width.saturating_sub(4);
    for (label, action) in buttons.into_iter().skip(skipped) {
        let width = label.len() as u16 + 2;
        end = end.saturating_sub(width);
        layout.button(f, cut(line, end, width), label, false, action);
    }
    cut(line, 0, if end > 10 { end } else { 0 })
}

/// The way from the sessions of the worktree to every conversation.
fn agents_toolbar(f: &mut Frame, layout: &mut Layout, line: Rect) -> Rect {
    let end = line.width.saturating_sub(4 + 8);
    let action = Action::Past(PastAction::Search);
    layout.button(f, cut(line, end, 8), "Search", false, action);
    cut(line, 0, if end > 15 { end } else { 0 })
}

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
            command::view::PANELS[i].key()
        } else {
            String::new()
        };
        layout.shortcut(
            f,
            slot,
            &key,
            title,
            w.panel == panel,
            Action::View(ViewAction::Select(panel)),
        );
    }
    let body = Rect::new(a.x, a.y + 2, a.width, a.height - 2);
    if w.panel == Panel::Changes {
        source_control::toolbar(f, layout, app);
    } else {
        let mut line = strip(a, 1);
        let title = if w.panel == Panel::Files {
            line = files_toolbar(f, layout, line, app.explorer.stops());
            app.explorer.progress().unwrap_or("EXPLORER".into())
        } else {
            line = agents_toolbar(f, layout, line);
            "CONVERSATIONS".into()
        };
        row(
            f,
            line,
            0,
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
        Action::Worktrees(WorktreeAction::Refresh),
    );
    let message = match w.panel {
        Panel::Files => {
            // Separate the tree lines from the resizable pane divider.
            w.files
                .draw_tree(f, cut(body, 1, body.width), app.focus_right, w.marks());
            for (i, r) in body.rows().enumerate() {
                if w.files.entry_at(i).is_none() {
                    break;
                }
                layout.add(r, Action::View(ViewAction::Open(i)))
            }
            return;
        }
        Panel::Agents if app.offline => "No session daemon",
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
            layout.add(r, Action::View(ViewAction::Open(i)));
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
                .map(|p| crate::sessions::clean(&label(Path::new(p))))
                .unwrap_or_else(|| format!("#{}", rec.at));
            row(f, r, 1, format!("    {name}").fg(palette.muted))
        }
        layout.add(r, Action::View(ViewAction::Open(i)))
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
        layout.button(
            f,
            cut(a, 0, button),
            "⌂",
            w.active.is_none(),
            Action::View(ViewAction::Home),
        );
    }
    let new = pane
        .filter(|&i| Some(i) != w.active)
        .map_or(Action::Agents(AgentAction::Launch), |i| {
            Action::Agents(AgentAction::LaunchIn(i))
        });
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
        let name = w.tab_title(index);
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
        } else if w.tabs[index].preview {
            row(f, cut(r, 0, 1), 0, "•".fg(palette.gold));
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
        layout.add(r, Action::Tabs(TabAction::Select(index)));
        if w.tabs[index].pinned {
            let at = width - if shown { 2 } else { 1 };
            let ink = if shown { palette.text } else { palette.muted };
            row(f, cut(r, at, 1), 0, "◆".fg(ink));
        } else if shown {
            let close = if active {
                Action::Tabs(TabAction::CloseActive)
            } else {
                Action::Tabs(TabAction::Close(index))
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
            Action::Tabs(TabAction::Show(previous)),
        );
        layout.button(
            f,
            cut(a, a.width - button - inset, inset),
            "›",
            false,
            Action::Tabs(TabAction::Show(next)),
        );
    }
}

mod overview;
use overview::overview;

fn content(f: &mut Frame, layout: &mut Layout, app: &App, index: usize) {
    if let Some(Passive::Error(err)) = app.passive.get(&index) {
        row(f, layout.body, 0, err.clone().fg(theme::get().red));
        return;
    }
    app.current().tabs[index].page.draw(f, layout, app, index)
}

fn status_area(f: &mut Frame, layout: &mut Layout, app: &App, bar: Rect, reserved: u16) -> u16 {
    let show = app.show_keys() && bar.width >= 65;
    let key = if show {
        command::general::SETTINGS.key()
    } else {
        String::new()
    };
    let start = bar.width - if show { 14 + key.width() as u16 } else { 10 };
    layout.shortcut(
        f,
        cut(bar, start, bar.width),
        &key,
        "Settings",
        true,
        Action::Settings,
    );
    let start = resources_mark(f, layout, app, bar, start, reserved);
    if !app.preferences.usage {
        return start;
    }
    let x = reserved.min(start.saturating_sub(5));
    start - usage::badges(f, layout, cut(bar, x, start - x), app.usage)
}

/// A shortage of memory or disk comes before the usage limits. Returns where
/// it begins.
fn resources_mark(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    bar: Rect,
    end: u16,
    reserved: u16,
) -> u16 {
    let Some(mark) = app.resources.alerts.mark() else {
        return end;
    };
    if app.trees.is_empty() {
        return end;
    }
    let room = end.saturating_sub(reserved.min(18));
    let mark = if mark.width() + 2 <= room.into() {
        mark
    } else {
        "!".into()
    };
    let start = end.saturating_sub(mark.width() as u16 + 2);
    let area = cut(bar, start, end - start);
    row(
        f,
        area,
        0,
        Line::from(mark.fg(theme::get().gold).bold()).centered(),
    );
    layout.add(area, Action::Resources(ResourceAction::Show));
    start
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
        if let Some(overlay) = app.overlay.current() {
            overlay.draw(f, &mut layout, app);
        }
        if !app.overlay.has(|o| o.hides_feedback()) {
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
        let why = match app.offline {
            true => "The session daemon does not answer.",
            false => "The session or its project is gone.",
        };
        row(f, a, 0, "Terminal input stopped".fg(palette.gold));
        row(f, a, 2, why.fg(palette.text));
        row(
            f,
            a,
            3,
            "Click or press Esc for the workbench.".fg(palette.mint),
        );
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
            Action::Projects(ProjectAction::Open),
        );
        let bottom = strip(a, a.height - 1);
        paint(f, bottom, palette.rule);
        layout.shortcut(
            f,
            cut(bottom, 0, 9),
            &if app.show_keys() {
                command::general::QUIT.key()
            } else {
                String::new()
            },
            "Quit",
            false,
            Action::Quit,
        );
        status_area(f, &mut layout, app, bottom, 10);
        if let Some(e) = &app.error {
            row(f, a, a.height - 2, e.clone().fg(palette.red))
        }
        return layout;
    }
    let both = a.width >= 100;
    let full = app.wide || (a.width < 74 && (app.attached || app.is_writing()));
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
            let name = page.heading(w);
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
            let title = page.controls(f, &mut layout, app, pane.tab, crumb);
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
    } else if app.is_writing() {
        (" Message ", palette.mint)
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
    if app.board.count() > 0 {
        // Before all others and in its own colour, so that it stays in a
        // narrow window.
        let title = format!(" {} for you ", app.board.count());
        let area = cut(bottom, x, title.width() as u16);
        row(f, area, 0, title.fg(palette.base).bg(palette.gold).bold());
        layout.add(area, Action::Decisions(DecisionAction::First));
        x += area.width;
    }
    // Links are looked for in a focused terminal only.
    if app.attached && !app.overlay.is_open() {
        crate::live::take_paths(f, bottom);
    }
    if let Some(notice) = &app.incoming.notice {
        let room = button_end.saturating_sub(x + 6).min(bottom.width / 2);
        let label = crate::tree::fit(&format!("↗ {}", notice.label), room.saturating_sub(5));
        let width = label.width() as u16 + 2;
        if room >= 8 {
            let show = Action::Incoming(IncomingAction::Show);
            layout.button(f, cut(bottom, x, width), &label, true, show);
            let dismiss = Action::Incoming(IncomingAction::Dismiss);
            layout.button(f, cut(bottom, x + width, 3), "×", false, dismiss);
            x += width + 3;
        }
    }
    let mut buttons = vec![];
    if !app.attached && app.terminal().is_some() {
        let connect = Action::Sessions(SessionAction::Connect);
        buttons.push((command::view::ENTER.key(), "Terminal", connect))
    }
    if !app.wide && left == 0 {
        let show = Action::View(ViewAction::Workspace);
        buttons.push((command::view::SIDEBAR.key(), "Workspace", show))
    } else if !app.wide && right == 0 {
        let show = Action::View(ViewAction::Select(w.panel));
        buttons.push((command::view::SIDEBAR.key(), "Panels", show));
    }
    let mut offer = |command: &Command, title| {
        if (command.available)(app)
            && let Some(action) = (command.action)(app)
        {
            buttons.push((command.key(), title, action));
        }
    };
    // What is used many times a day. Jump and the menu of the tab strip have the
    // rest.
    offer(&crate::jump::OPEN, "Jump");
    if app.wide {
        offer(&command::view::WIDE, "Restore");
    }
    let before = app.before.of(&w.tree.root).count();
    let before = format!("{before} from before");
    offer(&command::before::SHOW, &before);
    offer(&command::general::HELP, "Keys");
    offer(&command::agents::LAUNCH, "New");
    offer(&command::quick::QUICK, "Quick");
    offer(&command::search::SHOW, "Search");
    if !app.wide {
        offer(&command::view::WIDE, "Focus");
    }
    for command in [
        &command::tabs::UNSPLIT,
        &command::tabs::SPLIT_RIGHT,
        &command::tabs::SPLIT_BELOW,
    ] {
        offer(command, command.name);
    }
    offer(&command::resources::SHOW, "Resources");
    // Keep a pointer path back to the host terminal even in a narrow window.
    let show = app.show_keys() && bottom.width >= 65;
    let quit = if show {
        command::general::QUIT.key()
    } else {
        String::new()
    };
    let quit_width = if show { 9 + quit.width() as u16 } else { 6 };
    let room = button_end.saturating_sub(quit_width);
    for (key, title, action) in buttons {
        let key_len = if show { key.width() + 3 } else { 0 };
        let len = title.width() + key_len + 2;
        if len > room.saturating_sub(x) as usize {
            // A shorter one behind it may still fit, such as Jump.
            continue;
        }
        let rect = cut(bottom, x, len as u16);
        layout.shortcut(f, rect, if show { &key } else { "" }, title, false, action);
        x += len as u16;
    }
    layout.shortcut(
        f,
        cut(bottom, x, quit_width),
        &quit,
        "Quit",
        false,
        Action::Quit,
    );
    if let Some(error) = &app.error {
        // The end of a message often says what to do.
        let lines = ask::wrap(
            &crate::advice::with(error),
            usize::from(main.width.saturating_sub(2)).max(1),
        );
        let height = (lines.len() as u16).min((main.height / 2).max(1));
        for (i, text) in lines.iter().take(height.into()).enumerate() {
            let line = strip(main, main.height - height + i as u16);
            paint(f, line, palette.rule);
            row(f, line, 0, format!(" {text}").fg(palette.red))
        }
    }
    layout
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    fn shown(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn a_long_error_shows_its_end_which_says_what_to_do() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        let error = "The folder of the worktree cannot be read any more. Mount the disk again";
        app.error = Some(error.into());
        for (width, height) in [(120, 36), (80, 24), (44, 10)] {
            let screen = shown(&mut app, width, height);
            for word in error.split(' ') {
                assert!(screen.contains(word), "{width}: {word}\n{screen}");
            }
        }
    }

    #[test]
    fn the_status_bar_has_room_for_all_its_buttons() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        for shortcuts in [false, true] {
            app.preferences.shortcuts = shortcuts;
            let screen = shown(&mut app, 120, 36);
            let bar = screen.lines().last().unwrap();
            for name in [
                "Jump",
                "Keys",
                "New",
                "Quick",
                "Search",
                "Focus",
                "Resources",
            ] {
                assert!(bar.contains(name), "{name}: {bar}");
            }
        }
    }

    #[test]
    fn the_smallest_window_offers_the_jump_list() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        app.current_mut().open(Page::Terminal(7));
        assert!(shown(&mut app, 44, 10).contains(" Jump "));
    }

    #[test]
    fn a_lost_daemon_is_named() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        app.offline = true;
        app.interrupted = true;
        assert!(shown(&mut app, 44, 10).contains("The session daemon does not answer."));
        app.interrupted = false;
        app.current_mut().open(Page::Terminal(7));
        app.current_mut().panel = Panel::Agents;
        let screen = shown(&mut app, 80, 24);
        let wide = shown(&mut app, 120, 36);
        assert!(wide.contains("No session daemon"), "{wide}");
        for part in ["The session daemon", "have ended"] {
            assert!(screen.contains(part), "{part}: {screen}");
        }
    }
}
