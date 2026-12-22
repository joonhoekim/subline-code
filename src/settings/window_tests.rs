use crate::testing::*;

#[test]
fn style_gallery_previews_every_option_and_preserves_choices_on_back() {
    use settings::{Control, Field};
    use subline_terminal_proto::activity::MotionStyle;
    for (width, height) in [(44, 10), (76, 15), (120, 24), (120, 32)] {
        let mut app = App::new(vec![]).unwrap();
        app.open_settings();
        draw(&mut app, width, height);
        click(&mut app, Action::Preference(Control::Styles));
        draw(&mut app, width, height);
        assert!(app.layout.next_frame.is_some());
        for style in MotionStyle::ALL {
            click(&mut app, Action::Preference(Control::Style(style)));
            assert_eq!(app.preferences.activity_style, style);
            draw(&mut app, width, height);
            key(&mut app, Key::Char(' '));
            draw(&mut app, width, height);
        }
        key(&mut app, Key::Down);
        key(&mut app, Key::Esc);
        assert_eq!(app.preferences.activity_style, MotionStyle::Scan);
        key(&mut app, Key::Char(' '));
        key(&mut app, Key::Right);
        key(&mut app, Key::Enter);
        assert_eq!(app.preferences.activity_style, MotionStyle::Orbit);
        draw(&mut app, width, height);
        click(
            &mut app,
            Action::Preference(Control::Choose(Field::Motion, 0)),
        );
        click(&mut app, Action::Preference(Control::Styles));
        draw(&mut app, width, height);
        assert!(app.layout.next_frame.is_none());
        click(&mut app, Action::Preference(Control::Back));
        key(&mut app, Key::Esc);
        assert_eq!(app.preferences, settings::Preferences::default());
    }
}

#[test]
fn text_effects_preview_separately_and_keep_the_same_targets() {
    use settings::{Control, Field};
    use subline_terminal_proto::activity::TextEffect;
    for (width, height) in [(44, 10), (76, 15), (120, 32)] {
        let mut app = App::new(vec![]).unwrap();
        app.open_settings();
        draw(&mut app, width, height);
        // A small window has them on different pages.
        let show = |app: &mut App, field| {
            let focus = |app: &App| app.overlay.get::<settings::Dialog>().unwrap().focus;
            let count = Field::visible(&app.preferences).count();
            for _ in 0..count {
                if focus(app) == field {
                    break;
                }
                key(app, Key::Tab);
            }
            assert_eq!(focus(app), field);
            draw(app, width, height);
        };
        for field in [Field::TextEffect, Field::WaitingEffect] {
            show(&mut app, field);
            click(&mut app, Action::Preference(Control::Effects(field)));
            for effect in TextEffect::ALL {
                draw(&mut app, width, height);
                assert!(app.layout.next_frame.is_some());
                click(&mut app, Action::Preference(Control::Effect(effect)));
                assert_eq!(field.selected(&app.preferences), effect as usize);
                key(&mut app, Key::Char(' '));
            }
            key(&mut app, Key::Esc);
            key(&mut app, Key::Right);
            assert_eq!(
                field.selected(&app.preferences),
                TextEffect::Highlight as usize
            );
            key(&mut app, Key::Char(' '));
            key(&mut app, Key::Down);
            key(&mut app, Key::Enter);
            assert_eq!(
                field.selected(&app.preferences),
                TextEffect::Aurora as usize
            );
            draw(&mut app, width, height);
            click(&mut app, Action::Preference(Control::Choose(field, 0)));
            assert_eq!(
                field.selected(&app.preferences),
                TextEffect::Highlight as usize
            );
            draw(&mut app, width, height);
            if field == Field::TextEffect {
                assert_eq!(app.preferences.waiting_effect, TextEffect::Breathe);
            }
        }
        show(&mut app, Field::Motion);
        click(
            &mut app,
            Action::Preference(Control::Choose(Field::Motion, 0)),
        );
        show(&mut app, Field::WaitingEffect);
        click(
            &mut app,
            Action::Preference(Control::Effects(Field::WaitingEffect)),
        );
        draw(&mut app, width, height);
        assert!(app.layout.next_frame.is_none());
        click(&mut app, Action::Preference(Control::Back));
        key(&mut app, Key::Esc);
        assert_eq!(app.preferences, settings::Preferences::default());
    }
}

#[test]
fn settings_are_reachable_and_modal_even_in_compact_and_empty_workspaces() {
    use settings::{Control, Field};
    let root = tempfile::tempdir().unwrap();
    for paths in [vec![], vec![root.path().to_owned()]] {
        let mut app = App::new(paths).unwrap();
        for (width, height) in [(44, 10), (76, 15), (120, 24)] {
            draw(&mut app, width, height);
            click(&mut app, Action::Settings);
            draw(&mut app, width, height);
            let fields: Vec<_> = Field::visible(&app.preferences).collect();
            for field in fields {
                if field == Field::Theme {
                    continue;
                }
                key(&mut app, Key::Tab);
                draw(&mut app, width, height);
                assert_eq!(
                    app.overlay.get::<crate::settings::Dialog>().unwrap().focus,
                    field
                );
                for index in 0..field.options().len() {
                    let action = Action::Preference(Control::Choose(field, index));
                    assert!(
                        (0..height)
                            .any(|y| (0..width)
                                .any(|x| app.layout.hit((x, y).into()) == Some(action))),
                        "missing {action:?} at {width}×{height}"
                    );
                }
            }
            for control in [Control::Defaults, Control::Cancel, Control::Apply] {
                assert!(
                    (0..height).any(|y| (0..width).any(
                        |x| app.layout.hit((x, y).into()) == Some(Action::Preference(control))
                    ))
                );
            }
            key(&mut app, Key::Char('q'));
            assert!(app.overlay.is::<crate::settings::Dialog>());
            key(&mut app, Key::Home);
            draw(&mut app, width, height);
            click(
                &mut app,
                Action::Preference(Control::Choose(Field::Shortcuts, 1)),
            );
            assert!(app.show_keys());
            click(&mut app, Action::Preference(Control::Cancel));
            assert!(!app.show_keys());
            assert!(!app.overlay.is::<crate::settings::Dialog>());
            key(&mut app, Key::Char(','));
            key(&mut app, Key::Up);
            key(&mut app, Key::Right);
            assert!(app.preferences.on(&crate::diff::SPLIT));
            key(&mut app, Key::Esc);
            assert_eq!(app.preferences, settings::Preferences::default());
        }
    }
}

#[test]
fn settings_keep_terminal_input_and_focus_until_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.attached = true;
    draw(&mut app, 120, 24);
    click(&mut app, Action::Settings);
    assert!(app.attached);
    assert!(app.redraw_for_input(&Event::Key(Key::Esc.into())));
    app.handle(Event::Paste("input".into())).unwrap();
    key(&mut app, Key::Char('q'));
    app.handle(Event::Resize(44, 10)).unwrap();
    draw(&mut app, 44, 10);
    key(&mut app, Key::Esc);
    assert!(app.attached && !app.overlay.is::<crate::settings::Dialog>() && !app.interrupted);
}

#[test]
fn hover_and_tap_change_the_control_without_activating_on_motion() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().to_owned()]).unwrap();
    app.preferences.shortcuts = true;
    let mut terminal = Terminal::new(TestBackend::new(140, 24)).unwrap();
    let mut render = |app: &mut App| {
        terminal.draw(|f| app.layout = ui::draw(f, app)).unwrap();
        terminal.backend().buffer().clone()
    };
    let initial = render(&mut app);
    let at = (0..140)
        .find(|&x| {
            app.layout.hit((x, 0).into()) == Some(Action::View(ViewAction::Select(Panel::Agents)))
        })
        .unwrap();
    let hover = pointer_at((at, 0), MouseEventKind::Moved);
    assert!(app.redraw_for_input(&hover));
    app.handle(hover).unwrap();
    let hovered = render(&mut app);
    assert_ne!(initial[(at, 0)].bg, hovered[(at, 0)].bg);
    assert_eq!(app.current().panel, Panel::Files);
    assert!(!app.redraw_for_input(&pointer_at((at + 1, 0), MouseEventKind::Moved)));
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.handle(pointer_at((at, 0), kind)).unwrap();
    }
    let pressed = render(&mut app);
    assert_eq!(app.current().panel, Panel::Agents);
    assert_eq!(pressed[(at, 0)].bg, theme::get().blue);
    assert!(app.feedback.expire(Instant::now() + Duration::from_secs(1)));
    assert_ne!(render(&mut app)[(at, 0)].bg, pressed[(at, 0)].bg);
    app.handle(pointer_at((50, 20), MouseEventKind::Moved))
        .unwrap();
    let idle = render(&mut app);
    let key = (at..140).find(|&x| idle[(x, 0)].symbol() == "2").unwrap();
    assert_ne!(idle[(key, 0)].bg, idle[(key + 3, 0)].bg);
    assert_eq!(
        app.layout.hit((key, 0).into()),
        Some(Action::View(ViewAction::Select(Panel::Agents)))
    );
}
