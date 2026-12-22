//! An earlier conversation of an agent whose session is gone.
use crate::{theme, ui::row};
use ratatui::{Frame, layout::Rect, style::Stylize};

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub session: String,
    pub transcript: Option<String>,
    pub at: u64,
}

pub fn title(record: &Record) -> String {
    format!("○ {}", record.session)
}

pub fn draw(f: &mut Frame, rec: &Record, a: Rect) {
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
    row(f, a, 5, "  Transcript path".fg(palette.mint));
    row(
        f,
        a,
        6,
        format!("  {}", rec.transcript.as_deref().unwrap_or("Unavailable")).fg(palette.text),
    );
}
