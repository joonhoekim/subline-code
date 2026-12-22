use super::*;
use crate::settings::{Control, Dialog, Field, Theme, ThemePicker};

fn description(field: Field) -> (&'static str, &'static str) {
    match field {
        Field::Theme => ("Theme", "Choose a colour palette for the workbench."),
        Field::Shortcuts => ("Shortcut hints", "Show keys beside workbench actions."),
        Field::Guides => (
            "Tree guides",
            "Connect projects, branches and sessions in Workspace.",
        ),
        Field::Usage => (
            "Usage limits",
            "Show available usage data in the status bar.",
        ),
        Field::Wrap => (
            "Word wrap",
            "Wrap long lines in newly opened files. Existing tabs keep their view.",
        ),
    }
}

fn swatches(f: &mut Frame, area: Rect, sample: theme::Theme) {
    let width = area.width / 4;
    for (i, colour) in [sample.mint, sample.blue, sample.gold, sample.red]
        .into_iter()
        .enumerate()
    {
        paint(f, cut(area, i as u16 * width, width), colour);
    }
}

fn themes(f: &mut Frame, layout: &mut Layout, inner: Rect, picker: &ThemePicker, detailed: bool) {
    let p = theme::get();
    row(f, inner, 0, "Colour themes".fg(p.mint).bold());
    layout.button(
        f,
        cut(strip(inner, 0), inner.width - 7, 7),
        "Back",
        false,
        Action::Preference(Control::Back),
    );
    let columns = (inner.width - 2) / 2;
    let step = if detailed {
        3
    } else if inner.height >= 12 {
        2
    } else {
        1
    };
    let start = if detailed {
        3
    } else {
        (inner.height - step * 4 - 1) / 2
    };
    for (i, preset) in Theme::ALL.into_iter().enumerate() {
        let selected = picker.index == i;
        let sample = picker.previews[i].as_ref().map_or(p, |s| s.sample());
        let area = Rect::new(
            inner.x + (i as u16 % 2) * (columns + 2),
            inner.y + start + (i as u16 / 2) * step,
            columns,
            if detailed { 2 } else { 1 },
        );
        paint(
            f,
            area,
            if selected {
                sample.selected
            } else {
                sample.base
            },
        );
        let marker = if selected { "› " } else { "  " };
        row(
            f,
            area,
            0,
            format!("{marker}{}", preset.name())
                .fg(if selected { sample.mint } else { sample.text })
                .bold(),
        );
        let width = if columns >= 30 { 12 } else { 8 };
        swatches(f, cut(strip(area, 0), columns - width - 1, width), sample);
        if detailed {
            let hint = match preset {
                Theme::Auto => "From theme.conf or SLT",
                Theme::Slt => "Current SLT palette",
                Theme::Default => "Original workbench colours",
                Theme::Terminal => "Host terminal colours",
                Theme::Midnight => "Dark navy and cyan",
                Theme::Glacier => "Light blue and cobalt",
                Theme::Ember => "Dark brown and peach",
                Theme::Paper => "Light ivory and rust",
                Theme::Orchid => "Dark violet and pink",
                Theme::Sage => "Light green and teal",
            };
            row(f, area, 1, format!("  {hint}").fg(sample.muted));
        }
        layout.add(area, Action::Preference(Control::Choose(Field::Theme, i)));
    }
    let last = inner.height - 1;
    if let Err(err) = &picker.previews[picker.index] {
        row(f, inner, last - 1, clean(err).fg(p.red));
    } else if detailed {
        row(
            f,
            inner,
            last - 2,
            "─".repeat(inner.width as usize).fg(p.rule),
        );
    }
    row(
        f,
        inner,
        last,
        Line::from(vec![
            keycap("←↑↓→"),
            " Preview   ".fg(p.muted),
            keycap("Enter"),
            " Choose   ".fg(p.muted),
            keycap("Esc"),
            " Back".fg(p.muted),
        ]),
    );
}

fn hints(wide: bool, field: Field) -> Line<'static> {
    let p = theme::get();
    let mut spans = vec![
        keycap("↑↓"),
        " Move  ".fg(p.muted),
        keycap("←→"),
        " Change  ".fg(p.muted),
    ];
    if wide {
        if field == Field::Theme {
            spans.extend([keycap("Space"), " Themes  ".fg(p.muted)]);
        }
        spans.extend([keycap("R"), " Defaults  ".fg(p.muted)]);
    }
    spans.extend([
        keycap("Esc"),
        " Back ".fg(p.muted),
        keycap("Enter"),
        " Apply".fg(p.muted),
    ]);
    Line::from(spans)
}

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, dialog: &Dialog) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    f.buffer_mut()
        .set_style(a, Style::new().fg(p.muted).bg(p.base));
    let wide = a.width >= 76;
    let detailed = wide && a.height >= 23;
    let w = a.width.min(80);
    let h = if detailed { 23 } else { a.height.min(16) };
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(ClearOverlay, r);
    f.render_widget(
        Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(p.muted))
            .bg(p.side)
            .fg(p.text),
        r,
    );
    let inner = inset(r, if wide { 3 } else { 2 }, 1);
    if let Some(picker) = &dialog.picker {
        themes(f, layout, inner, picker, detailed);
        return;
    }
    let header = strip(inner, 0);
    row(
        f,
        header,
        0,
        Line::from(vec![
            "Settings".bold().fg(p.mint),
            format!("   Theme · {}", theme::source()).fg(p.muted),
        ]),
    );
    layout.button(
        f,
        cut(header, inner.width - 3, 3),
        "×",
        false,
        Action::Preference(Control::Cancel),
    );

    let step = if detailed {
        3
    } else if h >= 15 {
        2
    } else {
        1
    };
    let start = if detailed {
        3
    } else if h >= 12 {
        2
    } else {
        1
    };
    for (i, field) in Field::ALL.into_iter().enumerate() {
        let y = start + step * i as u16;
        let area = strip(inner, y);
        let (name, hint) = description(field);
        let focus = dialog.focus == field;
        let marker = if focus { "› " } else { "  " };
        row(
            f,
            area,
            0,
            format!("{marker}{name}")
                .bold()
                .fg(if focus { p.mint } else { p.text }),
        );
        if detailed {
            row(f, cut(inner, 2, inner.width), y + 1, hint.fg(p.muted));
        }
        if field == Field::Theme {
            let width = if wide { 36 } else { 24 };
            let slot = cut(area, area.width - width, width);
            paint(f, slot, if focus { p.selected } else { p.base });
            row(
                f,
                slot,
                0,
                format!("  {}", app.preferences.theme.name())
                    .fg(p.mint)
                    .bold(),
            );
            swatches(f, cut(slot, slot.width - 13, 8), p);
            row(f, slot, 0, Line::from("▾  ".fg(p.mint)).right_aligned());
            layout.add(slot, Action::Preference(Control::Themes));
            continue;
        }
        let options = field.options();
        let size = if wide { 9 } else { 7 };
        let x = area.width - size * options.len() as u16;
        for (j, label) in options.iter().enumerate() {
            let slot = cut(area, x + size * j as u16, size);
            let selected = j == field.selected(&app.preferences);
            let (ink, bg) = if selected {
                if focus {
                    (p.base, p.mint)
                } else {
                    (p.mint, p.selected)
                }
            } else {
                (p.muted, p.base)
            };
            paint(f, slot, bg);
            let label = Line::from(*label).fg(ink).centered();
            row(f, slot, 0, if selected { label.bold() } else { label });
            layout.add(slot, Action::Preference(Control::Choose(field, j)));
        }
    }

    let bottom = inner.height - 1;
    let notice = if let Some(err) = &dialog.error {
        Line::from(err.clone().fg(p.red))
    } else if std::env::var("SLC_THEME").is_ok() {
        Line::from("SLC_THEME overrides the theme preset.".fg(p.gold))
    } else {
        hints(wide, dialog.focus)
    };
    if detailed {
        row(
            f,
            inner,
            bottom - 3,
            "─".repeat(inner.width as usize).fg(p.rule),
        );
    }
    row(f, inner, bottom - if detailed { 2 } else { 1 }, notice);
    let bar = strip(inner, bottom);
    layout.button(
        f,
        cut(bar, 0, 10),
        "Defaults",
        false,
        Action::Preference(Control::Defaults),
    );
    let cancel = cut(bar, bar.width - 22, 10);
    paint(f, cancel, p.rule);
    layout.button(
        f,
        cancel,
        "Cancel",
        false,
        Action::Preference(Control::Cancel),
    );
    let apply = cut(bar, bar.width - 10, 10);
    paint(f, apply, p.mint);
    row(
        f,
        apply,
        0,
        Line::from("Apply").centered().fg(p.base).bold(),
    );
    layout.add(apply, Action::Preference(Control::Apply));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::{Terminal, backend::TestBackend};

    fn click(app: &mut App, control: Control) {
        let (area, _) = app
            .layout
            .targets
            .iter()
            .find(|(_, action)| *action == Action::Preference(control))
            .unwrap();
        app.settings_event(Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            row: area.y,
            column: area.x,
            modifiers: KeyModifiers::NONE,
        }));
    }

    #[test]
    fn picker_has_tappable_samples_and_preserves_the_preview_on_back() {
        let mut app = App::new(vec![]).unwrap();
        let draw_settings = |app: &mut App, w, h| {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|frame| app.layout = crate::ui::draw(frame, app))
                .unwrap();
        };
        let initial = theme::get();
        for (w, h) in [(44, 10), (77, 16), (120, 30)] {
            app.open_settings();
            draw_settings(&mut app, w, h);
            click(&mut app, Control::Themes);
            draw_settings(&mut app, w, h);
            for (i, preset) in Theme::ALL.into_iter().enumerate() {
                let action = Action::Preference(Control::Choose(Field::Theme, i));
                let (area, _) = app
                    .layout
                    .targets
                    .iter()
                    .find(|(_, a)| *a == action)
                    .unwrap();
                assert!(area.width as usize >= preset.name().width() + 11);
                assert_eq!(
                    app.layout.hit((area.right() - 1, area.bottom() - 1).into()),
                    Some(action)
                );
                assert!(area.right() < w && area.bottom() < h);
            }
            app.settings_event(Event::Key(KeyCode::Down.into()));
            assert_eq!(
                app.settings
                    .as_ref()
                    .unwrap()
                    .picker
                    .as_ref()
                    .unwrap()
                    .index,
                2
            );
            click(&mut app, Control::Back);
            assert!(app.settings.as_ref().unwrap().picker.is_none());
            assert_eq!(theme::get(), initial);
            app.settings_event(Event::Key(KeyCode::Char(' ').into()));
            draw_settings(&mut app, w, h);
            click(
                &mut app,
                Control::Choose(Field::Theme, Theme::Sage as usize),
            );
            assert!(app.settings.as_ref().unwrap().picker.is_none());
            app.cancel_settings();
            assert_eq!(theme::get(), initial);
        }
    }
}
