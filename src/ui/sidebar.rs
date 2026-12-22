use super::*;
use crate::{
    agents::{self, Member},
    tree,
};

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, app: &App) {
    let palette = theme::get();
    let a = layout.left;
    paint(f, a, palette.side);
    row(
        f,
        a,
        0,
        " WORKSPACE"
            .fg(if !app.focus_right {
                palette.mint
            } else {
                palette.muted
            })
            .bold(),
    );
    if app.shared {
        layout.button(
            f,
            cut(strip(a, 0), a.width - 4, 4),
            "+",
            false,
            Action::Projects(ProjectAction::Open),
        );
    }
    let mut items = Vec::new();
    let groups = agents::teams(&app.trees, &app.workers);
    let mut project = None;
    let mut active = 0;
    for (i, w) in app.trees.iter().enumerate() {
        let hidden = w
            .tree
            .folder
            .as_ref()
            .is_some_and(|p| app.collapsed.contains(p));
        if !hidden && project != Some(&w.tree.project) {
            project = Some(&w.tree.project);
            items.push((i, Item::Project));
        }
        if hidden || app.collapsed.contains(&w.tree.project) {
            // The last visible row is the folded project or parent heading.
            if i == app.selected {
                active = items.len() - 1;
            }
            continue;
        }
        if i == app.selected {
            // Keep the first lead visible when navigating to the last worktree on screen.
            active = items.len()
                + usize::from(!groups[i].is_empty() && app.workspace_view.first() <= items.len());
        }
        items.push((i, Item::Branch));
        for team in &groups[i] {
            items.push((
                i,
                Item::Agent(Member::Session(team.lead), 0, team.members.len()),
            ));
            if app.expanded_teams.contains(&team.lead.id) {
                for &(depth, member) in &team.members {
                    items.push((i, Item::Agent(member, depth, 0)));
                }
            }
        }
    }
    let first = app
        .workspace_view
        .layout(items.len(), a.height as usize - 1, active);
    // Walk backwards so the last sibling and all continuing ancestors are
    // known even when the viewport ends in the middle of a group.
    let mut levels = Vec::new();
    let mut guides = Vec::new();
    let end = first + usize::from(a.height - 1);
    for (index, (i, item)) in items.iter().enumerate().skip(first).rev() {
        let depth = usize::from(app.trees[*i].tree.folder.is_some())
            + match item {
                Item::Project => 0,
                Item::Branch => 1,
                Item::Agent(_, depth, _) => 2 + depth,
            };
        levels.resize(depth, false);
        if index < end {
            guides.push(tree::guides(&levels, a.width.saturating_sub(10)));
        }
        if let Some(last) = levels.last_mut() {
            *last = true;
        }
    }
    let visible = items.into_iter().skip(first).zip(guides.into_iter().rev());
    for (r, ((i, item), guide)) in a.rows().skip(1).zip(visible) {
        let w = &app.trees[i];
        let offset = guide.width() as u16;
        let content = cut(r, offset, r.width);
        match item {
            Item::Project => {
                let collapsed = app.collapsed.contains(&w.tree.project);
                let git = w.tree.git;
                let removable = app.shared && app.paths.contains(&w.tree.project);
                let button_width = if r.width < 26 { 2 } else { 3 };
                let end = r.width - if git { button_width } else { 0 };
                let header = cut(r, 0, end - if removable { button_width } else { 0 });
                if removable {
                    layout.button(
                        f,
                        cut(r, end - button_width, button_width),
                        "−",
                        false,
                        Action::Projects(ProjectAction::Remove(i)),
                    )
                }
                let selected = collapsed && active_project(app, &w.tree.project);
                if selected {
                    paint(f, header, palette.selected);
                }
                row(
                    f,
                    cut(header, offset, header.width),
                    0,
                    Line::from(vec![
                        if collapsed { "▸ " } else { "▾ " }.fg(palette.muted),
                        heading(&w.tree, header.width.saturating_sub(offset + 2))
                            .fg(palette.text)
                            .bold(),
                    ]),
                );
                layout.add(header, Action::Projects(ProjectAction::Fold(i)));
                if git {
                    let button = cut(r, end, button_width);
                    row(
                        f,
                        button,
                        0,
                        Line::from("+".fg(palette.mint).bold()).centered(),
                    );
                    layout.add(button, Action::Worktrees(WorktreeAction::Add(i)));
                }
            }
            Item::Branch => {
                let selected = i == app.selected;
                if selected {
                    paint(f, r, palette.selected)
                }
                let mark = if selected {
                    "› "
                } else if app.preferences.tree_guides {
                    "─ "
                } else {
                    "  "
                };
                let color = if selected { palette.mint } else { palette.text };
                layout.add(r, Action::Worktrees(WorktreeAction::Switch(i)));
                let end = card::beside(f, layout, app, i, content);
                let content = cut(content, 0, content.width - end);
                let end = pulls::beside(f, layout, app, i, content);
                let content = cut(content, 0, content.width - end);
                row(
                    f,
                    content,
                    0,
                    format!(
                        "{mark}{}",
                        tree::fit(&clean(&w.tree.branch), content.width.saturating_sub(2))
                    )
                    .fg(color),
                );
            }
            Item::Agent(member, _, count) => {
                draw_agent(f, layout, app, content, member, count);
            }
        }
        if app.preferences.tree_guides {
            row(f, cut(r, 0, offset), 0, guide.fg(palette.muted));
        }
    }
}

fn heading(tree: &crate::projects::Tree, width: u16) -> String {
    let name = label(&tree.project);
    if name.width() <= usize::from(width) {
        return name;
    }
    if let Some(folder) = &tree.folder
        && let Some(rest) = name.strip_prefix(&label(folder))
        && let Some(short) = rest.strip_prefix(['-', '_', '.'])
        && !short.is_empty()
        && short.width() <= usize::from(width)
    {
        return short.to_owned();
    }
    tree::fit(&name, width)
}

fn active_project(app: &App, project: &Path) -> bool {
    let current = &app.current().tree;
    current.project == project || current.folder.as_deref() == Some(project)
}

enum Item<'a> {
    Project,
    Branch,
    Agent(Member<'a>, usize, usize),
}

fn draw_agent(
    f: &mut Frame,
    layout: &mut Layout,
    app: &App,
    r: Rect,
    member: Member,
    count: usize,
) {
    let palette = theme::get();
    let session = match member {
        Member::Worker(worker) => {
            let name = worker
                .name
                .strip_prefix("slc-worker-")
                .or_else(|| worker.name.strip_prefix("slc-member-"))
                .unwrap_or(&worker.name);
            row(
                f,
                r,
                0,
                tree::fit(&format!("· Worker {name}"), r.width).fg(palette.muted),
            );
            return;
        }
        Member::Session(s) => s,
    };
    let active = app.terminal() == Some(session.id);
    if active {
        paint(f, r, palette.selected);
    }
    let color = if active { palette.mint } else { palette.text };
    let mut spans = Vec::new();
    let mut width = r.width;
    if count > 0 {
        let expanded = app.expanded_teams.contains(&session.id);
        let arrow = if expanded { "▾" } else { "▸" };
        let label = format!("{arrow}{} ", count + 1);
        let size = label.width() as u16;
        layout.add(
            cut(r, 0, size),
            Action::Sessions(SessionAction::Team(session.id)),
        );
        spans.push(label.fg(palette.mint).bold());
        width = width.saturating_sub(size);
    }
    layout.add(
        cut(r, r.width - width, width),
        Action::Sessions(SessionAction::Open(session.id)),
    );
    spans.push(
        layout
            .indicators
            .session(session, cut(r, r.width - width, width))
            .fg(status(session).0),
    );
    width = width.saturating_sub(2);
    let name = tree::fit(&session.name, width);
    let label = cut(r, r.width - width, width);
    width = width.saturating_sub(name.width() as u16);
    spans.extend(
        layout
            .indicators
            .label(label, session.activity.state, name, color)
            .spans,
    );
    if let Some(program) = &session.agent_program
        && program != &session.name
        && program.width() < usize::from(width)
    {
        spans.push(format!(" {program}").fg(palette.muted));
    }
    row(f, r, 0, Line::from(spans));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn actions(app: &App) -> Vec<Action> {
        let mut terminal = Terminal::new(TestBackend::new(20, 12)).unwrap();
        let mut layout = Layout::default();
        terminal
            .draw(|f| {
                layout.left = f.area();
                draw(f, &mut layout, app);
            })
            .unwrap();
        layout
            .targets
            .into_iter()
            .map(|(_, action)| action)
            .collect()
    }

    #[test]
    fn workspace_uses_one_cell_per_level_and_keeps_siblings_below_the_viewport() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().canonicalize().unwrap();
        for name in ["alpha", "beta"] {
            assert!(
                std::process::Command::new("git")
                    .args(["init", "-q", "-b", "main"])
                    .arg(folder.join(name))
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let app = App::new(vec![folder]).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(15, 5)).unwrap();
        let mut layout = Layout::default();
        terminal
            .draw(|f| {
                layout.left = f.area();
                draw(f, &mut layout, &app);
            })
            .unwrap();
        let text = |row| {
            (0..15)
                .map(|col| terminal.backend().buffer()[(col, row)].symbol())
                .collect::<String>()
        };
        assert!(text(3).starts_with("├▾ alpha"));
        assert!(text(4).starts_with("│└─ main"));
        assert_eq!(
            layout.hit((0, 4).into()),
            Some(Action::Worktrees(WorktreeAction::Switch(1)))
        );
    }

    #[test]
    fn narrow_headings_distinguish_siblings_with_a_shared_prefix() {
        let folder = std::path::PathBuf::from("subline");
        for suffix in ["code", "terminal", "desktop"] {
            let name = format!("subline-{suffix}");
            let tree = crate::projects::Tree {
                folder: Some(folder.clone()),
                project: folder.join(&name),
                root: folder.join(&name),
                git: true,
                branch: "main".into(),
            };
            assert_eq!(heading(&tree, 8), suffix);
            assert_eq!(heading(&tree, 24), name);
        }
    }

    #[test]
    fn folder_collapse_hides_children_without_changing_their_state() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().canonicalize().unwrap();
        let repo = folder.join("repo");
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .arg(&repo)
                .status()
                .unwrap()
                .success()
        );
        let mut app = App::new(vec![folder]).unwrap();
        app.shared = true;
        let rows = actions(&app);
        assert!(rows.contains(&Action::Worktrees(WorktreeAction::Switch(0))));
        assert!(rows.contains(&Action::Projects(ProjectAction::Remove(0))));
        assert!(rows.contains(&Action::Worktrees(WorktreeAction::Switch(1))));
        assert!(rows.contains(&Action::Worktrees(WorktreeAction::Add(1))));
        assert!(!rows.contains(&Action::Projects(ProjectAction::Remove(1))));

        app.paths.push(repo);
        assert!(actions(&app).contains(&Action::Projects(ProjectAction::Remove(1))));
        app.act(Action::Projects(ProjectAction::Fold(1))).unwrap();
        app.act(Action::Projects(ProjectAction::Fold(0))).unwrap();
        let folded = actions(&app);
        assert!(folded.contains(&Action::Projects(ProjectAction::Fold(0))));
        assert!(!folded.contains(&Action::Worktrees(WorktreeAction::Switch(0))));
        assert!(!folded.contains(&Action::Projects(ProjectAction::Fold(1))));
        assert!(!folded.contains(&Action::Worktrees(WorktreeAction::Add(1))));

        app.act(Action::Projects(ProjectAction::Fold(0))).unwrap();
        let reopened = actions(&app);
        assert!(reopened.contains(&Action::Projects(ProjectAction::Fold(1))));
        assert!(!reopened.contains(&Action::Worktrees(WorktreeAction::Switch(1))));
        app.act(Action::Projects(ProjectAction::Fold(0))).unwrap();
        app.switch(1).unwrap();
        assert!(actions(&app).contains(&Action::Worktrees(WorktreeAction::Switch(1))));
    }
}
