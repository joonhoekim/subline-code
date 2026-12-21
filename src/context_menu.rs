//! Menus borrow the workbench's hit targets. Recheck them before dispatch because
//! session exits, file watches and Git refreshes can move rows under a menu.
use crate::{Action, App, Event, Key, MouseButton, MouseEventKind, Page, Panel, theme};
use ratatui::{
    Frame,
    layout::{Position, Rect},
    style::{Style, Stylize},
    widgets::{Block, Clear, Paragraph},
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Close {
    Selected,
    Others,
    Right,
    All,
}

#[derive(PartialEq)]
enum Item {
    Run(Action),
    CloseTabs(usize, Close),
    Range(usize),
    EditFile(usize),
    Shell(usize),
    Copy(PathBuf),
    Save(PathBuf),
}

#[derive(PartialEq)]
struct Choices {
    root: PathBuf,
    pages: Vec<Page>,
    rows: Vec<(String, Item)>,
}

pub struct Menu {
    origin: Position,
    choices: Choices,
    area: Rect,
    hover: Option<usize>,
}

impl Menu {
    fn row(&self, p: Position) -> Option<usize> {
        let inner = self.area.inner(ratatui::layout::Margin::new(1, 1));
        inner.contains(p).then(|| (p.y - inner.y) as usize)
    }

    pub fn draw(&self, f: &mut Frame) {
        let t = theme::get();
        f.render_widget(Clear, self.area);
        f.render_widget(
            Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::new().fg(t.muted))
                .bg(t.side),
            self.area,
        );
        let inner = self.area.inner(ratatui::layout::Margin::new(1, 1));
        for (i, (r, (label, _))) in inner.rows().zip(&self.choices.rows).enumerate() {
            let style = if self.hover == Some(i) {
                Style::new().bg(t.selected).fg(t.mint).bold()
            } else {
                Style::new().fg(t.text)
            };
            f.render_widget(Paragraph::new(format!(" {label}")).style(style), r);
        }
    }
}

impl App {
    pub fn mark_tab(&mut self, index: usize, range: bool) -> Result<(), String> {
        self.remember();
        self.focus_right = false;
        self.current_mut().mark(index, range);
        self.load()
    }

    pub fn close_tabs(&mut self, index: usize, how: Close) -> Result<(), String> {
        self.remember();
        let w = self.current_mut();
        let selected = |i| i == index || (w.marked.contains(&index) && w.marked.contains(&i));
        let closing: Vec<_> = (0..w.tabs.len())
            .rev()
            .filter(|&i| match how {
                Close::Selected => selected(i),
                Close::Others => !selected(i),
                Close::Right => i > index,
                Close::All => true,
            })
            .collect();
        let changes_active = w.active.is_some_and(|i| closing.contains(&i));
        let mut regroup = false;
        for i in closing {
            regroup |= matches!(w.tabs[i].page, Page::Terminal(_));
            w.close_at(i);
        }
        if regroup {
            self.regroup();
        }
        if changes_active {
            self.load()
        } else {
            self.prepare_panes();
            Ok(())
        }
    }

    fn choices(&self, at: Position) -> Option<Choices> {
        let w = self.trees.get(self.selected)?;
        let mut pages = vec![];
        let mut rows = vec![];
        let mut add = |label: &str, item| rows.push((label.to_owned(), item));
        use Item::*;
        match self.layout.hit(at) {
            Some(action @ (Action::Tab(_) | Action::Close)) => {
                let i = match action {
                    Action::Tab(i) => i,
                    _ => w.active?,
                };
                let page = &w.tabs.get(i)?.page;
                pages.extend(w.tabs.iter().map(|t| t.page.clone()));
                let count = if w.marked.contains(&i) {
                    w.marked.len()
                } else {
                    1
                };
                if count > 1 {
                    add(
                        &format!("Close {count} selected tabs"),
                        CloseTabs(i, Close::Selected),
                    );
                } else {
                    add("Close tab", CloseTabs(i, Close::Selected));
                }
                if count < w.tabs.len() {
                    add("Close other tabs", CloseTabs(i, Close::Others));
                }
                if i + 1 < w.tabs.len() {
                    add("Close tabs to the right", CloseTabs(i, Close::Right));
                }
                if w.tabs.len() > 1 {
                    add("Close all tabs", CloseTabs(i, Close::All));
                }
                if w.active.is_some_and(|n| n != i) {
                    add("Select range to here", Range(i));
                }
                if let Page::File(path) = page {
                    add("Edit file", Run(Action::Edit(i)));
                    add("Save snapshot", Save(path.clone()));
                    add("Copy path", Copy(path.clone()));
                }
            }
            Some(Action::Open(i)) => match w.panel {
                Panel::Files => {
                    let (path, directory, expanded) = w.files.entry_at(i)?;
                    if directory {
                        add(
                            if expanded {
                                "Collapse folder"
                            } else {
                                "Expand folder"
                            },
                            Run(Action::Open(i)),
                        );
                    } else {
                        add("Open file", Run(Action::Open(i)));
                        add("Edit file", EditFile(i));
                        add("Save snapshot", Save(path.into()));
                    }
                    add("Copy path", Copy(path.into()));
                }
                Panel::Changes => {
                    let key = &w.changes.items.get(i)?.key;
                    pages.push(Page::Diff(key.clone()));
                    add("Open diff", Run(Action::Open(i)));
                    add("Copy path", Copy(w.tree.root.join(&key.path)));
                    add(
                        if w.change_tree {
                            "Show list"
                        } else {
                            "Show tree"
                        },
                        Run(Action::ChangeTree(!w.change_tree)),
                    );
                }
                Panel::Agents => {
                    pages.push(w.agent_page(i)?);
                    add("Open conversation", Run(Action::Open(i)));
                    add("New shell", Run(Action::New));
                }
            },
            Some(Action::ToggleChanges(line)) => {
                let row = w.change_rows().lines.get(line)?;
                pages.push(Page::Diff(w.changes.items.get(row.index)?.key.clone()));
                add(
                    if row.folded { "Expand" } else { "Collapse" },
                    Run(Action::ToggleChanges(line)),
                );
                add(
                    if w.change_tree {
                        "Show list"
                    } else {
                        "Show tree"
                    },
                    Run(Action::ChangeTree(!w.change_tree)),
                );
                add("Refresh", Run(Action::Refresh));
            }
            Some(Action::Toggle(i)) => {
                let tree = &self.trees.get(i)?.tree;
                add(
                    if self.collapsed.contains(&tree.project) {
                        "Expand project"
                    } else {
                        "Collapse project"
                    },
                    Run(Action::Toggle(i)),
                );
                if tree.git {
                    add("Add worktree", Run(Action::Add(i)));
                }
                add("Copy path", Copy(tree.project.clone()));
                if self.shared && self.paths.contains(&tree.project) {
                    add("Remove project…", Run(Action::RemoveProject(i)));
                }
            }
            Some(Action::Switch(i)) => {
                let tree = &self.trees.get(i)?.tree;
                add("Open worktree", Run(Action::Switch(i)));
                add("New shell here", Shell(i));
                if tree.git {
                    add("Add worktree", Run(Action::Add(i)));
                }
                add("Copy path", Copy(tree.root.clone()));
            }
            Some(Action::Session(id)) => {
                add("Open session", Run(Action::Session(id)));
                add("New shell", Run(Action::New));
            }
            _ if self.layout.tabs.contains(at) => {
                add("New shell", Run(Action::New));
                for (i, tool) in self.tools.iter().enumerate() {
                    add(&format!("Open {}", tool.name), Run(Action::Tool(i)));
                }
                if !w.tabs.is_empty() {
                    pages.extend(w.tabs.iter().map(|t| t.page.clone()));
                    add("Close all tabs", CloseTabs(0, Close::All));
                }
            }
            _ => return None,
        }
        Some(Choices {
            root: w.tree.root.clone(),
            pages,
            rows,
        })
    }

    pub fn open_menu(&mut self, origin: Position) {
        self.menu = None;
        let Some(choices) = self.choices(origin) else {
            return;
        };
        let a = self.layout.screen;
        let width = (choices
            .rows
            .iter()
            .map(|(s, _)| s.chars().count())
            .max()
            .unwrap_or(0) as u16
            + 4)
        .min(a.width);
        let height = choices.rows.len() as u16 + 2;
        if height > a.height {
            return;
        }
        let area = Rect::new(
            origin.x.min(a.right() - width),
            origin.y.min(a.bottom() - height),
            width,
            height,
        );
        self.menu = Some(Menu {
            origin,
            choices,
            area,
            hover: None,
        });
    }

    pub fn menu_event(&mut self, event: Event) -> Result<bool, String> {
        let mut menu = self.menu.take().unwrap();
        let n = menu.choices.rows.len();
        let selected = match event {
            Event::Mouse(m) => {
                let p = Position::new(m.column, m.row);
                match m.kind {
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.open_menu(p);
                        return Ok(true);
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        let Some(i) = menu.row(p) else {
                            return Ok(true);
                        };
                        Some(i)
                    }
                    MouseEventKind::Moved => {
                        menu.hover = menu.row(p);
                        None
                    }
                    _ => None,
                }
            }
            Event::Key(k) => match k.code {
                Key::Esc => return Ok(true),
                Key::Down => {
                    menu.hover = Some(menu.hover.map_or(0, |i| (i + 1) % n));
                    None
                }
                Key::Up => {
                    menu.hover = Some((menu.hover.unwrap_or(0) + n - 1) % n);
                    None
                }
                Key::Enter => menu.hover,
                _ => None,
            },
            _ => None,
        };
        let Some(i) = selected else {
            self.menu = Some(menu);
            return Ok(true);
        };
        if self.choices(menu.origin).as_ref() != Some(&menu.choices) {
            return Ok(true);
        }
        let item = menu.choices.rows.remove(i).1;
        match item {
            Item::Run(action) => return self.act(action),
            Item::CloseTabs(i, how) => self.close_tabs(i, how)?,
            Item::Range(i) => self.mark_tab(i, true)?,
            Item::EditFile(i) => {
                self.act(Action::Open(i))?;
                if let Some(tab) = self.current().active {
                    return self.act(Action::Edit(tab));
                }
            }
            Item::Shell(i) => {
                self.switch(i)?;
                return self.act(Action::New);
            }
            Item::Save(path) => {
                self.saved = Some(
                    crate::saved::Browser::capture(&self.current().tree, &path)
                        .map_err(|e| crate::sessions::clean(&e.to_string()))?,
                );
            }
            Item::Copy(path) => copy_path(&path)?,
        }
        Ok(true)
    }
}

fn copy_path(path: &Path) -> Result<(), String> {
    copy_bytes(path.as_os_str().as_encoded_bytes())
}

pub(crate) fn copy_bytes(bytes: &[u8]) -> Result<(), String> {
    let (cmd, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("pbcopy", &[])
    } else if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        ("wl-copy", &[])
    } else {
        ("xclip", &["-selection", "clipboard"])
    };
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{cmd} · {e}"))?;
    let result = child.stdin.take().unwrap().write_all(bytes);
    let status = child.wait().map_err(|e| e.to_string())?;
    if result.is_err() || !status.success() {
        return Err(format!("{cmd} could not copy to the clipboard"));
    }
    Ok(())
}
