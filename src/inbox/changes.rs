use crate::{changes, theme, viewport::Viewport};
use crossterm::event::{Event, KeyCode as Key, KeyEventKind, MouseButton, MouseEventKind as Mouse};
use ratatui::{
    Frame,
    layout::{Constraint::*, Layout, Rect},
    style::Stylize,
    text::Line,
    widgets::{Block, Clear, Paragraph},
};
use std::{cell::Cell, path::PathBuf, sync::mpsc};
use unicode_width::UnicodeWidthStr;

enum Update {
    Files(Vec<String>, String),
    Patch(usize, Vec<String>, usize),
}

#[derive(Default, Clone, Copy)]
struct Areas {
    files: Rect,
    diff: Rect,
    back: Rect,
    switch: Rect,
}

pub(super) struct Changes {
    requests: mpsc::Sender<usize>,
    updates: mpsc::Receiver<Update>,
    files: Vec<String>,
    message: String,
    selected: usize,
    patch: Vec<String>,
    width: usize,
    columns: Viewport,
    list: Viewport,
    lines: Viewport,
    in_diff: bool,
    areas: Cell<Areas>,
}

impl Changes {
    pub(super) fn new(root: PathBuf, children: Option<Vec<PathBuf>>) -> Self {
        let (requests, read) = mpsc::channel::<usize>();
        let (send, updates) = mpsc::channel();
        std::thread::spawn(move || {
            // Keep one immutable listing for this visit, including its checkout
            // identities and comparison revisions. Indices refer to this listing only.
            let report = changes::scan(&root, children.as_deref());
            let mut files = Vec::with_capacity(report.items.len());
            for item in &report.items {
                let path = item.key.path.display();
                let label = format!("{} {:2} {path}", item.key.kind.label(), item.status);
                files.push(label.replace(char::is_control, "�"));
            }
            let mut errors: Vec<_> = report.error.iter().cloned().collect();
            for group in &report.groups {
                if let Some(error) = &group.error {
                    errors.push(format!("{}: {error}", group.dir.display()));
                }
            }
            let message = errors.join(" · ").replace(char::is_control, "�");
            if send.send(Update::Files(files, message)).is_err() {
                return;
            }
            while let Ok(index) = read.recv() {
                let index = read.try_iter().last().unwrap_or(index);
                let mut patch = report
                    .diff(&root, &report.items[index].key)
                    .unwrap_or_else(|error| vec![error]);
                if patch.is_empty() {
                    patch.push("No patch to display".into());
                }
                let width = patch.iter().map(|s| s.width()).max().unwrap_or(0);
                if send.send(Update::Patch(index, patch, width)).is_err() {
                    break;
                }
            }
        });
        Self {
            requests,
            updates,
            files: vec![],
            message: "Scanning worktree…".into(),
            selected: 0,
            patch: vec![],
            width: 0,
            columns: Viewport::default(),
            list: Viewport::default(),
            lines: Viewport::default(),
            in_diff: false,
            areas: Cell::default(),
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(update) = self.updates.try_recv() {
            match update {
                Update::Files(files, errors) => {
                    self.files = files;
                    self.message = errors;
                    if !self.files.is_empty() {
                        self.select(0);
                    } else if self.message.is_empty() {
                        self.message = "No changes".into();
                    }
                }
                Update::Patch(index, patch, width) if index == self.selected => {
                    self.patch = patch;
                    self.width = width;
                }
                _ => continue,
            }
            changed = true;
        }
        changed
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.list.follow();
        self.lines = Viewport::default();
        self.columns = Viewport::default();
        self.width = 0;
        self.patch.clear();
        let _ = self.requests.send(index);
    }

    pub(super) fn draw(&self, f: &mut Frame, area: Rect) {
        let p = theme::get();
        f.render_widget(Clear, area);
        f.render_widget(Block::new().bg(p.base).fg(p.text), area);
        let narrow = area.width < 40 && area.height >= 4;
        let partial = !self.message.is_empty() && !self.files.is_empty();
        let [title, warning, body, footer] = Layout::vertical([
            Length(if narrow { 2 } else { 1 }),
            Length(u16::from(partial)),
            Min(1),
            Length(1),
        ])
        .areas(area);
        let scope = if narrow {
            "Entire worktree\nIncludes others' edits"
        } else {
            "Entire worktree · includes others' edits"
        };
        f.render_widget(Paragraph::new(scope).fg(p.gold).bold(), title);
        f.render_widget(Line::from(self.message.as_str()).fg(p.red), warning);
        let [files, diff] = if area.width >= 76 && !self.files.is_empty() {
            Layout::horizontal([Percentage(35), Min(1)]).areas(body)
        } else if self.in_diff {
            [Rect::default(), body]
        } else {
            [body, Rect::default()]
        };
        let [name, diff] =
            Layout::vertical([Length(u16::from(diff.height > 2)), Min(0)]).areas(diff);
        let [back, switch, help] =
            Layout::horizontal([Length(9), Length(11), Min(0)]).areas(footer);
        self.areas.set(Areas {
            files,
            diff,
            back,
            switch,
        });
        f.render_widget(Line::from("Esc Back").fg(p.mint).bg(p.side), back);
        if self.files.is_empty() {
            f.render_widget(Line::from(self.message.as_str()), body);
            return;
        }
        let label = if self.in_diff {
            "Tab Files"
        } else {
            "Tab Diff"
        };
        f.render_widget(Line::from(label).fg(p.mint).bg(p.selected), switch);
        f.render_widget(
            Line::from("↑↓ Move  PgUp/PgDn Scroll  ←→ Pan diff").fg(p.muted),
            help,
        );
        if !files.is_empty() {
            self.draw_files(f, files);
        }
        if !diff.is_empty() {
            self.draw_diff(f, name, diff);
        }
    }

    fn draw_files(&self, f: &mut Frame, files: Rect) {
        let p = theme::get();
        f.render_widget(Block::new().bg(p.side), files);
        let first = self
            .list
            .layout(self.files.len(), files.height.into(), self.selected);
        let accent = if self.in_diff { p.text } else { p.mint };
        for (row, (i, file)) in files.rows().zip(self.files.iter().enumerate().skip(first)) {
            let mut line = Line::from(file.as_str());
            if i == self.selected {
                line = line.bg(p.selected).fg(accent).bold();
            }
            f.render_widget(line, row);
        }
    }

    fn draw_diff(&self, f: &mut Frame, name: Rect, diff: Rect) {
        let p = theme::get();
        f.render_widget(
            Line::from(self.files[self.selected].as_str())
                .fg(if self.in_diff { p.mint } else { p.muted })
                .bg(p.side),
            name,
        );
        if self.patch.is_empty() {
            f.render_widget("Loading diff…", diff);
            return;
        }
        let first = self.lines.layout(self.patch.len(), diff.height.into(), 0);
        let left = self
            .columns
            .layout(self.width.min(u16::MAX.into()), diff.width.into(), 0);
        for (row, line) in diff.rows().zip(self.patch.iter().skip(first)) {
            let color = if line.starts_with('+') {
                p.mint
            } else if line.starts_with('-') {
                p.red
            } else if line.starts_with("@@") {
                p.blue
            } else {
                p.text
            };
            let text = Paragraph::new(line.as_str()).fg(color);
            f.render_widget(text.scroll((0, left as u16)), row);
        }
    }

    pub(super) fn handle(&mut self, event: Event) -> bool {
        let areas = self.areas.get();
        let (files, diff) = (areas.files, areas.diff);
        let key = match event {
            Event::Key(k) if k.kind != KeyEventKind::Release => k.code,
            Event::Mouse(m) => {
                let pos = (m.column, m.row).into();
                match m.kind {
                    Mouse::Down(MouseButton::Left) if areas.back.contains(pos) => return true,
                    Mouse::Down(MouseButton::Left) if areas.switch.contains(pos) => Key::Tab,
                    Mouse::Down(MouseButton::Left) => {
                        if files.contains(pos) {
                            let index = self.list.first() + usize::from(m.row - files.y);
                            if index < self.files.len() {
                                self.select(index);
                                self.in_diff = diff.is_empty();
                            }
                        } else if diff.contains(pos) {
                            self.in_diff = true;
                        }
                        return false;
                    }
                    Mouse::ScrollUp | Mouse::ScrollDown => {
                        let delta = if m.kind == Mouse::ScrollUp { -3 } else { 3 };
                        if files.contains(pos) {
                            self.list.scroll(delta);
                        } else if diff.contains(pos) {
                            self.lines.scroll(delta);
                        }
                        return false;
                    }
                    _ => return false,
                }
            }
            _ => return false,
        };
        if matches!(key, Key::Esc | Key::Char('q')) {
            return true;
        }
        if self.files.is_empty() {
            return false;
        }
        let page = i32::from(if self.in_diff { diff } else { files }.height.max(1));
        let delta = match key {
            Key::Tab | Key::BackTab | Key::Enter => {
                self.in_diff = !self.in_diff;
                self.list.follow();
                return false;
            }
            Key::Left | Key::Right if self.in_diff => {
                self.columns.scroll(if key == Key::Left { -8 } else { 8 });
                return false;
            }
            Key::Up | Key::Char('k') => -1,
            Key::Down | Key::Char('j') => 1,
            Key::PageUp => -page,
            Key::PageDown => page,
            Key::Home => i32::MIN,
            Key::End => i32::MAX,
            _ => return false,
        };
        if self.in_diff {
            self.lines.scroll(delta);
        } else {
            let index = self
                .selected
                .saturating_add_signed(delta as isize)
                .min(self.files.len() - 1);
            self.list.follow();
            if index != self.selected {
                self.select(index);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers, MouseEvent};
    use ratatui::{Terminal, backend::TestBackend};
    use std::{
        fs,
        process::Command,
        time::{Duration, Instant},
    };

    fn draw(view: &Changes, width: u16, height: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        let frame = term.draw(|f| view.draw(f, f.area())).unwrap();
        frame.buffer.content.iter().map(|c| c.symbol()).collect()
    }

    fn key(code: Key) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn mouse(kind: Mouse, area: Rect) -> Event {
        Event::Mouse(MouseEvent {
            kind,
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        })
    }

    fn wait_for(view: &mut Changes, ready: impl Fn(&Changes) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready(view) {
            assert!(Instant::now() < deadline, "{}", view.message);
            if !view.poll() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn git(root: &tempfile::TempDir, args: &[&str]) {
        let mut cmd = Command::new("git");
        for key in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
        ] {
            cmd.env_remove(key);
        }
        assert!(
            cmd.current_dir(root.path())
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }

    #[test]
    fn clean_worktree_and_failed_scan_are_distinct() {
        let root = tempfile::tempdir().unwrap();
        git(&root, &["init", "-q"]);
        for (children, expected) in [(None, "No changes"), (Some(vec![]), "No Git repositories")] {
            let mut view = Changes::new(root.path().into(), children);
            wait_for(&mut view, |v| v.message != "Scanning worktree…");
            assert!(draw(&view, 44, 10).contains(expected));
            assert!(!view.handle(key(Key::Enter)));
            assert!(view.handle(key(Key::Esc)));
        }
    }

    #[test]
    fn same_path_has_distinct_patches_and_small_windows_switch_panes() {
        let root = tempfile::tempdir().unwrap();
        git(&root, &["init", "-q"]);
        let path = root.path().join("file");
        fs::write(&path, "staged\n").unwrap();
        git(&root, &["add", "file"]);
        fs::write(&path, "later\n").unwrap();
        let mut view = Changes::new(root.path().into(), None);
        wait_for(&mut view, |v| !v.patch.is_empty());
        assert!(view.patch.iter().any(|s| s == "+later"));
        assert!(draw(&view, 32, 12).contains("Includes others' edits"));
        assert!(!view.handle(key(Key::Down)));
        assert!(view.patch.is_empty());
        assert!(!view.handle(key(Key::Enter)));
        wait_for(&mut view, |v| !v.patch.is_empty());
        let text = draw(&view, 32, 12);
        assert!(text.contains("+staged") && !text.contains("+later"));
        let click = Mouse::Down(MouseButton::Left);
        assert!(!view.handle(mouse(click, view.areas.get().switch)));
        draw(&view, 32, 12);
        assert!(!view.handle(mouse(click, view.areas.get().files)));
        assert!(view.in_diff && view.selected == 0);
        draw(&view, 1, 1);
        assert!(view.handle(key(Key::Esc)));
    }

    #[test]
    fn pointer_scroll_is_local_and_partial_scan_failure_stays_visible() {
        let root = tempfile::tempdir().unwrap();
        git(&root, &["init", "-q", "child"]);
        for i in 0..12 {
            fs::write(
                root.path().join(format!("child/file{i:02}")),
                "line\n".repeat(20),
            )
            .unwrap();
        }
        let mut view = Changes::new(
            root.path().into(),
            Some(vec!["missing".into(), "child".into()]),
        );
        wait_for(&mut view, |v| !v.patch.is_empty());
        let text = draw(&view, 90, 9);
        assert!(text.contains("missing") && text.contains("child/file00"));
        let areas = view.areas.get();
        let click = Mouse::Down(MouseButton::Left);
        assert!(!view.handle(mouse(Mouse::ScrollDown, areas.files)));
        assert_eq!(view.selected, 0);
        assert!(view.list.first() > 0);
        assert_eq!(view.lines.first(), 0);
        assert!(!view.handle(mouse(Mouse::ScrollDown, areas.diff)));
        assert!(view.lines.first() > 0);
        assert!(!view.handle(mouse(click, areas.diff)));
        assert!(!view.handle(key(Key::Home)));
        assert_eq!(view.lines.first(), 0);
        assert!(!view.handle(key(Key::PageDown)));
        assert_eq!(view.lines.first(), usize::from(areas.diff.height));
        assert!(!view.handle(mouse(click, areas.files)));
        assert_eq!(view.selected, view.list.first());
        assert_eq!(view.lines.first(), 0);
        assert!(view.handle(mouse(click, areas.back)));
    }
}
