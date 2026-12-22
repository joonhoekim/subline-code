//! A session. The active tab is the live connection, others are previews.
use super::{Page, Saved};
use crate::{
    App, Worktree,
    panes::Passive,
    sessions::Session,
    theme,
    ui::{self, Layout, cut, row, tcp_label},
};
use ratatui::{Frame, layout::Rect, style::Stylize};
use std::time::Instant;
use unicode_width::UnicodeWidthStr;

pub fn title(w: &Worktree, id: u64) -> String {
    w.session(id)
        .map_or_else(|| format!("#{id}"), |s| format!("> {}", s.label()))
}

pub fn heading(w: &Worktree, id: u64) -> String {
    match w.session(id) {
        Some(s) if s.label() != s.name => format!("> {}  ·  {}", s.name, s.label()),
        _ => title(w, id),
    }
}

pub fn draw(f: &mut Frame, app: &App, index: usize, id: u64, a: Rect) {
    let palette = theme::get();
    let w = app.current();
    let passive = app.passive.get(&index);
    if w.session(id).is_none() {
        let text = match app.offline {
            true => "The session daemon does not answer. Its sessions may have ended.",
            false => "This session is gone. Choose another one in Agents.",
        };
        let room = usize::from(a.width.saturating_sub(4)).max(1);
        for (i, line) in crate::ui::ask::wrap(text, room).iter().enumerate() {
            row(f, a, 1 + i as u16, format!("  {line}").fg(palette.muted));
        }
    } else {
        let live = match passive {
            Some(Passive::Terminal(live)) => live,
            _ => &app.live,
        };
        live.draw(
            f,
            a,
            app.overlay.is_open(),
            theme::terminal(&app.preferences),
        );
        if app.attached && app.current().active == Some(index) && !app.overlay.is_open() {
            app.links.draw(f, a, live.top(a.height));
        }
    }
}

pub fn controls(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    index: usize,
    id: u64,
    crumb: Rect,
) -> Rect {
    let crumb = marks(f, app, index, id, crumb);
    crate::app::room::controls(f, layout, app, id, crumb)
}

/// A link of the last reply, or the ports the session listens on.
fn marks(f: &mut Frame, app: &App, index: usize, id: u64, crumb: Rect) -> Rect {
    let w = app.current();
    if w.active == Some(index)
        && let Some((session, link)) = &app.reply.link
        && *session == id
        && crumb.width >= 10
    {
        let button = cut(crumb, crumb.width - 7, 7);
        ui::saved::link(f, button, " Reply ", link);
        return cut(crumb, 0, crumb.width - 7);
    }
    let Some(s) = w.session(id) else { return crumb };
    if s.ports.is_empty() || crumb.width < 20 {
        return crumb;
    }
    let label = tcp_label(&s.ports, crumb.width - 10);
    let width = label.width() as u16;
    row(
        f,
        cut(crumb, crumb.width - width, width),
        0,
        label.fg(theme::get().blue),
    );
    cut(crumb, 0, crumb.width - width - 1)
}

pub fn scroll(app: &mut App, index: usize, delta: i32) {
    let history = if app.current().active == Some(index) {
        if app.attached {
            return;
        }
        app.live.history()
    } else if let Some(Passive::Terminal(live)) = app.passive.get(&index) {
        live.history()
    } else {
        return;
    };
    let tab = &mut app.current_mut().tabs[index];
    let top = tab.top.saturating_add_signed(-(delta as isize));
    tab.top = top.min(history);
    app.preview_at = Instant::now();
}

/// Saved with the key the session was born with. Its number alone could name
/// a different program after a restart.
pub fn save(w: &Worktree, id: u64) -> Option<Saved> {
    let identity = w
        .session(id)
        .and_then(|s| s.identity.as_ref())
        .or_else(|| w.disconnected.get(&id)?.as_ref())
        .filter(|s| !s.is_empty())?;
    Some(Saved::Terminal {
        id,
        identity: identity.clone(),
    })
}

pub fn restore(w: &mut Worktree, sessions: &[Session], id: u64, identity: &str) -> Option<Page> {
    let session = sessions.iter().find(|s| s.id == id)?;
    if identity.is_empty() || session.identity.as_deref() != Some(identity) {
        return None;
    }
    w.restored.insert(id, identity.to_owned());
    Some(Page::Terminal(id))
}
