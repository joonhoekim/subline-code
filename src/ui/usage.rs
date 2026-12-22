//! Compact limits in the status bar and the local reset schedule above it.
use super::*;
use crate::usage::{Limits, Usage};
use nix::libc;
use std::time::{SystemTime, UNIX_EPOCH};

struct Service {
    symbol: &'static str,
    tag: &'static str,
    name: &'static str,
    color: Color,
    limits: Limits,
}

fn services(usage: Usage) -> impl Iterator<Item = Service> {
    let p = theme::get();
    [
        Service {
            symbol: "◉",
            tag: "CX",
            name: "Codex",
            color: p.blue,
            limits: usage.codex,
        },
        Service {
            symbol: "✳",
            tag: "CL",
            name: "Claude",
            color: p.gold,
            limits: usage.claude,
        },
    ]
    .into_iter()
    .filter(|s| s.limits != Limits::default())
}

fn ink(used: u8) -> Color {
    let p = theme::get();
    match used {
        100.. => p.red,
        80.. => p.gold,
        _ => p.mint,
    }
}

pub(super) fn badges(f: &mut Frame, layout: &mut Layout, bar: Rect, usage: Usage) -> u16 {
    let count = services(usage).count() as u16;
    if count == 0 || bar.width < 5 {
        return 0;
    }
    let mut parts = vec![];
    // Reserve room for 100% before choosing a format. A changing percentage
    // should not make a second provider or the period disappear.
    let budget = (bar.width.saturating_add(1)) / count;
    if budget < 8 {
        parts.push("Usage".fg(theme::get().text));
    } else {
        for s in services(usage) {
            let (period, used) = match (s.limits.short, s.limits.week) {
                (Some(a), Some(b)) if b.used > a.used => ("7d", b.used),
                (Some(a), _) => ("5h", a.used),
                (None, Some(b)) => ("7d", b.used),
                (None, None) => continue,
            };
            if !parts.is_empty() {
                parts.push(Span::raw(if budget >= 15 { "   " } else { " " }));
            }
            if budget >= 10 {
                parts.push(format!("{} ", s.symbol).fg(s.color));
            }
            parts.push(s.tag.fg(s.color).bold());
            if budget >= 13 {
                parts.push(format!(" {period}").fg(theme::get().text));
            }
            parts.push(format!(" {used}%").fg(ink(used)).bold());
        }
    }
    let line = Line::from(parts);
    let width = bar.width.min(line.width() as u16 + 2);
    let area = cut(bar, bar.width - width, width);
    row(f, area, 0, line.centered());
    layout.add(area, Action::Usage);
    width
}

pub(crate) fn local_time(seconds: u64) -> Option<String> {
    let timestamp = libc::time_t::try_from(seconds).ok()?;
    let mut result = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers remain valid throughout the call. localtime_r
    // initialises the destination on success, including the reset date's DST.
    let tm = unsafe {
        if libc::localtime_r(&timestamp, result.as_mut_ptr()).is_null() {
            return None;
        }
        result.assume_init()
    };
    let year = tm.tm_year.checked_add(1900)?;
    (year <= 9999).then(|| {
        format!(
            "{year:04}-{:02}-{:02} {:02}:{:02}",
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min
        )
    })
}

fn remaining(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    match minutes {
        0 => "Now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {:02}m", minutes / 60, minutes % 60),
        _ => format!("{}d {:02}h", minutes / 1440, minutes / 60 % 24),
    }
}

pub(crate) fn details(f: &mut Frame, layout: &mut Layout, usage: Usage) -> Rect {
    let p = theme::get();
    let a = f.area();
    layout.targets.clear();
    let count = services(usage).count() as u16;
    let roomy = a.height >= 12;
    let w = a.width.min(64);
    let h = (if roomy { 5 + count * 3 } else { 4 + count * 2 })
        .max(6)
        .min(a.height - 1);
    let outer = Rect::new(a.right() - w, a.bottom() - h - 1, w, h);
    f.render_widget(ClearOverlay, outer);
    f.render_widget(
        Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::new().fg(p.muted))
            .bg(p.side)
            .fg(p.text),
        outer,
    );
    let inner = inset(outer, 2, 1);
    row(f, inner, 0, "Usage limits".fg(p.mint).bold());
    layout.button(
        f,
        cut(strip(inner, 0), inner.width - 3, 3),
        "×",
        false,
        Action::Usage,
    );
    if count == 0 {
        row(f, inner, 2, "No active usage reports".fg(p.muted));
        return outer;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let meter = inner.width >= 60;
    let countdown = inner.width >= 50;
    let reset = if meter { 32 } else { 22 };
    let used = if meter { 26 } else { 17 };
    let mut y = if roomy { 2 } else { 1 };
    let field =
        |f: &mut Frame, y, x, value: Span| row(f, cut(strip(inner, y), x, inner.width), 0, value);
    for (x, title) in [
        (0, "Service"),
        (10, "Period"),
        (used, "Used"),
        (reset, "Resets (local)"),
    ] {
        field(f, y, x, title.fg(p.muted));
    }
    if countdown {
        field(f, y, reset + 18, "Time left".fg(p.muted));
    }
    y += 1;
    for (i, s) in services(usage).enumerate() {
        if roomy && i > 0 {
            row(f, inner, y, "─".repeat(inner.width as usize).fg(p.rule));
            y += 1;
        }
        field(
            f,
            y,
            0,
            format!("{} {}", s.symbol, s.name).fg(s.color).bold(),
        );
        for (period, value) in [("5h", s.limits.short), ("7d", s.limits.week)] {
            field(f, y, 11, period.fg(p.text));
            if let Some(value) = value {
                let color = ink(value.used);
                if meter {
                    let n = (value.used as usize * 8 + 50) / 100;
                    field(f, y, 17, "━".repeat(8).fg(p.rule));
                    field(f, y, 17, "━".repeat(n).fg(color));
                }
                field(f, y, used, format!("{:>3}%", value.used).fg(color).bold());
                if let Some(date) = local_time(value.reset) {
                    field(f, y, reset, date.fg(p.text));
                    if countdown {
                        field(
                            f,
                            y,
                            reset + 18,
                            remaining(value.reset.saturating_sub(now)).fg(p.muted),
                        );
                    }
                } else {
                    field(f, y, reset, "Unknown".fg(p.muted));
                }
            } else {
                field(f, y, 17, "No report".fg(p.muted));
            }
            y += 1;
        }
    }
    outer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Window;
    use ratatui::{Terminal, backend::TestBackend};

    const RESET: u64 = 1_800_000_000;

    fn snapshot() -> Usage {
        let limit = |used| Some(Window { used, reset: RESET });
        Usage {
            codex: Limits {
                short: limit(7),
                week: limit(83),
            },
            claude: Limits {
                short: limit(100),
                week: None,
            },
        }
    }

    #[test]
    fn summaries_keep_the_busiest_period_and_a_clickable_fallback() {
        for (width, expected) in [
            (4, ""),
            (5, "Usage"),
            (15, "CX 83% CL 100%"),
            (19, "◉ CX 83% ✳ CL 100%"),
            (25, "◉ CX 7d 83% ✳ CL 5h 100%"),
        ] {
            let mut terminal = Terminal::new(TestBackend::new(40, 1)).unwrap();
            let mut layout = Layout::default();
            let mut used = 0;
            terminal
                .draw(|f| {
                    used = badges(f, &mut layout, Rect::new(3, 0, width, 1), snapshot());
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            assert_eq!(text.trim(), expected);
            assert!(used <= width);
            for x in 0..40 {
                assert_eq!(
                    layout.hit((x, 0).into()),
                    (3 + width - used..3 + width)
                        .contains(&x)
                        .then_some(Action::Usage)
                );
            }
        }
    }

    #[test]
    fn details_show_both_reset_dates_and_unavailable_periods_even_in_compact_windows() {
        for (width, height) in [(44, 10), (54, 12), (90, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut layout = Layout::default();
            let screen = Rect::new(0, 0, width, height);
            layout.add(screen, Action::Quit);
            let mut rect = Rect::default();
            terminal
                .draw(|f| rect = details(f, &mut layout, snapshot()))
                .unwrap();
            assert_eq!(rect.bottom(), height - 1);
            assert_eq!(rect.right(), width);
            let buffer = terminal.backend().buffer();
            let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
            for label in [
                "Resets (local)",
                "Codex",
                "Claude",
                "5h",
                "7d",
                "7%",
                "83%",
                "100%",
                "No report",
            ] {
                assert!(text.contains(label), "{label} not found");
            }
            let date = local_time(RESET).unwrap();
            assert_eq!(date.len(), 16);
            assert_eq!(text.matches(&date).count(), 3);
            assert_eq!(layout.hit((0, 0).into()), None);
            let close = rect
                .positions()
                .find(|&at| buffer[at].symbol() == "×")
                .unwrap();
            assert_eq!(layout.hit(close), Some(Action::Usage));
        }
    }

    #[test]
    fn countdown_rounds_up_and_invalid_timestamps_do_not_wrap() {
        assert_eq!(remaining(0), "Now");
        assert_eq!(remaining(1), "1m");
        assert_eq!(remaining(3_601), "1h 01m");
        assert_eq!(remaining(90_000), "1d 01h");
        assert!(local_time(u64::MAX).is_none());
    }
}
