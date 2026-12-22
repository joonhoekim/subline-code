//! An earlier conversation of an agent whose session is gone.
use super::Page;
use crate::{
    Action, App,
    agents::resume,
    app::{AgentAction, ReadAction, command},
    sessions::clean,
    theme,
    ui::{Layout, cut, row},
};
use ratatui::{Frame, layout::Rect, style::Stylize};
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub session: String,
    pub transcript: Option<String>,
    /// The command line it reported. Read for its parts and never run.
    pub resume: Option<String>,
    /// The folder it worked in.
    pub cwd: Option<String>,
    pub at: u64,
}

/// The button when the agent will ask nothing, from the longest to the shortest.
const UNASKED: [&str; 3] = [
    "Resume · NEVER ASKS PERMISSION",
    "Resume · NEVER ASKS",
    "NEVER ASKS",
];

pub fn title(record: &Record) -> String {
    format!("○ {}", record.session)
}

pub fn controls(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, line: Rect) -> Rect {
    let Some(Page::Conversation(record)) = app.current().tabs.get(index).map(|t| &t.page) else {
        return line;
    };
    let wanted = record.conversation();
    let alive = wanted.is_some_and(|w| resume::alive(&app.reports, &w).is_some());
    let titles: &[&str] = match alive {
        true => &["Go to session"],
        false if app.resumes_unasked(record) => &UNASKED,
        false => &["Resume"],
    };
    let fits = |title: &&&str| title.width() as u16 + 2 <= line.width;
    let title = *titles
        .iter()
        .find(fits)
        .unwrap_or(&titles[titles.len() - 1]);
    let key = if app.show_keys() && line.width >= 40 {
        command::agents::RESUME.key()
    } else {
        String::new()
    };
    let extra = if key.is_empty() { 2 } else { key.width() + 3 };
    let width = (title.width() + extra) as u16;
    let button = cut(line, line.width.saturating_sub(width), width);
    let action = Action::Agents(AgentAction::Resume(index));
    layout.shortcut(f, button, &key, title, true, action);
    let mut end = line.width.saturating_sub(width + 1);
    if record.readable().is_some() && line.width >= 40 {
        for (title, act) in [
            ("›", ReadAction::User(false)),
            ("‹", ReadAction::User(true)),
            ("Copy", ReadAction::Copy(None)),
            ("Find", ReadAction::Search),
            ("Hand off", ReadAction::HandOff),
        ] {
            // These act on the active tab.
            if app.current().active != Some(index) {
                break;
            }
            let width = title.chars().count() as u16 + 2;
            if end < width + 12 {
                break;
            }
            end = end.saturating_sub(width);
            layout.button(f, cut(line, end, width), title, false, Action::Read(act));
        }
    }
    cut(line, 0, end)
}

pub fn scroll(app: &mut App, record: &Record, delta: i32) {
    let view = record.readable();
    if let Some(view) = view.and_then(|(path, _)| app.transcripts.get_mut(&path)) {
        view.scroll(delta);
    }
}

pub fn draw(f: &mut Frame, layout: &mut Layout, app: &App, index: usize, rec: &Record, a: Rect) {
    if let Some((path, _)) = rec.readable() {
        match app.transcripts.get(&path) {
            Some(view) => view.draw(f, layout, a, index),
            None => row(f, a, 1, "  Reading…".fg(theme::get().muted)),
        }
        return;
    }
    let palette = theme::get();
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
    let folder = rec.cwd.as_deref().unwrap_or("Not reported");
    row(f, a, 5, "  Folder".fg(palette.mint));
    row(f, a, 6, format!("  {}", clean(folder)).fg(palette.text));
    row(f, a, 8, "  Transcript path".fg(palette.mint));
    row(
        f,
        a,
        9,
        format!(
            "  {}",
            clean(rec.transcript.as_deref().unwrap_or("Unavailable"))
        )
        .fg(palette.text),
    );
}
