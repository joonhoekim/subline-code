//! Browse only the snapshots explicitly saved for this project.
use crate::keys::artifact;
use crate::{
    Action, App, artifacts, context_menu, live,
    overlay::{Flow, Overlay},
    sessions::clean,
    ui::{self, Layout},
    widgets::{List, TextField},
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use crossterm::event::{Event, KeyCode as Key, KeyModifiers as Mod, MouseButton, MouseEventKind};
use ratatui::Frame;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};
use subline_core::artifacts::{Entry, Library};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Row(usize),
    Back,
    Copy,
    Parent,
    Refresh,
    Close,
}

pub struct Browser {
    library: Library,
    project: PathBuf,
    pub query: TextField,
    pub entries: Vec<Entry>,
    pub list: List,
    pub detail: Option<Detail>,
    pub message: String,
}

pub struct Detail {
    pub entry: Entry,
    pub link: Option<String>,
    pub text: String,
    pub offset: u16,
    pub max_offset: std::cell::Cell<u16>,
}

// Re-serializing a Value can round numbers and discard repeated keys. Change
// only whitespace outside strings, and bound the expansion from indentation.
fn pretty_json(text: &str, limit: usize) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut result = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c.is_ascii_whitespace() {
            continue;
        }
        let after_open = result.ends_with(['[', '{']);
        let closing = matches!(c, ']' | '}');
        if closing {
            depth = depth.checked_sub(1)?;
        }
        // Leave empty arrays and objects on one line.
        if after_open != closing || result.ends_with(',') {
            if result.len() + 1 + depth * 2 > limit {
                return None;
            }
            result.push('\n');
            result.extend(std::iter::repeat_n(' ', depth * 2));
        }
        result.push(c);
        match c {
            '[' | '{' => depth += 1,
            ':' => result.push(' '),
            '"' => loop {
                let next = chars.next()?;
                result.push(next);
                match next {
                    '\\' => result.push(chars.next()?),
                    '"' => break,
                    _ => (),
                }
            },
            _ => (),
        }
        if result.len() > limit {
            return None;
        }
    }
    Some(result)
}

fn preview(text: &str, json: bool, id: i64) -> String {
    const LIMIT: usize = 32768;
    let pretty = (json && text.len() <= LIMIT)
        .then(|| pretty_json(text, LIMIT))
        .flatten();
    let mut chars = pretty
        .as_deref()
        .unwrap_or(text)
        .chars()
        .filter(|c| !c.is_control() || *c == '\n');
    let mut preview: String = chars.by_ref().take(LIMIT).collect();
    if chars.next().is_some() {
        preview.push_str(&format!("\n… Read all with slc artifact read {id}"));
    }
    preview
}

#[test]
fn json_preview_preserves_saved_numbers_keys_and_escapes() {
    let raw = r#"{"z":18446744073709551617, "a":1.2300, "a":["한 \"},[\\", { }, [ ] ]}"#;
    let expected = r#"{
  "z": 18446744073709551617,
  "a": 1.2300,
  "a": [
    "한 \"},[\\",
    {},
    []
  ]
}"#;
    assert_eq!(preview(raw, true, 1), expected);
}

#[test]
fn json_preview_falls_back_before_indentation_can_exhaust_memory() {
    assert_eq!(preview("[1]", true, 1), "[\n  1\n]");
    let nested = format!(
        "{}{}0{}",
        "[".repeat(120),
        "0,".repeat(1000),
        "]".repeat(120)
    );
    assert_eq!(preview(&nested, true, 1), nested);
    let large = format!("[{}0]", "0,".repeat(20000));
    let clipped = preview(&large, true, 23);
    assert!(clipped.len() < 33000 && clipped.ends_with("read 23"));
}

fn web_link(body: &[u8]) -> Result<String> {
    let mut child = artifacts::viewer()
        .args(["web", "--link", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child.stdin.take().unwrap().write_all(body);
    let result = child.wait_with_output()?;
    sent?;
    let link = std::str::from_utf8(&result.stdout)?.trim();
    ensure!(
        result.status.success() && subline_terminal_proto::web_key(link).is_some(),
        "Web preview unavailable"
    );
    Ok(link.to_owned())
}

fn picture_html(bytes: &[u8]) -> String {
    format!(
        r#"<!doctype html><meta name="viewport" content="width=device-width"><title>Saved picture</title>
<style>body{{margin:0;background:#151824}}img{{display:block;margin:auto;max-height:100vh;max-width:100%;cursor:zoom-in}}
img.full{{max-width:none;max-height:none;cursor:zoom-out}}</style>
<img alt="Saved picture" onclick="this.classList.toggle('full')" src="data:image/png;base64,{}">"#,
        STANDARD.encode(bytes)
    )
}

impl Browser {
    pub fn capture(tree: &crate::projects::Tree, path: &Path) -> Result<Self> {
        let mut library = artifacts::library()?;
        let entry = artifacts::import(&mut library, tree, path, &[])?;
        let mut browser = Self::new(library, &tree.project)?;
        browser.inspect(entry.id)?;
        browser.message = "Snapshot saved".into();
        Ok(browser)
    }

    pub fn open(project: &Path) -> Result<Self> {
        Self::new(artifacts::library()?, project)
    }

    /// With one artifact open.
    pub fn at(project: &Path, id: i64) -> Result<Self> {
        let mut browser = Self::open(project)?;
        browser.inspect(id)?;
        Ok(browser)
    }

    pub(crate) fn new(library: Library, project: &Path) -> Result<Self> {
        let mut browser = Self {
            library,
            project: project.to_owned(),
            query: TextField::default(),
            entries: Vec::new(),
            list: List::default(),
            detail: None,
            message: String::new(),
        };
        browser.refresh()?;
        Ok(browser)
    }

    fn refresh(&mut self) -> Result<()> {
        let old = self.entries.get(self.list.index).map(|e| e.id);
        self.entries = self.library.list(&self.project, &self.query, 500)?;
        let index = self.entries.iter().position(|e| Some(e.id) == old);
        self.list.select(index.unwrap_or(0));
        Ok(())
    }

    fn inspect(&mut self, id: i64) -> Result<()> {
        let entry = self.library.get(&self.project, id)?;
        let bytes = self.library.read(&self.project, id)?;
        let mut link = None;
        let text = match entry.kind.as_str() {
            "html" | "png" => {
                let picture;
                let body = if entry.kind == "png" {
                    picture = picture_html(&bytes);
                    picture.as_bytes()
                } else {
                    &bytes
                };
                if live::supports_web() {
                    link = web_link(body).ok();
                }
                if link.is_none() {
                    format!("Open in a terminal with slc artifact open {id}")
                } else if entry.kind == "html" {
                    "View runs this saved page, including its scripts.".to_owned()
                } else {
                    "Click the picture to toggle actual size.".to_owned()
                }
            }
            _ => preview(std::str::from_utf8(&bytes)?, entry.kind == "json", id),
        };
        self.detail = Some(Detail {
            entry,
            link,
            text,
            offset: 0,
            max_offset: Default::default(),
        });
        Ok(())
    }

    fn move_by(&mut self, delta: isize) {
        if let Some(detail) = &mut self.detail {
            detail.offset = detail
                .offset
                .saturating_add_signed(delta as i16)
                .min(detail.max_offset.get());
        } else {
            self.list.step(delta, self.entries.len());
        }
    }

    fn choose(&mut self, choice: Choice) -> Result<bool> {
        self.message.clear();
        match choice {
            Choice::Close => return Ok(true),
            Choice::Back => {
                if self.detail.take().is_none() {
                    return Ok(true);
                }
            }
            Choice::Row(index) => {
                if let Some(entry) = self.entries.get(index) {
                    self.list.index = index;
                    self.inspect(entry.id)?;
                }
            }
            Choice::Copy => {
                if let Some(detail) = &self.detail {
                    let e = &detail.entry;
                    let reference = format!(
                        "Saved artifact #{} (sha256 {}). Read with `slc artifact read {}` in this project.",
                        e.id, e.sha256, e.id
                    );
                    context_menu::copy_bytes(reference.as_bytes()).map_err(anyhow::Error::msg)?;
                    self.message = "Reference copied".into();
                }
            }
            Choice::Parent => {
                if let Some(id) = self.detail.as_ref().and_then(|d| d.entry.parent) {
                    self.inspect(id)?;
                }
            }
            Choice::Refresh => self.refresh()?,
        }
        Ok(false)
    }

    fn handle(&mut self, e: Event, layout: &Layout) -> bool {
        let action = match e {
            Event::Key(k) => match k.code {
                Key::Esc => Some(Choice::Back),
                Key::Home if self.detail.is_some() => {
                    self.detail.as_mut().unwrap().offset = 0;
                    None
                }
                Key::Up => {
                    self.move_by(-1);
                    None
                }
                Key::Down => {
                    self.move_by(1);
                    None
                }
                Key::PageUp => {
                    self.move_by(-8);
                    None
                }
                Key::PageDown => {
                    self.move_by(8);
                    None
                }
                Key::Enter if self.detail.is_none() => Some(Choice::Row(self.list.index)),
                _ if self.detail.is_some() && artifact::COPY.pressed(&k) => Some(Choice::Copy),
                _ if self.detail.is_some() && artifact::PARENT.pressed(&k) => Some(Choice::Parent),
                _ if self.detail.is_none() && crate::keys::artifacts::REFRESH.pressed(&k) => {
                    Some(Choice::Refresh)
                }
                Key::Backspace if self.detail.is_none() => {
                    let _ = self.query.key(&k);
                    Some(Choice::Refresh)
                }
                Key::Char(c)
                    if self.detail.is_none()
                        && !k.modifiers.intersects(Mod::CONTROL | Mod::ALT)
                        && !c.is_control()
                        && self.query.len() < 256 =>
                {
                    let _ = self.query.key(&k);
                    Some(Choice::Refresh)
                }
                _ => None,
            },
            Event::Paste(text) if self.detail.is_none() => {
                self.query.insert_clipped(&text, 256);
                Some(Choice::Refresh)
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    match layout.hit((m.column, m.row).into()) {
                        Some(Action::Browse(choice)) => Some(choice),
                        _ => None,
                    }
                }
                MouseEventKind::ScrollDown => {
                    self.move_by(3);
                    None
                }
                MouseEventKind::ScrollUp => {
                    self.move_by(-3);
                    None
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(action) = action {
            match self.choose(action) {
                Ok(close) => return close,
                Err(e) => self.message = clean(&e.to_string()),
            }
        }
        false
    }
}

impl Overlay for Browser {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        layout.targets.clear();
        ui::saved::draw(f, layout, f.area(), self);
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        Ok(if self.handle(event, &app.layout) {
            Flow::Close
        } else {
            Flow::Stay
        })
    }

    fn needs_worktree(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
