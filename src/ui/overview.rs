use super::*;
use crate::tree::fit;

pub(super) fn overview(f: &mut Frame, layout: &mut Layout, app: &App) {
    let palette = theme::get();
    let w = app.current();
    let body = layout.body;
    let roomy = body.height >= 11;
    let pad = if body.width >= 60 {
        3
    } else {
        u16::from(body.width >= 20)
    };
    let area = inset(body, pad, u16::from(roomy));

    let project = label(&w.tree.project);
    let branch = if w.tree.git {
        clean(&w.tree.branch)
    } else {
        "Folder".into()
    };
    let name = fit(
        &project,
        area.width - 3 - (branch.width().min(area.width as usize / 2) as u16),
    );
    let branch = fit(&branch, area.width - 3 - name.width() as u16);
    row(
        f,
        area,
        0,
        Line::from(vec![
            name.bold(),
            " · ".fg(palette.rule),
            branch.fg(palette.mint),
        ]),
    );
    // What the user wrote says more than the path.
    let root = &w.tree.root;
    let own = [app.labels.name(root), app.labels.note(root)];
    let own: Vec<_> = own.into_iter().flatten().map(clean).collect();
    let line = if own.is_empty() {
        fit(&clean(&root.to_string_lossy()), area.width).fg(palette.muted)
    } else {
        crate::ui::document::beginning(&own.join(" · "), area.width).fg(palette.text)
    };
    row(f, area, 1, line);

    commands(
        f,
        layout,
        strip(area, if roomy { 3 } else { 2 }),
        app.show_keys(),
    );

    if roomy {
        pulls::summary(f, layout, app, strip(area, 4));
    }

    // A small window has the button in the status line only.
    let before = app.before.of(&w.tree.root).count();
    let shown = roomy && before > 0;
    if shown {
        let text = format!("{} from before", crate::before::dialog::count(before));
        let button = cut(strip(area, 5), 0, text.width() as u16 + 2);
        let show = Action::Before(crate::app::BeforeAction::Show);
        layout.button(f, button, &text, true, show);
    }

    let used = if roomy { 5 } else { 3 } + u16::from(shown);
    let rest = Rect::new(area.x, area.y + used, area.width, area.height - used);
    let top = used + 1 + card::waiting(f, layout, app, rest);
    let capacity = ((area.height - top) / 2) as usize;
    let count = w.sessions.len();
    let first = w.overview.layout(count, capacity, 0);
    let summary = if count > capacity {
        format!("{}–{} of {count}", first + 1, first + capacity)
    } else {
        count.to_string()
    };
    heading(f, strip(area, top - 1), "Sessions", &summary);
    if count == 0 {
        let message = if app.offline {
            "No session service connected"
        } else {
            "No active sessions"
        };
        row(
            f,
            area,
            top,
            message.fg(if app.offline {
                palette.gold
            } else {
                palette.muted
            }),
        );
        let reason = app.wrong_version.iter().flatten();
        for (i, line) in reason.enumerate() {
            let line = line.as_str().fg(palette.muted);
            row(f, area, top + 1 + i as u16, line);
        }
    }
    for (i, s) in w.sessions.iter().skip(first).take(capacity).enumerate() {
        let r = Rect::new(area.x, area.y + top + 2 * i as u16, area.width, 2);
        let (color, state) = status(s);
        let width = r.width.saturating_sub(state.width() as u16 + 3);
        row(
            f,
            r,
            0,
            Line::from(vec![
                layout.indicators.session(s, r).fg(color),
                fit(&s.name, width).bold(),
            ]),
        );
        let detail = if !s.note.is_empty() {
            &s.note
        } else if !s.title.is_empty() {
            &s.title
        } else if s.windows > 0 {
            "Attached"
        } else {
            "Detached"
        };
        session_labels(f, layout, r, 2, s, (color, state), detail);
        layout.add(r, Action::Sessions(SessionAction::Open(s.id)));
        link_source(layout, r, s);
    }

    let next = top + (count.min(capacity) as u16 * 2).max(1) + 1;
    if !w.tree.git && next + 1 < area.height {
        repositories(
            f,
            layout,
            app,
            Rect::new(area.x, area.y + next, area.width, area.height - next),
        );
    }
}

fn commands(f: &mut Frame, layout: &mut Layout, area: Rect, keys: bool) {
    let (titles, hints) = match (area.width, keys) {
        (44.., true) => (["New session", "Browse files", "Saved"], true),
        (38.., _) => (["New session", "Browse files", "Saved"], false),
        (29.., true) => (["New", "Files", "Saved"], true),
        _ => (["New", "Files", "Saved"], false),
    };
    let actions = [
        Action::Agents(AgentAction::Launch),
        Action::View(ViewAction::Select(Panel::Files)),
        Action::Saved,
    ];
    let padding = if area.width >= 23 { 2 } else { 0 };
    let mut x = 0;
    for ((title, action), key) in titles.into_iter().zip(actions).zip([
        command::agents::LAUNCH.key(),
        command::view::FILES.key(),
        command::general::SAVED.key(),
    ]) {
        let width = title.width() as u16
            + padding
            + if hints {
                // A longer key than one letter takes its room.
                key.width().saturating_sub(1) as u16 + if area.width >= 45 { 3 } else { 2 }
            } else {
                0
            };
        let button = cut(area, x, width);
        layout.shortcut(
            f,
            button,
            if hints { &key } else { "" },
            title,
            true,
            action,
        );
        x += width + 1;
    }
}

fn heading(f: &mut Frame, area: Rect, title: &str, summary: &str) {
    let palette = theme::get();
    let length = area.width as usize;
    let remaining = length.saturating_sub(title.width() + summary.width() + 4);
    row(
        f,
        area,
        0,
        Line::from(vec![
            title.bold(),
            format!("  {summary}  ").fg(palette.muted),
            "─".repeat(remaining).fg(palette.rule),
        ]),
    );
}

fn repositories(f: &mut Frame, layout: &mut Layout, app: &App, area: Rect) {
    let palette = theme::get();
    // Discovery groups linked worktrees under the same project, main checkout first.
    let mut repos: Vec<_> = app
        .trees
        .iter()
        .enumerate()
        .filter(|(_, w)| w.tree.folder.as_ref() == Some(&app.current().tree.root))
        .collect();
    repos.dedup_by_key(|(_, w)| &w.tree.project);
    if repos.is_empty() {
        return;
    }
    heading(f, strip(area, 0), "Repositories", &repos.len().to_string());
    for (i, (index, repo)) in repos
        .into_iter()
        .take((area.height - 1) as usize)
        .enumerate()
    {
        let r = strip(area, 1 + i as u16);
        let branch = fit(&clean(&repo.tree.branch), area.width / 2);
        let name = fit(
            &label(&repo.tree.project),
            area.width - branch.width() as u16 - 3,
        );
        row(
            f,
            r,
            0,
            Line::from(vec!["› ".fg(palette.mint), name.fg(palette.text)]),
        );
        row(
            f,
            r,
            0,
            Line::from(branch.fg(palette.muted)).right_aligned(),
        );
        layout.add(r, Action::Worktrees(WorktreeAction::Switch(index)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn controls(app: &App, width: u16, height: u16) -> Vec<(String, Action)> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut layout = Layout::default();
        terminal
            .draw(|frame| layout = super::super::draw(frame, app))
            .unwrap();
        layout
            .targets
            .iter()
            .filter(|(area, _)| area.intersects(layout.body))
            .map(|(area, action)| {
                let title: String = (area.x..area.right())
                    .map(|x| {
                        assert_eq!(layout.hit((x, area.y).into()), Some(*action));
                        terminal.backend().buffer()[(x, area.y)].symbol()
                    })
                    .collect();
                (
                    title.split_whitespace().collect::<Vec<_>>().join(" "),
                    *action,
                )
            })
            .collect()
    }

    #[test]
    fn commands_keep_full_click_targets_with_or_without_shortcuts() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        for shortcuts in [true, false] {
            app.preferences.shortcuts = shortcuts;
            app.focus_right = true;
            assert_eq!(
                controls(&app, 44, 10),
                [
                    ("New".into(), Action::Agents(AgentAction::Launch)),
                    (
                        "Files".into(),
                        Action::View(ViewAction::Select(Panel::Files))
                    ),
                    ("Saved".into(), Action::Saved),
                ]
            );
            let actions = controls(&app, 140, 24);
            assert_eq!(
                actions[0].0,
                if shortcuts {
                    "n New session"
                } else {
                    "New session"
                }
            );
            assert_eq!(
                actions[1].0,
                if shortcuts {
                    "1 Browse files"
                } else {
                    "Browse files"
                }
            );
            assert_eq!(actions[2].0, if shortcuts { "i Saved" } else { "Saved" });
        }
    }

    #[test]
    fn folder_links_once_to_each_repository_in_its_own_group() {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new(vec![root.path().into()]).unwrap();
        for (name, worktree) in [
            ("first", "first"),
            ("first", "linked"),
            ("second", "second"),
        ] {
            let tree = crate::projects::Tree {
                folder: Some(root.path().into()),
                project: root.path().join(name),
                root: root.path().join(worktree),
                branch: "main".into(),
                git: true,
            };
            app.trees.push(Worktree::new(tree));
        }
        let links: Vec<_> = controls(&app, 120, 24)
            .into_iter()
            .filter_map(|(_, action)| {
                if let Action::Worktrees(WorktreeAction::Switch(i)) = action {
                    Some(i)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(links, [1, 3]);
    }
}
