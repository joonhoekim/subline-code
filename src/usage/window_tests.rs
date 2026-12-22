use crate::testing::*;

#[test]
fn usage_fits_beside_buttons_and_keeps_the_period_in_compact_windows() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let window = |used| {
        Some(usage::Window {
            used,
            reset: u64::MAX,
        })
    };
    app.usage.codex = usage::Limits {
        short: window(0),
        week: window(81),
    };
    app.usage.claude = usage::Limits {
        short: window(100),
        week: window(40),
    };
    for (width, expected) in [
        (140, &["CX 7d 81%", "CL 5h 100%"][..]),
        (82, &["CX 7d 81%", "CL 5h 100%"]),
        (44, &["Usage"]),
    ] {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal
            .draw(|frame| app.layout = ui::draw(frame, &app))
            .unwrap();
        let footer: String = (0..width)
            .map(|x| terminal.backend().buffer()[(x, 23)].symbol())
            .collect();
        for text in expected {
            let start = footer.find(text).unwrap_or_else(|| panic!("{footer}"));
            let start = footer[..start].chars().count() as u16;
            for x in start..start + text.len() as u16 {
                assert_eq!(app.layout.hit((x, 23).into()), Some(Action::Usage));
            }
        }
        let quit = footer.find("Quit").unwrap_or_else(|| panic!("{footer}"));
        let x = footer[..quit].chars().count() as u16;
        for col in x..x + 4 {
            assert_eq!(app.layout.hit((col, 23).into()), Some(Action::Quit));
        }
        assert!(footer.ends_with(" Settings "));
        assert_eq!(
            app.layout.hit((width - 2, 23).into()),
            Some(Action::Settings)
        );
    }
}

#[test]
fn usage_popup_captures_input_and_keeps_the_previous_focus() {
    let root = tempfile::tempdir().unwrap();
    for paths in [vec![], vec![root.path().to_owned()]] {
        let mut app = App::new(paths).unwrap();
        let attached = !app.trees.is_empty();
        app.attached = attached;
        app.usage.codex.short = Some(usage::Window {
            used: 45,
            reset: u64::MAX,
        });
        draw(&mut app, 120, 24);
        click(&mut app, Action::Usage);
        assert!(app.overlay.is::<crate::usage::Details>() && !app.layout.usage_area.is_empty());
        app.handle(Event::Paste("not for the terminal".into()))
            .unwrap();
        key(&mut app, Key::Char('q'));
        assert!(app.overlay.is::<crate::usage::Details>() && !app.interrupted);
        let area = app.layout.usage_area;
        let down = MouseEventKind::Down(MouseButton::Left);
        app.handle(pointer_at((area.x + 2, area.y + 1), down))
            .unwrap();
        assert!(app.overlay.is::<crate::usage::Details>());
        app.handle(pointer_at((118, 23), down)).unwrap();
        assert!(
            !app.overlay.is::<crate::usage::Details>()
                && !app.overlay.is::<crate::settings::Dialog>()
        );
        assert_eq!(app.attached, attached);
        app.attached = false;
        draw(&mut app, 44, 10);
        key(&mut app, Key::Char('U'));
        draw(&mut app, 44, 10);
        assert!(app.overlay.is::<crate::usage::Details>());
        key(&mut app, Key::Esc);
        assert!(!app.overlay.is::<crate::usage::Details>());
        app.preferences.usage = false;
        draw(&mut app, 120, 24);
        key(&mut app, Key::Char('U'));
        assert!(!app.overlay.is::<crate::usage::Details>());
        assert!((0..120).all(|x| app.layout.hit((x, 23).into()) != Some(Action::Usage)));
    }
}
