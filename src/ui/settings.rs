use super::*;
use crate::settings::{Control, Dialog, Field, Theme, ThemePicker};
use ratatui::widgets::Borders;
use subline_terminal_proto::activity::{MotionStyle, TextEffect};

fn description(field: Field) -> (&'static str, &'static str) {
    match field {
        Field::Theme => ("Theme", "Choose a colour palette for the workbench."),
        Field::TerminalColors => (
            "Terminal colours",
            "Follow the workspace, keep original colours or choose a separate theme.",
        ),
        Field::TerminalTheme => (
            "Terminal theme",
            "Choose a palette for terminal panes only.",
        ),
        Field::Shortcuts => ("Shortcut hints", "Show keys beside workbench actions."),
        Field::Guides => (
            "Tree guides",
            "Connect projects, branches and sessions in Workspace.",
        ),
        Field::Usage => (
            "Usage limits",
            "Show available usage data in the status bar.",
        ),
        Field::Motion => (
            "Motion",
            "Animate activity marks, status text and previews.",
        ),
        Field::ActivityStyle => (
            "Activity style",
            "Click the sample to compare all eight styles.",
        ),
        Field::TextEffect => ("Working text", "Preview text effects for work in progress."),
        Field::WaitingEffect => (
            "Waiting text",
            "A steady ? and warm colours signal a request for input.",
        ),
        Field::Declared(setting) => (setting.name, setting.description),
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
    let title = if picker.field == Field::TerminalTheme {
        "Terminal themes"
    } else {
        "Colour themes"
    };
    row(f, inner, 0, title.fg(p.mint).bold());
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
        layout.add(area, Action::Preference(Control::Choose(picker.field, i)));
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
        if field == Field::ActivityStyle || field.effect_state().is_some() {
            spans.extend([keycap("Space"), " Styles  ".fg(p.muted)]);
        }
        if matches!(field, Field::Theme | Field::TerminalTheme) {
            spans.extend([keycap("Space"), " Themes  ".fg(p.muted)]);
        }
        spans.extend([
            keycap(&crate::keys::settings::DEFAULTS.key()),
            " Defaults  ".fg(p.muted),
        ]);
        spans.extend([
            keycap(&crate::keys::settings::SETUP.key()),
            " Setup  ".fg(p.muted),
        ]);
    }
    spans.extend([
        keycap("Esc"),
        " Back ".fg(p.muted),
        keycap("Enter"),
        " Apply".fg(p.muted),
    ]);
    Line::from(spans)
}

fn styles(f: &mut Frame, layout: &mut Layout, inner: Rect, index: usize, playing: bool) {
    let p = theme::get();
    let title = if playing {
        "Activity styles"
    } else {
        "Activity styles · Motion off"
    };
    row(f, inner, 0, title.fg(p.mint).bold());
    layout.button(
        f,
        cut(strip(inner, 0), inner.width - 7, 7),
        "Back",
        false,
        Action::Preference(Control::Back),
    );
    let width = (inner.width - 2) / 2;
    let step = ((inner.height - 2) / 4).min(5);
    let height = if step >= 4 { 3 } else { 1 };
    let offset = (inner.height - step * 3 - height) / 2;
    for (i, style) in MotionStyle::ALL.into_iter().enumerate() {
        let area = Rect::new(
            inner.x + (i as u16 % 2) * (width + 2),
            inner.y + offset + (i as u16 / 2) * step,
            width,
            height,
        );
        let selected = i == index;
        paint(f, area, if selected { p.selected } else { p.base });
        let line = strip(area, height / 2);
        let mark = cut(line, 2, 1);
        let sample = layout.indicators.preview(mark, style);
        row(
            f,
            mark,
            0,
            sample.fg(if selected { p.mint } else { p.blue }).bold(),
        );
        row(
            f,
            cut(line, 5, 8),
            0,
            style
                .name()
                .fg(if selected { p.mint } else { p.text })
                .bold(),
        );
        if width >= 31 {
            row(
                f,
                cut(line, width - 19, 15),
                0,
                layout.indicators.strip(style),
            );
        }
        if selected {
            row(f, cut(line, width - 3, 1), 0, "✓".fg(p.mint));
        }
        layout.add(area, Action::Preference(Control::Style(style)));
    }
    row(
        f,
        inner,
        inner.height - 1,
        Line::from(vec![
            keycap("←↑↓→"),
            " Move  ".fg(p.muted),
            keycap("Enter"),
            " Choose  ".fg(p.muted),
            keycap("Esc"),
            " Back".fg(p.muted),
        ]),
    );
}

fn effects(
    f: &mut Frame,
    layout: &mut Layout,
    inner: Rect,
    index: usize,
    state: State,
    playing: bool,
) {
    let p = theme::get();
    let title = if state == State::Waiting {
        "Waiting text"
    } else {
        "Working text"
    };
    let suffix = if playing { "" } else { " · Motion off" };
    row(f, inner, 0, format!("{title}{suffix}").fg(p.mint).bold());
    layout.button(
        f,
        cut(strip(inner, 0), inner.width - 7, 7),
        "Back",
        false,
        Action::Preference(Control::Back),
    );
    let count = TextEffect::ALL.len() as u16;
    let step = ((inner.height - 2) / count).min(3);
    let start = (inner.height - step * count) / 2;
    let waiting = state == State::Waiting;
    let message = if waiting {
        "Waiting for your reply"
    } else {
        "Checking local changes"
    };
    for (i, effect) in TextEffect::ALL.into_iter().enumerate() {
        let area = Rect::new(
            inner.x,
            inner.y + start + step * i as u16,
            inner.width,
            step,
        );
        let selected = i == index;
        paint(f, area, if selected { p.selected } else { p.base });
        let line = strip(area, (step - 1) / 2);
        let marker = if selected { "›" } else { " " };
        row(
            f,
            line,
            0,
            format!("{marker} {}", effect.name())
                .fg(if selected { p.mint } else { p.text })
                .bold(),
        );
        let text = cut(line, 14, line.width.saturating_sub(15));
        let sample = layout.indicators.sample(text, state, message, effect);
        row(f, text, 0, sample);
        layout.add(area, Action::Preference(Control::Effect(effect)));
    }
    row(
        f,
        inner,
        inner.height - 1,
        Line::from(vec![
            keycap("↑↓"),
            " Move  ".fg(p.muted),
            keycap("Enter"),
            " Choose  ".fg(p.muted),
            keycap("Esc"),
            " Back".fg(p.muted),
        ]),
    );
}

fn activity_style(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    area: Rect,
    focus: bool,
    field: Field,
) {
    let p = theme::get();
    let (width, arrow) = if area.width >= 70 { (29, 5) } else { (23, 3) };
    let slot = cut(area, area.width - width, width);
    for (i, label) in field.options().iter().enumerate() {
        let button = cut(slot, i as u16 * (width - arrow), arrow);
        layout.button(
            f,
            button,
            label,
            focus,
            Action::Preference(Control::Choose(field, i)),
        );
    }
    let body = cut(slot, arrow, width - 2 * arrow);
    paint(f, body, if focus { p.selected } else { p.base });
    if let Some(state) = field.effect_state() {
        let effect = TextEffect::ALL[field.selected(&app.preferences)];
        let text = cut(body, 2, body.width - 4);
        let sample = layout.indicators.sample(text, state, effect.name(), effect);
        row(f, text, 0, sample.bold());
        row(f, cut(body, body.width - 2, 2), 0, "▾".fg(p.mint));
        layout.add(body, Action::Preference(Control::Effects(field)));
        return;
    }
    layout.add(body, Action::Preference(Control::Styles));
    let sample = cut(body, 1, 1);
    row(
        f,
        sample,
        0,
        layout.indicators.busy(sample, "●").fg(p.blue).bold(),
    );
    row(
        f,
        cut(body, 3, 7),
        0,
        app.preferences.activity_style.name().fg(p.mint).bold(),
    );
    let position = field.selected(&app.preferences) + 1;
    row(
        f,
        body,
        0,
        Line::from(format!("{position}/{} ▾ ", MotionStyle::ALL.len()).fg(p.muted)).right_aligned(),
    );
}

/// The first row to draw, and the row its More button leads to. The last page
/// is always full, so the button before it goes to the last row.
fn page(focus: u16, scrolled: bool, count: u16, capacity: u16) -> (u16, Option<u16>) {
    let last = count.saturating_sub(capacity);
    let first = if scrolled && focus >= last {
        last
    } else {
        last.min(focus / capacity * capacity)
    };
    let next = first + capacity;
    let more = if next >= last { count - 1 } else { next };
    (first, (first < last).then_some(more))
}

pub(crate) fn draw(f: &mut Frame, layout: &mut Layout, app: &App, dialog: &Dialog) {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let wide = a.width >= 76;
    let detailed = wide && a.height >= 27;
    let w = a.width.min(80);
    let h = a.height.min(if detailed { 32 } else { 22 });
    let r = Rect::new(a.x + (a.width - w) / 2, a.y + (a.height - h) / 2, w, h);
    f.render_widget(ClearOverlay, r);
    f.render_widget(
        Block::bordered()
            .borders(if h <= 14 {
                Borders::LEFT | Borders::RIGHT
            } else {
                Borders::ALL
            })
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(p.muted))
            .bg(p.side)
            .fg(p.text),
        r,
    );
    let inner = inset(r, if wide { 3 } else { 2 }, u16::from(h > 14));
    if let Some(index) = dialog.styles {
        if let Some(state) = dialog.focus.effect_state() {
            effects(f, layout, inner, index, state, app.preferences.motion);
        } else {
            styles(f, layout, inner, index, app.preferences.motion);
        }
        return;
    }
    if let Some(picker) = &dialog.picker {
        themes(f, layout, inner, picker, detailed);
        return;
    }
    let header = strip(inner, 0);
    let fields = Field::visible(&app.preferences).count() as u16;
    let bottom = inner.height - 1;
    let capacity = bottom - 1;
    let overflow = fields.saturating_sub(capacity);
    let focus = Field::visible(&app.preferences)
        .position(|field| field == dialog.focus)
        .unwrap_or_default() as u16;
    let (first, next) = page(focus, dialog.scrolled, fields, capacity);
    let taken = if overflow > 0 { 14 } else { 4 };
    let heading = cut(header, 0, inner.width - taken - 8);
    let notice = if let Some(err) = &dialog.error {
        Some(Line::from(err.clone().fg(p.red)))
    } else if std::env::var("SLC_THEME").is_ok() {
        Some(Line::from(
            "SLC_THEME overrides the theme preset.".fg(p.gold),
        ))
    } else {
        None
    };
    let title = Line::from(vec![
        "Settings".bold().fg(p.mint),
        format!("   Theme · {}", theme::source()).fg(p.muted),
    ]);
    // At minimum height every row between the header and buttons is a setting.
    if fields >= capacity {
        row(f, heading, 0, notice.unwrap_or(title));
    } else {
        row(f, heading, 0, title);
        row(
            f,
            inner,
            bottom - 1,
            notice.unwrap_or_else(|| hints(wide, dialog.focus)),
        );
    }
    layout.button(
        f,
        cut(header, inner.width - taken - 7, 7),
        "Setup",
        false,
        Action::Preference(Control::Setup),
    );
    if overflow > 0 {
        let (label, target) = match next {
            Some(next) => (
                "More ↓",
                Field::visible(&app.preferences)
                    .nth(next.into())
                    .unwrap_or_else(Field::last),
            ),
            None => ("Top ↑", Field::Theme),
        };
        let button = cut(header, inner.width - 13, 9);
        layout.button(
            f,
            button,
            label,
            true,
            Action::Preference(Control::Jump(target)),
        );
    }
    layout.button(
        f,
        cut(header, inner.width - 3, 3),
        "×",
        false,
        Action::Preference(Control::Cancel),
    );

    let step = if detailed && inner.height >= fields * 3 + 3 {
        3
    } else if inner.height >= fields * 2 + 2 {
        2
    } else {
        1
    };
    let rows = if detailed {
        fields * step
    } else {
        (fields - 1) * step + 1
    };
    let start = 1 + inner.height.saturating_sub(rows + 3) / 2;
    for (i, field) in Field::visible(&app.preferences)
        .skip(first as usize)
        .take(capacity as usize)
        .enumerate()
    {
        let y = start + step * i as u16;
        let area = strip(inner, y);
        let (name, hint) = description(field);
        let name = if field == Field::TerminalColors && area.width < 54 {
            "Term"
        } else {
            name
        };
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
        if detailed && step > 1 {
            row(f, cut(inner, 2, inner.width), y + 1, hint.fg(p.muted));
        }
        if field == Field::ActivityStyle || field.effect_state().is_some() {
            activity_style(f, layout, app, area, focus, field);
            continue;
        }
        if matches!(field, Field::Theme | Field::TerminalTheme) {
            let (theme, sample, control) = if field == Field::TerminalTheme {
                (
                    app.preferences.terminal_theme,
                    theme::terminal(&app.preferences),
                    Control::TerminalThemes,
                )
            } else {
                (app.preferences.theme, p, Control::Themes)
            };
            let width = if wide { 36 } else { 24 };
            let slot = cut(area, area.width - width, width);
            paint(f, slot, if focus { p.selected } else { p.base });
            row(f, slot, 0, format!("  {}", theme.name()).fg(p.mint).bold());
            swatches(f, cut(slot, slot.width - 13, 8), sample);
            row(f, slot, 0, Line::from("▾  ".fg(p.mint)).right_aligned());
            layout.add(slot, Action::Preference(control));
            continue;
        }
        let options = field.options();
        let option_width = |label: &str| {
            if field == Field::TerminalColors {
                label.width() as u16 + if area.width < 54 { 1 } else { 2 }
            } else if options.len() > 2 {
                label.width() as u16 + 2
            } else if wide {
                9
            } else {
                7
            }
        };
        let mut x = area.width - options.iter().map(|label| option_width(label)).sum::<u16>();
        for (j, label) in options.iter().enumerate() {
            let size = option_width(label);
            let slot = cut(area, x, size);
            x += size;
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

    if detailed && start + rows <= bottom - 2 {
        row(
            f,
            inner,
            bottom - 2,
            if step > 1 {
                "─".repeat(inner.width as usize).fg(p.rule)
            } else {
                // No room for a line under each setting.
                description(dialog.focus).1.fg(p.muted)
            },
        );
    }
    let bar = strip(inner, bottom);
    layout.button(
        f,
        cut(bar, 0, 10),
        "Defaults",
        false,
        Action::Preference(Control::Defaults),
    );
    layout.button(
        f,
        cut(bar, 11, 6),
        "Keys",
        false,
        Action::Preference(Control::Keys),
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

    fn settings_event(app: &mut App, event: Event) {
        app.overlay_event(event).unwrap();
    }

    fn click(app: &mut App, control: Control) {
        let (area, _) = app
            .layout
            .targets
            .iter()
            .find(|(_, action)| *action == Action::Preference(control))
            .unwrap();
        settings_event(
            app,
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                row: area.y,
                column: area.x,
                modifiers: KeyModifiers::NONE,
            }),
        );
    }

    #[test]
    fn more_reaches_every_page_of_a_long_list() {
        assert_eq!(page(0, false, 8, 8), (0, None));
        assert_eq!(page(0, false, 11, 8), (0, Some(10)));
        assert_eq!(page(10, true, 11, 8), (3, None));
        assert_eq!(page(3, true, 11, 8), (3, None));
        assert_eq!(page(0, false, 30, 8), (0, Some(8)));
        assert_eq!(page(8, false, 30, 8), (8, Some(16)));
        assert_eq!(page(16, false, 30, 8), (16, Some(29)));
        assert_eq!(page(29, true, 30, 8), (22, None));
    }

    #[test]
    fn activity_style_cycles_with_live_preview_and_reverts_on_cancel() {
        use std::time::Duration;

        let mut app = App::new(vec![]).unwrap();
        let start = app.motion_start;
        let step = Motion::until_next(Duration::ZERO);
        let mut terminal = Terminal::new(TestBackend::new(44, 10)).unwrap();
        app.open_settings();
        let mut preview = |app: &mut App, elapsed| {
            let frame = terminal
                .draw(|f| app.layout = crate::ui::draw_at(f, app, start + elapsed))
                .unwrap();
            let (left, _) = app
                .layout
                .targets
                .iter()
                .find(|(_, action)| {
                    *action == Action::Preference(Control::Choose(Field::ActivityStyle, 0))
                })
                .unwrap();
            let glyph = frame.buffer[(left.right() + 1, left.y)].symbol();
            let style = app.preferences.activity_style;
            let expected = if app.preferences.motion {
                style.glyph(Motion::at(elapsed))
            } else {
                "●"
            };
            assert_eq!(glyph, expected);
            assert_eq!(app.layout.next_frame.is_some(), app.preferences.motion);
        };
        for style in MotionStyle::ALL {
            assert_eq!(app.preferences.activity_style, style);
            preview(&mut app, Duration::ZERO);
            preview(&mut app, step);
            click(&mut app, Control::Choose(Field::ActivityStyle, 1));
        }
        assert_eq!(app.preferences.activity_style, MotionStyle::default());
        settings_event(&mut app, Event::Key(KeyCode::Left.into()));
        assert_eq!(app.preferences.activity_style, MotionStyle::Scan);
        click(&mut app, Control::Choose(Field::Motion, 0));
        preview(&mut app, step);
        click(&mut app, Control::Defaults);
        assert_eq!(app.preferences.activity_style, MotionStyle::default());
        click(&mut app, Control::Choose(Field::ActivityStyle, 0));
        assert_eq!(app.preferences.activity_style, MotionStyle::Scan);
        click(&mut app, Control::Cancel);
        assert_eq!(app.preferences.activity_style, MotionStyle::default());
    }

    #[test]
    fn motion_preview_and_cancel_work_with_pointer_and_keyboard_at_each_height() {
        let mut app = App::new(vec![]).unwrap();
        for (w, h) in [44, 76]
            .into_iter()
            .flat_map(|w| (10..=28).map(move |h| (w, h)))
        {
            app.open_settings();
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let frame = terminal
                .draw(|frame| app.layout = crate::ui::draw(frame, &app))
                .unwrap();
            for (area, action) in &app.layout.targets {
                if let Action::Preference(Control::Choose(field, i)) = action {
                    let label: String = (area.left()..area.right())
                        .map(|x| frame.buffer[(x, area.y)].symbol())
                        .collect();
                    assert_eq!(label.trim(), field.options()[*i], "{field:?} at {w}×{h}");
                }
            }
            click(&mut app, Control::Choose(Field::Motion, 0));
            assert!(!app.preferences.motion);
            click(&mut app, Control::Cancel);
            assert!(app.preferences.motion);

            app.open_settings();
            let motion = Field::visible(&app.preferences)
                .position(|f| f == Field::Motion)
                .unwrap();
            for _ in 0..motion {
                settings_event(&mut app, Event::Key(KeyCode::Tab.into()));
            }
            settings_event(&mut app, Event::Key(KeyCode::Char(' ').into()));
            assert!(!app.preferences.motion);
            settings_event(&mut app, Event::Key(KeyCode::Esc.into()));
            assert!(app.preferences.motion);
        }
    }

    #[test]
    fn settings_preserve_colours_outside_the_popup() {
        let mut app = App::new(vec![]).unwrap();
        app.open_settings();
        let mut terminal = Terminal::new(TestBackend::new(120, 36)).unwrap();
        let frame = terminal
            .draw(|f| {
                let screen = f.area();
                f.render_widget(Block::new().fg(Color::Blue).bg(Color::Green), screen);
                draw(
                    f,
                    &mut Layout::default(),
                    &app,
                    app.overlay.get::<crate::settings::Dialog>().unwrap(),
                );
            })
            .unwrap();
        let cell = &frame.buffer[(0, 0)];
        assert_eq!(cell.fg, Color::Blue);
        assert_eq!(cell.bg, Color::Green);
    }

    #[test]
    fn terminal_theme_preview_is_independent_and_reversible() {
        use crate::settings::TerminalColors;

        for (w, h) in [(44, 10), (120, 32)] {
            let mut app = App::new(vec![]).unwrap();
            let original = app.preferences;
            let workspace = theme::get();
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut draw = |app: &mut App| {
                terminal
                    .draw(|f| app.layout = crate::ui::draw(f, app))
                    .unwrap();
            };
            app.open_settings();
            draw(&mut app);
            click(&mut app, Control::Choose(Field::TerminalColors, 2));
            assert_eq!(app.preferences.terminal_colors, TerminalColors::Custom);
            draw(&mut app);
            click(&mut app, Control::TerminalThemes);
            settings_event(&mut app, Event::Key(KeyCode::Right.into()));
            assert_eq!(app.preferences.terminal_theme, Theme::Terminal);
            assert_eq!(theme::get(), workspace);
            settings_event(&mut app, Event::Key(KeyCode::Esc.into()));
            assert_eq!(app.preferences.terminal_theme, original.terminal_theme);
            settings_event(&mut app, Event::Key(KeyCode::Char(' ').into()));
            draw(&mut app);
            click(
                &mut app,
                Control::Choose(Field::TerminalTheme, Theme::Paper as usize),
            );
            assert_eq!(app.preferences.terminal_theme, Theme::Paper);
            assert_eq!(app.preferences.theme, original.theme);
            assert_eq!(theme::get(), workspace);
            draw(&mut app);
            click(&mut app, Control::Choose(Field::TerminalColors, 1));
            assert_eq!(app.preferences.terminal_colors, TerminalColors::Original);
            draw(&mut app);
            assert!(
                !app.layout
                    .targets
                    .iter()
                    .any(|(_, a)| *a == Action::Preference(Control::TerminalThemes))
            );
            settings_event(&mut app, Event::Key(KeyCode::Right.into()));
            assert_eq!(app.preferences.terminal_colors, TerminalColors::Custom);
            assert_eq!(app.preferences.terminal_theme, Theme::Paper);
            settings_event(&mut app, Event::Key(KeyCode::Down.into()));
            settings_event(&mut app, Event::Key(KeyCode::Char(' ').into()));
            settings_event(&mut app, Event::Key(KeyCode::Right.into()));
            settings_event(&mut app, Event::Key(KeyCode::Enter.into()));
            assert_eq!(app.preferences.terminal_theme, Theme::Orchid);
            draw(&mut app);
            click(&mut app, Control::Cancel);
            assert_eq!(app.preferences, original);
        }
    }

    #[test]
    fn compact_custom_settings_scroll_with_buttons_wheel_and_keys() {
        let mut app = App::new(vec![]).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(44, 10)).unwrap();
        let mut draw = |app: &mut App| {
            terminal
                .draw(|f| app.layout = crate::ui::draw(f, app))
                .unwrap();
        };
        // Go on with the button or the wheel until the setting is on screen.
        let split = Field::Declared(&crate::diff::SPLIT);
        let targets = |app: &App| -> Vec<Action> {
            let targets = app.layout.targets.iter();
            targets.map(|(_, action)| *action).collect()
        };
        let shown = |app: &App| {
            let choose = Action::Preference(Control::Choose(split, 0));
            targets(app).contains(&choose)
        };
        app.open_settings();
        draw(&mut app);
        click(&mut app, Control::Choose(Field::TerminalColors, 2));
        draw(&mut app);
        while !shown(&app) {
            let more = targets(&app).into_iter().find_map(|action| match action {
                Action::Preference(Control::Jump(field)) if field != Field::Theme => Some(field),
                _ => None,
            });
            click(&mut app, Control::Jump(more.unwrap()));
            draw(&mut app);
        }
        click(
            &mut app,
            Control::Choose(Field::Declared(&crate::diff::SPLIT), 1),
        );
        assert!(app.preferences.on(&crate::diff::SPLIT));
        click(&mut app, Control::Jump(Field::Theme));
        draw(&mut app);
        for _ in 0..30 {
            if shown(&app) {
                break;
            }
            settings_event(
                &mut app,
                Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    row: 4,
                    column: 10,
                    modifiers: KeyModifiers::NONE,
                }),
            );
            draw(&mut app);
        }
        click(
            &mut app,
            Control::Choose(Field::Declared(&crate::diff::SPLIT), 0),
        );
        assert!(!app.preferences.on(&crate::diff::SPLIT));
        settings_event(&mut app, Event::Key(KeyCode::Home.into()));
        draw(&mut app);
        click(&mut app, Control::Themes);
        settings_event(&mut app, Event::Key(KeyCode::Esc.into()));
        settings_event(&mut app, Event::Key(KeyCode::End.into()));
        draw(&mut app);
        click(
            &mut app,
            Control::Choose(Field::Declared(&crate::diff::SPLIT), 1),
        );
        click(&mut app, Control::Jump(Field::Theme));
        draw(&mut app);
        click(&mut app, Control::TerminalThemes);
        settings_event(&mut app, Event::Key(KeyCode::Esc.into()));
        draw(&mut app);
        click(&mut app, Control::Defaults);
        assert_eq!(app.preferences, crate::settings::Preferences::default());
        assert_eq!(
            app.overlay.get::<crate::settings::Dialog>().unwrap().focus,
            Field::TerminalColors
        );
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
            settings_event(&mut app, Event::Key(KeyCode::Down.into()));
            assert_eq!(
                app.overlay
                    .get::<crate::settings::Dialog>()
                    .unwrap()
                    .picker
                    .as_ref()
                    .unwrap()
                    .index,
                2
            );
            click(&mut app, Control::Back);
            assert!(
                app.overlay
                    .get::<crate::settings::Dialog>()
                    .unwrap()
                    .picker
                    .is_none()
            );
            assert_eq!(theme::get(), initial);
            settings_event(&mut app, Event::Key(KeyCode::Char(' ').into()));
            draw_settings(&mut app, w, h);
            click(
                &mut app,
                Control::Choose(Field::Theme, Theme::Sage as usize),
            );
            assert!(
                app.overlay
                    .get::<crate::settings::Dialog>()
                    .unwrap()
                    .picker
                    .is_none()
            );
            app.close_overlay();
            assert_eq!(theme::get(), initial);
        }
    }
}
