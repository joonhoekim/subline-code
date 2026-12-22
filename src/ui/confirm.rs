//! The question before something is removed.
use super::{projects::tail, *};
use crate::widgets::Confirm;

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, ask: &Confirm) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let width = a.width.min(76);
    // Ten rows fit the smallest window and up to three items.
    let height = (ask.items.len() as u16)
        .saturating_add(7)
        .clamp(10, a.height.clamp(10, 24));
    let dialog = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    );
    f.render_widget(ClearOverlay, dialog);
    f.render_widget(
        Block::bordered()
            .border_style(Style::new().fg(p.mint))
            .bg(p.side),
        dialog,
    );
    let r = inset(dialog, 2, 1);
    row(f, r, 0, ask.title.as_str().fg(p.mint).bold());
    row(f, r, 2, ask.note.as_str().fg(p.muted));
    let room = usize::from(r.height - 5);
    let hidden = ask.items.len().saturating_sub(room);
    let shown = if hidden > 0 { room - 1 } else { room };
    for (i, item) in ask.items.iter().take(shown).enumerate() {
        row(f, r, 3 + i as u16, tail(&clean(item), r.width).fg(p.text));
    }
    if hidden > 0 {
        let more = format!("and {} more", ask.items.len() - shown);
        row(f, r, 3 + shown as u16, more.fg(p.muted));
    }
    let bar = strip(r, r.height - 1);
    layout.shortcut(f, cut(bar, 0, 12), "Esc", "Cancel", false, Action::Cancel);
    let size = (ask.button.width() as u16 + 8).max(14);
    layout.shortcut(
        f,
        cut(bar, bar.width.saturating_sub(size), size),
        "Enter",
        ask.button,
        true,
        Action::Submit,
    );
    if let Some(error) = &app.error {
        let note = strip(r, r.height - 2);
        paint(f, note, p.side);
        row(f, note, 0, error.clone().fg(p.red));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::Flow;
    use crossterm::event::{Event, KeyCode as Key};
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn a_question_names_what_is_lost_and_runs_only_when_confirmed() {
        let mut app = App::new(vec![]).unwrap();
        let open = |app: &mut App, count: usize| {
            app.wide = false;
            app.overlay.open(Confirm {
                title: "Remove worktree?".into(),
                note: "Its uncommitted changes are lost.".into(),
                items: (0..count).map(|i| format!("파일-{i}")).collect(),
                button: "Remove",
                run: Box::new(|app| {
                    if app.offline {
                        app.offline = false;
                        return Err("Folder in use".into());
                    }
                    app.wide = true;
                    Ok(Flow::Close)
                }),
            });
        };
        let screen = |app: &mut App, w, h| {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let frame = terminal
                .draw(|f| app.layout = crate::ui::draw(f, app))
                .unwrap();
            let cells = frame.buffer.content.iter();
            cells
                .map(|c| c.symbol())
                .collect::<String>()
                .replace(' ', "")
        };
        open(&mut app, 3);
        let text = screen(&mut app, 44, 10);
        assert!(text.contains("파일-0") && text.contains("파일-2"), "{text}");
        app.handle(Event::Key(Key::Char('y').into())).unwrap();
        app.handle(Event::Key(Key::Esc.into())).unwrap();
        assert!(!app.overlay.is_open() && !app.wide);
        open(&mut app, 40);
        assert!(screen(&mut app, 44, 10).contains("and38more"));
        app.error = app.handle(Event::Key(Key::Enter.into())).err();
        assert!(app.overlay.is_open());
        assert!(screen(&mut app, 80, 30).contains("Folderinuse"));
        app.handle(Event::Key(Key::Enter.into())).unwrap();
        assert!(!app.overlay.is_open() && app.wide);
    }
}
