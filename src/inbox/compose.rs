use crate::theme;
use crossterm::event::{
    Event, KeyCode as Key, KeyEventKind, KeyModifiers as Mod, MouseButton, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::Line,
    widgets::Block,
};
use ratatui_textarea::{CursorMove, TextArea, WrapMode};
use std::cell::Cell;

const MAX_BYTES: usize = 65_536;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Stay,
    Cancel,
    Submit(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Edit,
    Review,
    Discard,
}

#[derive(Default, Clone, Copy)]
struct Fields {
    body: Rect,
    action: Rect,
    back: Rect,
}

pub(super) struct Compose {
    title: String,
    draft: TextArea<'static>,
    mode: Cell<Mode>,
    error: Option<&'static str>,
    fields: Cell<Fields>,
}

impl Compose {
    pub(super) fn new(title: String) -> Self {
        let p = theme::get();
        let mut draft = TextArea::default();
        draft.set_wrap_mode(WrapMode::WordOrGlyph);
        draft.set_cursor_line_style(Style::new().bg(p.side));
        draft.set_cursor_style(Style::new().fg(p.base).bg(p.mint));
        draft.set_selection_style(Style::new().bg(p.selected));
        Self {
            title,
            draft,
            mode: Cell::new(Mode::Edit),
            error: None,
            fields: Cell::default(),
        }
    }

    fn set_mode(&self, mode: Mode) {
        self.mode.set(mode);
        self.fields.take();
    }

    // A refresh can invalidate a review between drawing and the next input.
    fn stop_stale_review(&self, can_submit: bool) -> bool {
        if !can_submit && self.mode.get() == Mode::Review {
            self.set_mode(Mode::Edit);
            return true;
        }
        false
    }

    pub(super) fn draw(&self, f: &mut Frame, area: Rect, can_submit: bool) {
        self.stop_stale_review(can_submit);
        let mode = self.mode.get();
        let p = theme::get();
        f.render_widget(Block::new().bg(p.base).fg(p.text), area);
        if area.width < 22 || area.height < 3 {
            self.fields.take();
            f.render_widget(Line::from("Enlarge to edit").fg(p.gold), area);
            return;
        }

        let header = Rect { height: 1, ..area };
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 2);
        let bar = Rect {
            y: body.bottom(),
            ..header
        };
        let accent = match mode {
            Mode::Edit => p.mint,
            Mode::Review => p.gold,
            Mode::Discard => p.red,
        };
        let title = match (mode, self.error) {
            (Mode::Discard, _) => Line::from("Discard this draft?").fg(accent),
            (_, Some(message)) => Line::from(message).fg(p.red),
            _ => Line::from(self.title.as_str()).fg(accent),
        };
        f.render_widget(title.bg(p.side).bold(), header);
        f.render_widget(&self.draft, body);
        f.render_widget(Block::new().bg(p.side), bar);
        if bar.width >= 44 {
            let hint = if mode == Mode::Edit {
                "Enter Newline"
            } else {
                "↑↓ Scroll"
            };
            f.render_widget(Line::from(hint).centered().fg(p.muted), bar);
        }

        let (action, back) = match (mode, area.width >= 30) {
            (Mode::Edit, true) => (" Ctrl+S Review ", " Esc Close "),
            (Mode::Edit, false) => ("^S Review", "Esc Close"),
            (Mode::Review, true) => (" Enter Confirm ", " Esc Edit "),
            (Mode::Review, false) => ("Enter OK", "Esc Edit"),
            (Mode::Discard, true) => (" Ctrl+D Discard ", " Esc Edit "),
            (Mode::Discard, false) => ("^D Discard", "Esc Edit"),
        };
        let action = if mode == Mode::Edit && !can_submit {
            ""
        } else {
            action
        };
        let left = |width| Rect { width, ..bar };
        let right = |width| Rect {
            x: bar.right() - width,
            width,
            ..bar
        };
        // Neither Review nor Close should confirm its own action on a double click.
        let (action_area, back_area) = if mode == Mode::Review {
            (right(action.len() as u16), left(back.len() as u16))
        } else {
            (left(action.len() as u16), right(back.len() as u16))
        };
        f.render_widget(Line::from(action).fg(p.base).bg(accent).bold(), action_area);
        f.render_widget(Line::from(back).fg(p.text).bg(p.selected), back_area);
        self.fields.set(Fields {
            body,
            action: action_area,
            back: back_area,
        });
    }

    fn back(&mut self) -> Outcome {
        match self.mode.get() {
            Mode::Edit if self.draft.is_empty() => return Outcome::Cancel,
            Mode::Edit => self.set_mode(Mode::Discard),
            Mode::Review | Mode::Discard => self.set_mode(Mode::Edit),
        }
        Outcome::Stay
    }

    fn advance(&mut self, can_submit: bool) -> Outcome {
        // Only confirm a decision that has actually been displayed.
        let shown = !self.fields.get().action.is_empty();
        match self.mode.get() {
            Mode::Discard if shown => {
                self.set_mode(Mode::Edit);
                return Outcome::Cancel;
            }
            Mode::Review if can_submit && shown => {
                self.set_mode(Mode::Edit);
                return Outcome::Submit(self.draft.lines().join("\n"));
            }
            Mode::Edit if can_submit => (),
            _ => return Outcome::Stay,
        }
        let text = self.draft.lines().join("\n");
        self.error = if text.trim().is_empty() {
            Some("Enter text first")
        } else if text.len() > MAX_BYTES {
            Some("Max 65536 bytes")
        } else {
            self.draft.cancel_selection();
            self.set_mode(Mode::Review);
            None
        };
        Outcome::Stay
    }

    pub(super) fn handle(&mut self, event: Event, can_submit: bool) -> Outcome {
        let stopped_review = self.stop_stale_review(can_submit);
        let mode = self.mode.get();
        match event {
            Event::Resize(..) => {
                self.fields.take();
            }
            Event::Paste(text) => {
                self.set_mode(Mode::Edit);
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
                {
                    self.error = Some("Unsafe control code");
                } else if text.len() > MAX_BYTES {
                    self.error = Some("Max 65536 bytes");
                } else {
                    self.error = None;
                    self.draft.insert_str(text);
                }
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let pressed = k.kind == KeyEventKind::Press;
                match (k.modifiers, k.code) {
                    (_, Key::Esc | Key::Enter) if stopped_review => (),
                    (_, Key::Esc) if pressed => return self.back(),
                    (Mod::CONTROL, Key::Char('s')) if pressed && mode == Mode::Edit => {
                        return self.advance(can_submit);
                    }
                    (Mod::NONE, Key::Enter) if pressed && mode == Mode::Review => {
                        return self.advance(can_submit);
                    }
                    (Mod::CONTROL, Key::Char('d')) if pressed && mode == Mode::Discard => {
                        return self.advance(can_submit);
                    }
                    (
                        _,
                        Key::Up
                        | Key::Down
                        | Key::Left
                        | Key::Right
                        | Key::Home
                        | Key::End
                        | Key::PageUp
                        | Key::PageDown,
                    ) => {
                        self.draft.input(k);
                    }
                    _ if mode != Mode::Edit => (),
                    (_, Key::Char(c)) if c.is_control() => (),
                    _ => {
                        self.error = None;
                        match (k.modifiers, k.code) {
                            (Mod::CONTROL, Key::Char('a')) => self.draft.select_all(),
                            (Mod::CONTROL, Key::Char('z')) => {
                                self.draft.undo();
                            }
                            (Mod::CONTROL, Key::Char('y')) => {
                                self.draft.redo();
                            }
                            _ => {
                                self.draft.input(k);
                            }
                        }
                    }
                }
            }
            Event::Mouse(m) => {
                let fields = self.fields.get();
                let point = (m.column, m.row).into();
                if m.kind == MouseEventKind::Down(MouseButton::Left) {
                    if fields.action.contains(point) {
                        return self.advance(can_submit);
                    }
                    if fields.back.contains(point) {
                        return self.back();
                    }
                    if fields.body.contains(point) {
                        let (y, x) = self.draft.scroll_offset();
                        let pos = self.draft.screen_to_data(
                            usize::from(y) + usize::from(m.row - fields.body.y),
                            usize::from(x) + usize::from(m.column - fields.body.x),
                        );
                        self.draft.cancel_selection();
                        self.draft
                            .move_cursor(CursorMove::Jump(pos.0 as u16, pos.1 as u16));
                    }
                } else if fields.body.contains(point) {
                    self.draft.input(m);
                }
            }
            _ => (),
        }
        Outcome::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, MouseEvent};
    use ratatui::{Terminal, backend::TestBackend};

    fn key(code: Key) -> Event {
        Event::Key(KeyEvent::new(code, Mod::NONE))
    }

    fn review() -> Event {
        Event::Key(KeyEvent::new(Key::Char('s'), Mod::CONTROL))
    }

    fn click(rect: Rect) -> Event {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: Mod::NONE,
        })
    }

    fn draw(editor: &Compose, width: u16, height: u16) -> Fields {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|f| editor.draw(f, Rect::new(4, 7, width, height), true))
            .unwrap();
        editor.fields.get()
    }

    fn screen(editor: &Compose, can_submit: bool) -> String {
        let mut terminal = Terminal::new(TestBackend::new(44, 4)).unwrap();
        terminal
            .draw(|f| editor.draw(f, f.area(), can_submit))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn multiline_reply_needs_a_displayed_confirmation_and_survives_submit() {
        let mut e = Compose::new("Reply to Q3".into());
        assert_eq!(
            e.handle(Event::Paste("안녕\r\n東京\ry".into()), true),
            Outcome::Stay
        );
        assert_eq!(e.handle(key(Key::Enter), true), Outcome::Stay);
        e.handle(key(Key::Char('界')), true);
        assert_eq!(e.handle(review(), true), Outcome::Stay);
        assert_eq!(e.handle(key(Key::Enter), true), Outcome::Stay);
        draw(&e, 50, 8);
        let repeat = KeyEvent::new_with_kind(Key::Enter, Mod::NONE, KeyEventKind::Repeat);
        assert_eq!(e.handle(Event::Key(repeat), true), Outcome::Stay);
        assert_eq!(e.handle(key(Key::Backspace), true), Outcome::Stay);
        let expected = "안녕\n東京\ny\n界";
        assert_eq!(
            e.handle(key(Key::Enter), true),
            Outcome::Submit(expected.into())
        );
        assert_eq!(e.draft.lines().join("\n"), expected);
        assert_eq!(e.mode.get(), Mode::Edit);
    }

    #[test]
    fn paste_during_confirmation_requires_fresh_review_and_escape_steps_back() {
        let mut e = Compose::new("Accept R4".into());
        e.handle(key(Key::Char('a')), true);
        e.handle(review(), true);
        let preview = draw(&e, 30, 4);
        assert_eq!(e.handle(Event::Paste("yes\n".into()), true), Outcome::Stay);
        assert_eq!(e.handle(click(preview.action), true), Outcome::Stay);
        assert_eq!(e.handle(key(Key::Enter), true), Outcome::Stay);
        assert_eq!(e.draft.lines(), ["ayes", "", ""]);
        e.handle(review(), true);
        assert_eq!(e.handle(key(Key::Esc), true), Outcome::Stay);
        assert_eq!(e.mode.get(), Mode::Edit);
    }

    #[test]
    fn escape_closes_empty_drafts_and_requires_explicit_discard_for_any_text() {
        let discard = || Event::Key(KeyEvent::new(Key::Char('d'), Mod::CONTROL));
        let mut e = Compose::new("Reply to Q3".into());
        assert_eq!(e.handle(key(Key::Esc), true), Outcome::Cancel);
        e.handle(key(Key::Enter), true);
        assert_eq!(e.handle(key(Key::Esc), true), Outcome::Stay);
        assert_eq!(e.handle(discard(), true), Outcome::Stay);
        let prompt = screen(&e, true);
        assert!(prompt.contains("Discard this draft?"));
        assert!(prompt.contains("Ctrl+D Discard") && prompt.contains("Esc Edit"));
        assert_eq!(e.handle(key(Key::Enter), true), Outcome::Stay);
        assert_eq!(e.handle(key(Key::Esc), true), Outcome::Stay);
        e.handle(key(Key::Char('a')), true);
        assert_eq!(e.draft.lines(), ["", "a"]);
        e.handle(key(Key::Esc), true);
        screen(&e, true);
        assert_eq!(e.handle(discard(), true), Outcome::Cancel);
    }

    #[test]
    fn stale_review_cannot_submit_by_key_or_click_before_redraw() {
        for mouse in [false, true] {
            let mut e = Compose::new("Accept R3".into());
            e.handle(Event::Paste("checked".into()), true);
            e.handle(review(), true);
            let preview = draw(&e, 44, 4);
            let submit = if mouse {
                click(preview.action)
            } else {
                key(Key::Enter)
            };
            assert_eq!(e.handle(submit, false), Outcome::Stay);
            assert_eq!(e.draft.lines(), ["checked"]);
            assert_eq!(e.mode.get(), Mode::Edit);
            assert_eq!(e.handle(review(), false), Outcome::Stay);
            assert_eq!(e.mode.get(), Mode::Edit);
        }
    }

    #[test]
    fn stale_draft_stays_editable_and_can_be_discarded_by_mouse() {
        let mut e = Compose::new("Reply to Q9".into());
        e.handle(Event::Paste("draft".into()), true);
        let edit = draw(&e, 44, 4);
        e.handle(click(edit.action), true);
        assert!(screen(&e, true).contains("Enter Confirm"));
        let stale = screen(&e, false);
        assert!(stale.contains("draft") && stale.contains("Esc Close"));
        assert!(!stale.contains("Review") && !stale.contains("Confirm"));
        let stale_fields = e.fields.get();
        assert!(stale_fields.action.is_empty());
        e.handle(key(Key::Char('!')), false);
        assert_eq!(e.draft.lines(), ["draft!"]);
        assert_eq!(e.handle(click(stale_fields.back), false), Outcome::Stay);
        assert!(screen(&e, false).contains("Ctrl+D Discard"));
        let prompt = e.fields.get();
        assert!(!prompt.action.intersects(stale_fields.back));
        assert_eq!(e.handle(click(prompt.back), false), Outcome::Stay);
        assert_eq!(e.mode.get(), Mode::Edit);
        assert_eq!(e.draft.lines(), ["draft!"]);
        e.handle(key(Key::Esc), false);
        screen(&e, false);
        assert_eq!(e.handle(click(prompt.action), false), Outcome::Cancel);
    }

    #[test]
    fn blank_unsafe_or_oversized_input_cannot_be_sent() {
        let mut e = Compose::new("Request changes to R8".into());
        for text in [
            " \t\n".into(),
            "\x1b[31m".into(),
            "界".repeat(MAX_BYTES / 3 + 1),
        ] {
            assert_eq!(e.handle(Event::Paste(text), true), Outcome::Stay);
            assert_eq!(e.handle(review(), true), Outcome::Stay);
            assert_eq!(e.mode.get(), Mode::Edit);
            assert!(e.error.is_some());
        }
    }

    #[test]
    fn long_review_can_be_read_without_editing_the_draft() {
        let mut e = Compose::new("Reply to Q8".into());
        let text = "first\nsecond\nthird\nlast";
        e.handle(Event::Paste(text.into()), true);
        draw(&e, 44, 4);
        e.handle(review(), true);
        draw(&e, 44, 4);
        assert!(e.draft.scroll_offset().0 > 0);
        for _ in 0..3 {
            e.handle(key(Key::Up), true);
        }
        draw(&e, 44, 4);
        assert_eq!(e.draft.scroll_offset().0, 0);
        assert_eq!(
            e.handle(key(Key::Enter), true),
            Outcome::Submit(text.into())
        );
    }

    #[test]
    fn pointer_tracks_wide_text_and_separate_buttons_even_in_a_small_area() {
        let mut e = Compose::new("Accept R2".into());
        e.handle(Event::Paste("原文".into()), true);
        let fields = draw(&e, 22, 3);
        e.handle(
            click(Rect {
                x: fields.body.x + 2,
                ..fields.body
            }),
            true,
        );
        e.handle(key(Key::Char('x')), true);
        assert_eq!(e.handle(click(fields.action), true), Outcome::Stay);
        assert_eq!(e.handle(click(fields.action), true), Outcome::Stay);
        let preview = draw(&e, 22, 3);
        assert!(!preview.action.intersects(fields.action));
        assert_eq!(e.handle(click(preview.back), true), Outcome::Stay);
        assert_eq!(e.mode.get(), Mode::Edit);
        draw(&e, 22, 3);
        e.handle(click(fields.action), true);
        draw(&e, 1, 1);
        assert_eq!(e.handle(click(preview.action), true), Outcome::Stay);
        assert_eq!(e.handle(key(Key::Enter), true), Outcome::Stay);
        let preview = draw(&e, 48, 6);
        assert_eq!(
            e.handle(click(preview.action), true),
            Outcome::Submit("原x文".into())
        );
    }
}
