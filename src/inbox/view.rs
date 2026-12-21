use super::{Action, Browser, Detail, Inbox, Item, Kind, id};
use crate::{sessions::clean, theme, ui::wrap_lines};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Stylize},
    text::Line,
    widgets::Block,
};
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub struct Layout {
    pub(super) ready: bool,
    pub(super) page: usize,
    pub(super) body: Rect,
    end: usize,
    first: usize,
    targets: Vec<(Rect, Action)>,
}

impl Layout {
    pub(super) fn scroll(&self, top: &mut usize, delta: i32) {
        *top = (*top)
            .min(self.end)
            .saturating_add_signed(delta as isize)
            .min(self.end);
    }

    pub(super) fn visible_index(&self, index: usize) -> usize {
        index.clamp(self.first, self.first + self.page.saturating_sub(1))
    }

    pub(super) fn hit(&self, x: u16, y: u16) -> Option<Action> {
        self.targets
            .iter()
            .find(|(a, _)| a.contains((x, y).into()))
            .map(|(_, action)| *action)
    }
    fn buttons(&mut self, f: &mut Frame, area: Rect, commands: &[(&str, Action)]) {
        let p = theme::get();
        f.render_widget(Block::new().bg(p.side), area);
        let mut x = area.x;
        for &(label, action) in commands {
            let width = label.width() as u16 + 2;
            let button = Rect::new(x, area.y, width, 1);
            if button.right() > area.right() {
                break;
            }
            let color = match action {
                Action::Revise => p.gold,
                Action::Back => p.text,
                _ => p.mint,
            };
            f.render_widget(
                Line::from(label).centered().bg(p.selected).fg(color).bold(),
                button,
            );
            self.targets.push((button, action));
            x += width + 1;
        }
    }
}

fn summary(item: &Item) -> (String, Color, &str) {
    let p = theme::get();
    match &item.kind {
        Kind::Question { id, body } => (format!("Q{id} Question"), p.gold, body),
        Kind::Review { result, .. } => ("Review".into(), p.mint, result),
        Kind::Undelivered {
            id,
            body,
            delivered,
            ..
        } => (
            format!(
                "Q{id} {}",
                if *delivered {
                    "Unconfirmed"
                } else {
                    "Undelivered"
                }
            ),
            p.red,
            body,
        ),
    }
}

impl Inbox {
    pub fn label(&self) -> String {
        if self.error.is_some() {
            return "i Inbox !".into();
        }
        let count = self.items.len()
            - self
                .seen
                .iter()
                .filter(|i| matches!(i, super::Id::Delivery(_)))
                .count();
        if count == 0 {
            return "i Inbox".into();
        }
        format!("i Inbox {count}")
    }

    pub fn draw(&self, f: &mut Frame) -> Layout {
        let p = theme::get();
        let area = f.area();
        let mut layout = Layout::default();
        if area.width < 44 || area.height < 10 {
            f.render_widget(Line::from("Resize to 44 × 10 or larger").fg(p.gold), area);
            return layout;
        }
        layout.ready = true;
        let header = Rect { height: 1, ..area };
        let mut body = Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 1);
        let unread = self.items.len().saturating_sub(self.seen.len());
        let title = match &self.detail {
            Some(d) if d.preview().is_some() && header.width < 60 => {
                format!(" T{} R{} · Review", d.item.task, d.item.run)
            }
            Some(d) => format!(
                " Inbox  /  T{}  R{}  ·  {}",
                d.item.task,
                d.item.run,
                summary(&d.item).0
            ),
            None => format!(
                " Inbox  ·  This window   {} items   {} new",
                self.items.len(),
                unread
            ),
        };
        f.render_widget(Line::from(title).fg(p.mint).bg(p.side).bold(), header);
        if let Some(d) = &self.detail
            && let Some(browser) = &d.browser
        {
            browser.draw(
                f,
                body,
                &mut layout,
                d.preview().unwrap(),
                self.current(&d.item),
            );
            return layout;
        }
        if let Some(d) = &self.detail
            && let Some(changes) = &d.changes
        {
            f.render_widget(
                Line::from(format!(
                    " T{} R{}  ·  {}",
                    d.item.task,
                    d.item.run,
                    clean(&d.item.root.to_string_lossy())
                ))
                .fg(p.mint)
                .bg(p.side)
                .bold(),
                header,
            );
            changes.draw(
                f,
                Rect {
                    y: body.y,
                    height: body.height,
                    ..area
                },
            );
            return layout;
        }
        let message = if self.saving.is_some() {
            Some(("Saving…", p.blue))
        } else if let Some(notice) = self.notice.as_deref().filter(|_| self.detail.is_some()) {
            Some((notice, p.red))
        } else if let Some(e) = &self.error {
            Some((e.as_str(), p.red))
        } else if self.detail.as_ref().is_some_and(|d| !self.current(&d.item)) {
            Some(("No longer pending · actions disabled", p.gold))
        } else {
            self.notice.as_deref().map(|msg| (msg, p.gold))
        };
        if let Some((msg, color)) = message {
            f.render_widget(Line::from(msg).fg(color), Rect { height: 1, ..body });
            body.y += 1;
            body.height -= 1;
        }
        let draft = self.detail.as_ref().and_then(|d| d.draft.as_ref());
        let bottom = if draft.is_some() {
            (body.height / 2).clamp(4, 10)
        } else {
            1
        };
        body.height -= bottom;
        layout.body = body;
        let bar = Rect::new(area.x, body.bottom(), area.width, bottom);
        if let Some(d) = &self.detail {
            d.draw(f, body, &mut layout);
            if let Some(draft) = draft {
                draft
                    .editor
                    .draw(f, bar, self.current(&d.item) && self.saving.is_none());
            } else {
                let mut buttons = vec![("Esc Back", Action::Back)];
                if self.current(&d.item) {
                    if d.preview().is_some() {
                        let button = Rect::new(header.right() - 11, header.y, 11, 1);
                        layout.buttons(f, button, &[("b Browser", Action::Browser)]);
                    }
                    match d.item.kind {
                        Kind::Question { .. } => buttons.push(("r Reply", Action::Reply)),
                        Kind::Review { .. } => buttons.extend([
                            ("d Diff", Action::Diff),
                            ("a Accept", Action::Accept),
                            (
                                if bar.width >= 55 {
                                    "x Request changes"
                                } else {
                                    "x Revise"
                                },
                                Action::Revise,
                            ),
                        ]),
                        _ => (),
                    }
                }
                layout.buttons(f, bar, &buttons);
            }
        } else {
            self.list(f, body, &mut layout);
            let mut buttons = vec![("Esc Close", Action::Back)];
            if !self.items.is_empty() {
                buttons.push(("Enter View", Action::Open(layout.visible_index(self.index))));
            }
            layout.buttons(f, bar, &buttons);
        }
        layout
    }

    fn list(&self, f: &mut Frame, area: Rect, layout: &mut Layout) {
        let p = theme::get();
        if self.items.is_empty() {
            let line = if self.error.is_some() {
                "Inbox unavailable"
            } else if self.loaded {
                "No pending items in this window"
            } else {
                "Loading inbox…"
            };
            f.render_widget(Line::from(line).fg(p.muted), area);
            return;
        }
        let page = usize::from(area.height / 2);
        layout.page = page;
        let first = self.viewport.layout(self.items.len(), page, self.index);
        layout.first = first;
        for (offset, (i, item)) in self
            .items
            .iter()
            .enumerate()
            .skip(first)
            .take(page)
            .enumerate()
        {
            let rect = Rect::new(area.x, area.y + 2 * offset as u16, area.width, 2);
            layout.targets.push((rect, Action::Open(i)));
            if i == layout.visible_index(self.index) {
                f.render_widget(Block::new().bg(p.selected), rect);
            }
            let (label, color, text) = summary(item);
            let marker = if self.seen.contains(&id(item)) {
                "  "
            } else {
                "● "
            };
            let folder = item.root.file_name().unwrap_or(item.root.as_os_str());
            let line = Line::from(vec![
                marker.fg(p.blue),
                label.fg(color).bold(),
                format!("  T{} R{}  ", item.task, item.run).fg(p.muted),
                clean(&folder.to_string_lossy()).fg(p.text),
                format!("  ·  {}", clean(&item.owner)).fg(p.muted),
            ]);
            f.render_widget(line, Rect { height: 1, ..rect });
            let preview = clean(text.lines().next().unwrap_or(""));
            f.render_widget(
                Line::from(format!("  {preview}")).fg(p.text),
                Rect {
                    y: rect.y + 1,
                    height: 1,
                    ..rect
                },
            );
        }
    }
}

impl Browser {
    fn draw(
        &self,
        f: &mut Frame,
        area: Rect,
        layout: &mut Layout,
        (url, host, live): (&str, &str, bool),
        current: bool,
    ) {
        let p = theme::get();
        let mut buttons = vec![("Esc Back", Action::Back)];
        let mut lines = Vec::new();
        wrap_lines(&mut lines, area.width, &format!("Server  {host}"), p.mint);
        wrap_lines(&mut lines, area.width, url, p.text);
        let fits = lines.len() <= usize::from(area.height - 2);
        let message = match self {
            Self::Confirm { shown } => {
                shown.set(current && fits);
                if !current {
                    ("Review no longer current", p.gold)
                } else if !fits {
                    ("Resize to show the full URL before opening", p.gold)
                } else {
                    buttons.push(("o Open", Action::ConfirmBrowser));
                    (
                        if live {
                            "Show the member's original tab?"
                        } else {
                            "Open this URL in an external browser?"
                        },
                        p.gold,
                    )
                }
            }
            Self::Opening(_) => {
                buttons.clear();
                (
                    if live {
                        "Activating the original tab…"
                    } else {
                        "Opening in external browser…"
                    },
                    p.blue,
                )
            }
            Self::Finished(Ok(())) => (
                if live {
                    "Activation requested for original tab"
                } else {
                    "Sent to external browser"
                },
                p.mint,
            ),
            Self::Finished(Err(error)) => (error.as_str(), p.red),
        };
        f.render_widget(
            Line::from(message.0).fg(message.1).bold(),
            Rect { height: 1, ..area },
        );
        if fits {
            for (row, line) in area.rows().skip(1).zip(lines) {
                f.render_widget(line, row);
            }
        }
        layout.buttons(
            f,
            Rect::new(area.x, area.bottom() - 1, area.width, 1),
            &buttons,
        );
    }
}

impl Detail {
    fn draw(&self, f: &mut Frame, area: Rect, layout: &mut Layout) {
        let p = theme::get();
        let mut lines = Vec::new();
        let mut add = |value: &str, color| {
            for part in value.split('\n') {
                wrap_lines(&mut lines, area.width, &clean(part), color);
            }
        };
        let item = &self.item;
        add(
            &format!("{}  ·  {}", item.root.display(), item.owner),
            p.muted,
        );
        add(&item.goal, p.blue);
        add("", p.text);
        match &item.kind {
            Kind::Question { body, .. } => add(body, p.text),
            Kind::Review {
                result,
                evidence,
                preview,
                tab,
            } => {
                add(result, p.text);
                add("\nEvidence", p.mint);
                add(evidence, p.text);
                if let Some(url) = preview {
                    add(
                        if tab.is_some() {
                            "\nLive tab"
                        } else {
                            "\nPreview"
                        },
                        p.mint,
                    );
                    add(url, p.text);
                }
                add(
                    "\nRequesting changes retires the run. It does not end the process.",
                    p.gold,
                );
            }
            Kind::Undelivered {
                body,
                answer,
                delivered,
                ..
            } => {
                add(body, p.text);
                add("\nReply", p.mint);
                add(answer, p.text);
                add(
                    if *delivered {
                        "\nThe run stopped before the member acknowledged this reply."
                    } else {
                        "\nThe run stopped before the member received this reply."
                    },
                    p.gold,
                );
                add(
                    "Check the old process before reassigning. This notice remains until the next run.",
                    p.muted,
                );
            }
        }
        layout.page = area.height as usize;
        if lines.len() > layout.page {
            layout.page -= 1;
            layout.end = lines.len() - layout.page;
            let line = format!(
                "PgUp PgDn   {}/{}",
                self.top.min(layout.end) + 1,
                layout.end + 1
            );
            f.render_widget(
                Line::from(line).fg(p.muted),
                Rect {
                    y: area.bottom() - 1,
                    height: 1,
                    ..area
                },
            );
        }
        for (row, line) in area
            .rows()
            .take(layout.page)
            .zip(lines.into_iter().skip(self.top.min(layout.end)))
        {
            f.render_widget(line, row);
        }
    }
}
