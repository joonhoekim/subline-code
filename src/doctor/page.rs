//! The page "Setup": what `slc doctor` finds, with a button for each change
//! that a program can make. It shows the change first and makes the one shown.
use super::{Change, Check, State, checks, look, make};
use crate::{
    Action, App, keys,
    overlay::{Flow, Overlay},
    sessions::clean,
    theme,
    tree::fit,
    ui::{ClearOverlay, Layout, cut, inset, paint, row, strip},
    widgets::List,
};
use crossterm::event::{
    Event, KeyCode as Key, KeyEvent, KeyModifiers as Mod, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, BorderType},
};
use std::{sync::mpsc, thread};

/// Apart from the rows among the positions of `Action::Choice`.
const CHECK: usize = usize::MAX;

enum Done {
    Checked(Vec<Check>),
    /// What a change would do, or why it cannot be shown.
    Looked(Result<String, String>),
    /// The files were others than those shown, so nothing was done.
    Differs(String),
    Made(Result<String, String>),
}

struct Preview {
    change: Change,
    text: Option<Result<String, String>>,
    note: Option<&'static str>,
    top: usize,
    made: bool,
}

pub struct Page {
    checks: Vec<Check>,
    list: List,
    preview: Option<Preview>,
    work: Option<mpsc::Receiver<Done>>,
}

fn look_then_make(change: &Change, shown: &str) -> Done {
    match look(&change.look) {
        Ok(now) if now != shown => Done::Differs(now),
        Ok(_) => Done::Made(make(&change.make)),
        Err(e) => Done::Looked(Err(e)),
    }
}

impl Page {
    pub fn open() -> Self {
        let mut page = Self::with(vec![]);
        page.start(|| Done::Checked(checks()));
        page
    }

    fn with(checks: Vec<Check>) -> Self {
        Self {
            checks,
            list: List::default(),
            preview: None,
            work: None,
        }
    }

    fn start(&mut self, run: impl FnOnce() -> Done + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(run());
        });
        self.work = Some(rx);
    }

    fn check(&self) -> Option<&Check> {
        self.checks.get(self.list.index)
    }

    fn again(&mut self) {
        self.preview = None;
        self.start(|| Done::Checked(checks()));
    }

    /// Show the change of the selected row, or make the one that is shown.
    fn submit(&mut self) {
        if self.work.is_some() {
            return;
        }
        let Some(preview) = &mut self.preview else {
            let Some(change) = self.check().and_then(|c| c.change.clone()) else {
                return;
            };
            let words = change.look.clone();
            self.preview = Some(Preview {
                change,
                text: None,
                note: None,
                top: 0,
                made: false,
            });
            return self.start(move || Done::Looked(look(&words)));
        };
        if preview.made {
            return self.again();
        }
        if let Some(Ok(shown)) = &preview.text {
            let (change, shown) = (preview.change.clone(), shown.clone());
            self.start(move || look_then_make(&change, &shown));
        }
    }

    fn arrived(&mut self, done: Done) {
        if let Done::Checked(checks) = done {
            self.checks = checks;
            // The first one that needs something.
            let bad = self.checks.iter().position(|c| c.state == State::Bad);
            self.list.select(bad.unwrap_or(0));
            return;
        }
        let Some(preview) = &mut self.preview else {
            return;
        };
        preview.top = 0;
        match done {
            Done::Checked(_) => {}
            Done::Looked(text) => preview.text = Some(text),
            Done::Differs(text) => {
                preview.text = Some(Ok(text));
                preview.note = Some("The files changed meanwhile. This is the change now");
            }
            Done::Made(result) => {
                preview.made = result.is_ok();
                preview.note = result.is_ok().then_some("Done");
                preview.text = Some(result);
            }
        }
    }

    fn scroll(&mut self, delta: isize, room: Rect) {
        if let Some(preview) = &mut self.preview {
            let text = preview
                .text
                .as_ref()
                .map(|t| t.as_ref().unwrap_or_else(|e| e));
            let count = text.map_or(0, |t| rows(t, room.width.max(1)).len());
            let last = count.saturating_sub(room.height.into());
            preview.top = preview.top.saturating_add_signed(delta).min(last);
        } else {
            self.list.step(delta, self.checks.len());
        }
    }

    fn key(&mut self, k: KeyEvent, room: Rect) -> Flow {
        let page = isize::from(room.height.max(1) as i16);
        match k.code {
            Key::Char('c') if k.modifiers.contains(Mod::CONTROL) => return Flow::Close,
            Key::Esc if self.preview.as_ref().is_some_and(|p| p.made) => self.again(),
            Key::Esc if self.preview.is_some() => {
                // A change that is being made reports back first.
                if self.preview.as_ref().is_some_and(|p| p.text.is_none()) || self.work.is_none() {
                    self.preview = None;
                    self.work = None;
                }
            }
            Key::Esc => return Flow::Close,
            Key::Enter => self.submit(),
            Key::Up => self.scroll(-1, room),
            Key::Down => self.scroll(1, room),
            Key::PageUp => self.scroll(-page, room),
            Key::PageDown => self.scroll(page, room),
            _ if keys::setup::AGAIN.pressed(&k) => self.recheck(),
            _ => {}
        }
        Flow::Stay
    }

    fn recheck(&mut self) {
        if self.preview.is_none() && self.work.is_none() {
            self.again();
        }
    }

    fn draw_preview(&self, f: &mut Frame, layout: &mut Layout, r: Rect, preview: &Preview) {
        let p = theme::get();
        let title = preview.change.make.join(" ");
        row(f, r, 0, fit(&title, r.width).fg(p.mint).bold());
        let body = Rect {
            y: r.y + 1,
            height: r.height - 3,
            ..r
        };
        layout.picker_list = body;
        let (text, failed) = match &preview.text {
            None => ("Looking…", false),
            Some(Ok(text)) => (text.as_str(), false),
            Some(Err(e)) => (e.as_str(), true),
        };
        let rows = rows(text, body.width);
        let count = rows.len();
        // The window may have become wider since it was scrolled.
        let top = preview.top.min(count.saturating_sub(body.height.into()));
        for (area, (first, line)) in body.rows().zip(rows.into_iter().skip(top)) {
            let ink = match first {
                _ if failed => p.red,
                Some('+') => p.mint,
                Some('-') => p.red,
                _ => p.text,
            };
            row(f, area, 0, line.fg(ink));
        }
        let more = count.saturating_sub(top + usize::from(body.height));
        let note = match preview.note {
            Some(note) => note.to_owned(),
            None if more > 0 => format!("↓ {more} more rows"),
            None => String::new(),
        };
        row(f, strip(r, r.height - 2), 0, fit(&note, r.width).fg(p.gold));
        let bar = strip(r, r.height - 1);
        layout.shortcut(f, cut(bar, 0, 10), "Esc", "Back", false, Action::Cancel);
        let label = match (&preview.text, preview.made) {
            (_, true) => "Continue",
            (Some(Ok(_)), _) if self.work.is_none() => preview.change.label,
            _ => return,
        };
        let button = cut(bar, bar.width.saturating_sub(18), 18);
        layout.shortcut(f, button, "Enter", label, true, Action::Submit);
    }

    fn draw_list(&self, f: &mut Frame, layout: &mut Layout, r: Rect) {
        let p = theme::get();
        let bad = self.checks.iter().filter(|c| c.state == State::Bad).count();
        let summary = match (self.work.is_some(), bad) {
            (true, _) => "Checking…".fg(p.muted),
            (false, 0) => "Everything needed is there".fg(p.mint),
            (false, 1) => "1 problem".fg(p.red),
            (false, n) => format!("{n} problems").fg(p.red),
        };
        let title = vec!["Setup".bold().fg(p.mint), "   ".into(), summary];
        row(f, r, 0, Line::from(title));
        let list = Rect {
            y: r.y + 1,
            height: r.height.saturating_sub(5),
            ..r
        };
        layout.picker_list = list;
        let first = self.list.first(self.checks.len(), list.height.into());
        let names = self.checks.iter().map(|c| c.name.chars().count());
        let width = (names.max().unwrap_or(0) as u16 + 2).min(r.width / 2);
        for (i, line) in (first..self.checks.len()).zip(list.rows()) {
            let check = &self.checks[i];
            let selected = i == self.list.index;
            if selected {
                paint(f, line, p.selected);
            }
            let ink = match check.state {
                State::Good => p.mint,
                State::Note => p.muted,
                State::Bad => p.red,
            };
            row(f, line, 0, check.state.mark().fg(ink));
            let name = fit(&check.name, width - 1);
            row(f, cut(line, 2, width), 0, name.fg(p.text));
            let rest = cut(line, width + 2, line.width.saturating_sub(width + 2));
            row(f, rest, 0, fit(&check.text, rest.width).fg(p.muted));
            layout.add(line, Action::Choice(i));
        }
        let bar = strip(r, r.height - 1);
        if let Some(check) = self.check() {
            // The part that did not fit in the row.
            let lines = textwrap(&check.text, r.width.into());
            for (i, line) in lines.into_iter().take(2).enumerate() {
                row(f, strip(r, r.height - 4 + i as u16), 0, line.fg(p.text));
            }
            if let Some(command) = &check.command {
                let line = fit(&format!("$ {command}"), r.width);
                row(f, strip(r, r.height - 2), 0, line.fg(p.gold));
            }
            if let Some(change) = &check.change
                && self.work.is_none()
            {
                let button = cut(bar, bar.width.saturating_sub(17), 17);
                layout.shortcut(f, button, "Enter", change.label, true, Action::Submit);
            }
        }
        layout.shortcut(f, cut(bar, 0, 11), "Esc", "Close", false, Action::Cancel);
        let again = cut(bar, 12, 11);
        layout.shortcut(
            f,
            again,
            &keys::setup::AGAIN.key(),
            "Again",
            false,
            Action::Choice(CHECK),
        );
    }
}

/// Every character of a text, with the first one of the line a row belongs to.
/// A change is agreed to only as a whole, so nothing is left out.
fn rows(text: &str, width: u16) -> Vec<(Option<char>, String)> {
    use unicode_width::UnicodeWidthChar;
    let mut rows = vec![];
    for line in text.lines() {
        let line = clean(&line.replace('\t', "    "));
        let first = line.chars().next();
        let (mut row, mut used) = (String::new(), 0);
        for c in line.chars() {
            let wide = c.width().unwrap_or(0);
            if used + wide > width.into() {
                rows.push((first, std::mem::take(&mut row)));
                used = 0;
            }
            row.push(c);
            used += wide;
        }
        rows.push((first, row));
    }
    rows
}

/// Rows of whole words. A longer word is cut.
fn textwrap(text: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthStr;
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let line = lines.last_mut().expect("starts with one");
        if !line.is_empty() && line.width() + 1 + word.width() > width {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    let width = width.min(u16::MAX.into()) as u16;
    lines
        .iter()
        .map(|line| fit(line, width).to_string())
        .collect()
}

impl Overlay for Page {
    fn draw(&self, f: &mut Frame, layout: &mut Layout, _: &App) {
        let (a, p) = (f.area(), theme::get());
        layout.targets.clear();
        let (w, h) = (a.width.min(96), a.height.min(28));
        let area = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
        f.render_widget(ClearOverlay, area);
        f.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(p.rule))
                .bg(p.side),
            area,
        );
        let r = inset(area, 2, 1);
        match &self.preview {
            Some(preview) => self.draw_preview(f, layout, r, preview),
            None => self.draw_list(f, layout, r),
        }
    }

    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String> {
        let room = app.layout.picker_list;
        Ok(match event {
            Event::Key(k) => self.key(k, room),
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => self.key(Key::Up.into(), room),
                MouseEventKind::ScrollDown => self.key(Key::Down.into(), room),
                MouseEventKind::Down(MouseButton::Left) => {
                    match app.layout.hit((m.column, m.row).into()) {
                        Some(Action::Choice(CHECK)) => {
                            self.recheck();
                            Flow::Stay
                        }
                        Some(Action::Choice(i)) => {
                            self.list.select(i);
                            Flow::Stay
                        }
                        Some(Action::Submit) => self.key(Key::Enter.into(), room),
                        Some(Action::Cancel) => self.key(Key::Esc.into(), room),
                        _ => Flow::Stay,
                    }
                }
                _ => Flow::Stay,
            },
            _ => Flow::Stay,
        })
    }

    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        let done = match self.work.as_ref()?.try_recv() {
            Ok(done) => Some(done),
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => None,
        };
        self.work = None;
        if let Some(done) = done {
            self.arrived(done);
        }
        Some(Flow::Stay)
    }

    fn waits(&self) -> bool {
        self.work.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{Page, *};
    use crate::testing::*;
    use std::{
        fs,
        path::Path,
        time::{Duration, Instant},
    };

    fn shell(script: String) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script]
    }

    fn check(file: &Path) -> Check {
        let at = file.display();
        Check {
            area: "Agents",
            name: "Agent hook".into(),
            state: State::Bad,
            text: "Not set for these events and a few more words to need a second row".into(),
            command: Some("tool hook --install".into()),
            change: Some(Change {
                label: "Install",
                look: shell(format!("cat '{at}'; echo '+ new'")),
                make: shell(format!("echo new >> '{at}'; echo made")),
            }),
        }
    }

    fn settle(app: &mut App) {
        let end = Instant::now() + Duration::from_secs(10);
        while app.overlay.get::<Page>().is_some_and(|p| p.work.is_some()) {
            assert!(Instant::now() < end);
            app.poll_overlay();
        }
    }

    #[test]
    fn a_change_is_made_only_as_it_was_shown() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("settings");
        fs::write(&file, "old\n").unwrap();
        let mut app = App::new(vec![temp.path().into()]).unwrap();
        app.overlay.open(Page::with(vec![check(&file)]));
        let text = |app: &App| {
            let preview = app.overlay.get::<Page>().unwrap().preview.as_ref().unwrap();
            preview.text.clone().unwrap().unwrap()
        };
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert_eq!(text(&app), "old\n+ new\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "old\n", "only shown");
        // Somebody else was faster.
        fs::write(&file, "other\n").unwrap();
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert_eq!(text(&app), "other\n+ new\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "other\n");
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert_eq!(text(&app), "made\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "other\nnew\n");
    }

    #[test]
    fn a_change_that_fails_is_not_called_done() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![temp.path().into()]).unwrap();
        let mut wrong = check(&temp.path().join("x"));
        let change = wrong.change.as_mut().unwrap();
        change.look = shell("echo '+ new'".into());
        change.make = shell("echo '+ new'; echo 'read-only' >&2; exit 1".into());
        app.overlay.open(Page::with(vec![wrong.clone()]));
        key(&mut app, Key::Enter);
        settle(&mut app);
        key(&mut app, Key::Enter);
        settle(&mut app);
        let preview = |app: &App| {
            let preview = app.overlay.get::<Page>().unwrap().preview.as_ref().unwrap();
            (preview.made, preview.text.clone().unwrap())
        };
        let (made, text) = preview(&app);
        assert!(!made && text.unwrap_err().contains("read-only"));
        // A look that fails has no change to agree to.
        wrong.change.as_mut().unwrap().look = shell("echo 'line 3: wrong' >&2; exit 1".into());
        app.overlay.open(Page::with(vec![wrong]));
        key(&mut app, Key::Enter);
        settle(&mut app);
        assert!(preview(&app).1.unwrap_err().contains("line 3"));
    }

    #[test]
    fn a_long_line_of_a_change_is_shown_to_its_end() {
        let all = rows("+ 가나다abc\n- x", 4);
        let text: Vec<_> = all.iter().map(|(_, r)| r.as_str()).collect();
        assert_eq!(text, ["+ 가", "나다", "abc", "- x"]);
        assert_eq!(all[2].0, Some('+'));
    }

    #[test]
    fn a_problem_its_command_and_its_button_fit_in_every_window() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![temp.path().into()]).unwrap();
        app.overlay
            .open(Page::with(vec![check(&temp.path().join("x"))]));
        for (width, height) in [(44, 10), (80, 24), (140, 40)] {
            draw(&mut app, width, height);
            let screen = app.layout.screen;
            for action in [
                Action::Submit,
                Action::Cancel,
                Action::Choice(0),
                Action::Choice(CHECK),
            ] {
                assert!(
                    visible(&app, screen, action),
                    "{action:?} at {width}x{height}"
                );
            }
        }
        key(&mut app, Key::Esc);
        assert!(!app.overlay.is_open());
    }
}
