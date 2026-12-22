//! Local usage snapshots. Only the displayed percentages and reset times persist.
mod rollout;

use crate::{
    Action, App,
    overlay::{Flow, Overlay},
    state_file::{Directory, StateFile},
    ui::{self, Layout},
};
use crossterm::event::{Event, KeyCode as Key, MouseButton, MouseEventKind};
use ratatui::Frame;
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub used: u8,
    pub reset: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    pub short: Option<Window>,
    pub week: Option<Window>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub codex: Limits,
    pub claude: Limits,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn window(used: f64, reset: u64, now: u64) -> Option<Window> {
    ((0.0..=100.0).contains(&used) && reset > now).then(|| Window {
        used: used.round() as u8,
        reset,
    })
}

pub fn start() -> mpsc::Receiver<Usage> {
    let (tx, rx) = mpsc::sync_channel(1);
    if env::var_os("SLC_USAGE").is_some_and(|v| v == "0") {
        return rx;
    }
    let home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".codex")))
        .filter(|dir| dir.is_absolute());
    let state = crate::tasks::state_dir().ok();
    thread::spawn(move || {
        loop {
            let time = now();
            let snapshot = Usage {
                codex: home
                    .as_deref()
                    .and_then(|p| rollout::read(p, time))
                    .unwrap_or_default(),
                claude: state
                    .as_deref()
                    .and_then(|p| cached(p, time))
                    .unwrap_or_default(),
            };
            if tx.send(snapshot).is_err() {
                break;
            }
            thread::sleep(Duration::from_secs(30));
        }
    });
    rx
}

const CACHE: StateFile = StateFile {
    name: "claude-usage",
    label: "Usage",
    limit: 1024,
};

fn limits(json: &Value, now: u64) -> Limits {
    let parse = |w: &Value| {
        window(
            w["used_percentage"].as_f64()?,
            w["resets_at"].as_u64()?,
            now,
        )
    };
    Limits {
        short: parse(&json["five_hour"]),
        week: parse(&json["seven_day"]),
    }
}

fn cached(dir: &Path, now: u64) -> Option<Limits> {
    let data: Value = serde_json::from_slice(&CACHE.read(dir).ok()??).ok()?;
    Some(limits(&data, now))
}

pub fn status_line() -> io::Result<()> {
    use io::IsTerminal;
    if io::stdin().is_terminal() {
        return Err(io::Error::other("Expected status line JSON on stdin"));
    }
    let dir = crate::tasks::state_dir().map_err(io::Error::other)?;
    record(io::stdin().lock(), &dir, now())
}

fn record(input: impl Read, dir: &Path, time: u64) -> io::Result<()> {
    let payload: Value = serde_json::from_reader(input.take(256 * 1024))
        .map_err(|_| io::Error::other("Invalid status line JSON"))?;
    keep_size(&payload, dir)?;
    let current = limits(&payload["rate_limits"], time);
    if current == Limits::default() || cached(dir, time) == Some(current) {
        return Ok(());
    }
    let dir = Directory::private(dir)?;
    let encode = |w: Window| json!({"used_percentage": w.used, "resets_at": w.reset});
    let data =
        json!({"five_hour": current.short.map(encode), "seven_day": current.week.map(encode)});
    CACHE.write(&dir, &serde_json::to_vec(&data)?)
}

/// How many tokens fit into the context of the last conversations, by their
/// IDs. Only the status line tells it.
const SIZES: StateFile = StateFile {
    name: "claude-context",
    label: "Context",
    limit: 16 * 1024,
};
/// How many conversations are kept.
const KEPT: usize = 100;

/// The newest last.
fn sizes(dir: &Path) -> Vec<(String, u64)> {
    let bytes = SIZES.read(dir).ok().flatten();
    bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn context_sizes(dir: &Path) -> std::collections::HashMap<String, u64> {
    sizes(dir).into_iter().collect()
}

fn keep_size(payload: &Value, dir: &Path) -> io::Result<()> {
    let size = payload["context_window"]["context_window_size"].as_u64();
    let id = payload["session_id"].as_str().filter(|id| {
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
        (1..=64).contains(&id.len()) && id.bytes().all(plain)
    });
    let (Some(size), Some(id)) = (size.filter(|s| *s > 0), id) else {
        return Ok(());
    };
    let same = |all: &[(String, u64)]| all.iter().any(|(i, s)| i == id && *s == size);
    if same(&sizes(dir)) {
        return Ok(());
    }
    let dir = Directory::private(dir)?.lock()?;
    let mut all = sizes(dir.path());
    all.retain(|(i, _)| i != id);
    all.push((id.to_owned(), size));
    all.drain(..all.len().saturating_sub(KEPT));
    SIZES.write(&dir, &serde_json::to_vec(&all)?)
}

/// The reset schedule above the status bar.
pub struct Details;

impl Overlay for Details {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App) {
        layout.usage_area = ui::usage::details(f, layout, app.usage);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let close = match event {
            Event::Key(k) => {
                matches!(k.code, Key::Esc | Key::Enter)
                    || crate::app::command::general::USAGE.shortcut().pressed(&k)
            }
            Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                let at = (m.column, m.row).into();
                !app.layout.usage_area.contains(at) || app.layout.hit(at) == Some(Action::Usage)
            }
            _ => false,
        };
        Ok(if close { Flow::Close } else { Flow::Stay })
    }
}

#[cfg(test)]
mod window_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn status_line_keeps_only_valid_windows_and_expires_them_independently() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let input = br#"{"cwd":"private","context_window":{"used_percentage":13},"rate_limits":{"five_hour":{"used_percentage":0,"resets_at":120},"seven_day":{"used_percentage":82.7,"resets_at":200,"extra":"private"}}}"#;
        record(&input[..], &dir, 100).unwrap();
        let data = fs::read_to_string(dir.join(CACHE.name)).unwrap();
        assert!(!data.contains("private"));
        let both = cached(&dir, 100).unwrap();
        assert_eq!(both.short.unwrap().used, 0);
        assert_eq!(both.week.unwrap().used, 83);
        assert_eq!(cached(&dir, 120).unwrap().short, None);
        assert_eq!(cached(&dir, 120).unwrap().week, both.week);
        assert_eq!(cached(&dir, 200), Some(Limits::default()));
    }

    #[test]
    fn the_size_of_a_context_is_kept_for_the_last_conversations() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let tell = |id: &str, size: u64| {
            let input = json!({"session_id": id, "cwd": "private",
                "context_window": {"context_window_size": size, "used_percentage": 3}});
            record(input.to_string().as_bytes(), &dir, 100).unwrap();
        };
        tell("a", 200_000);
        tell("a", 1_000_000);
        tell("../b", 5);
        tell("c", 0);
        assert_eq!(sizes(&dir), [("a".to_owned(), 1_000_000)]);
        for i in 0..KEPT {
            tell(&format!("id-{i}"), 1);
        }
        assert_eq!(sizes(&dir).len(), KEPT);
        assert!(!context_sizes(&dir).contains_key("a"));
    }

    #[test]
    fn invalid_or_missing_limits_do_not_create_a_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("state");
        let input = br#"{"rate_limits":{"five_hour":{"used_percentage":101,"resets_at":200},"seven_day":{"used_percentage":12}}}"#;
        record(&input[..], &dir, 100).unwrap();
        record(&b"{}"[..], &dir, 100).unwrap();
        assert!(!dir.exists());
    }
}
