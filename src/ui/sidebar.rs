use super::*;
use std::path::PathBuf;

use crate::{
    agents::{self, Member},
    listing::Need,
    tree,
};

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, app: &App) {
    let palette = theme::get();
    let a = layout.left;
    paint(f, a, palette.side);
    let list = head(f, layout, app, a);
    let (rows, hidden) = app.listed();
    let list = foot(f, layout, list, rows.len(), hidden);
    let mut items = Vec::new();
    let groups = agents::teams(&app.trees, &app.workers);
    let by_state = app.grouped_by_state();
    let filters = app.listing.filters();
    let folded = |path: &PathBuf| !by_state && !filters && app.collapsed.contains(path);
    // While a filter is typed, Enter opens the marked row.
    let marked = app
        .listing
        .typing
        .then(|| rows.get(app.listing.at))
        .flatten();
    let marked = marked.map_or(app.selected, |row| row.index);
    let (mut project, mut section) = (None, None);
    let mut active = app.workspace_view.first();
    for row in &rows {
        let i = row.index;
        let w = &app.trees[i];
        let hidden = w.tree.folder.as_ref().is_some_and(&folded);
        if by_state {
            if section.replace(row.need) != Some(row.need) {
                items.push((i, Item::Section(row.need)));
            }
        } else if !hidden && project != Some(&w.tree.project) {
            project = Some(&w.tree.project);
            items.push((i, Item::Project));
        }
        if hidden || folded(&w.tree.project) {
            // The last visible row is the folded project or parent heading.
            if i == marked {
                active = items.len().saturating_sub(1);
            }
            continue;
        }
        if i == marked {
            // Keep the first lead visible when navigating to the last worktree on screen.
            active = items.len()
                + usize::from(!groups[i].is_empty() && app.workspace_view.first() <= items.len());
        }
        items.push((i, Item::Branch));
        if app.preferences.on(&crate::listing::DETAILS) {
            items.push((i, Item::Detail));
        }
        if filters {
            continue;
        }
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
        .layout(items.len(), list.height.into(), active);
    // Walk backwards so the last sibling and all continuing ancestors are
    // known even when the viewport ends in the middle of a group.
    let mut levels = Vec::new();
    let mut guides = Vec::new();
    let end = first + usize::from(list.height);
    for (index, (i, item)) in items.iter().enumerate().skip(first).rev() {
        let nested = !by_state && app.trees[*i].tree.folder.is_some();
        let depth = usize::from(nested)
            + match item {
                Item::Project | Item::Section(_) => 0,
                Item::Branch => 1,
                Item::Detail => 2,
                Item::Agent(_, depth, _) => 2 + depth,
            };
        levels.resize(depth, false);
        if index < end {
            let mut guide = tree::guides(&levels, a.width.saturating_sub(10));
            if matches!(item, Item::Detail) {
                // The line belongs to the row above. Only pass by.
                guide = guide.replace('├', "│").replace('└', " ");
            }
            guides.push(guide);
        }
        if matches!(item, Item::Detail) {
            continue;
        }
        if let Some(last) = levels.last_mut() {
            *last = true;
        }
    }
    let visible = items.into_iter().skip(first).zip(guides.into_iter().rev());
    for (r, ((i, item), guide)) in list.rows().zip(visible) {
        let w = &app.trees[i];
        let offset = guide.width() as u16;
        let content = cut(r, offset, r.width);
        let is_project = matches!(item, Item::Project);
        match item {
            Item::Section(need) => {
                let text = tree::fit(need.name(), r.width.saturating_sub(1));
                row(f, r, 0, format!(" {text}").fg(palette.muted).bold());
            }
            Item::Project => {
                let collapsed = folded(&w.tree.project);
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
                if collapsed {
                    // What is folded away still tells when it needs somebody.
                    let news = folded_news(app, &w.tree.project);
                    let width = news.width() as u16;
                    if width + 4 < header.width {
                        let end = cut(header, header.width - width, width);
                        paint(
                            f,
                            end,
                            if selected {
                                palette.selected
                            } else {
                                palette.side
                            },
                        );
                        row(f, end, 0, news);
                    }
                }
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
                let selected = i == marked;
                if selected {
                    paint(f, r, palette.selected)
                }
                let need = app.need(i);
                let news = need == Need::New;
                let chosen = app.listing.marked.contains(&w.tree.root);
                let mark = if chosen {
                    "✓ "
                } else if selected {
                    "› "
                } else if news {
                    "• "
                } else if app.preferences.tree_guides {
                    "─ "
                } else {
                    "  "
                };
                let color = if selected { palette.mint } else { palette.text };
                let accent = if chosen || news { palette.mint } else { color };
                layout.add(r, Action::Worktrees(WorktreeAction::Switch(i)));
                let end = card::beside(f, layout, app, i, content);
                let content = cut(content, 0, content.width - end);
                let end = pulls::beside(f, layout, app, i, content);
                let content = cut(content, 0, content.width - end);
                let room = content.width.saturating_sub(2);
                let name = app.worktree_name(i);
                let project = by_state.then(|| label(&w.tree.project));
                let mut spans = vec![mark.fg(accent)];
                match project {
                    // Of the main checkout the project says enough.
                    Some(project) if !crate::app::worktrees::linked(&w.tree) => {
                        spans.push(tree::fit(&project, room).fg(color));
                    }
                    Some(project) => {
                        let name = tree::fit(&name, room);
                        let left = room.saturating_sub(name.width() as u16 + 1);
                        spans.push(name.fg(color));
                        if left >= 4 {
                            let project = crate::ui::document::beginning(&project, left);
                            spans.push(format!(" {project}").fg(palette.muted));
                        }
                    }
                    None => spans.push(tree::fit(&name, room).fg(color)),
                }
                if news {
                    spans[1] = spans[1].clone().bold();
                }
                row(f, content, 0, Line::from(spans));
            }
            Item::Detail => {
                if i == marked {
                    paint(f, r, palette.selected);
                }
                layout.add(r, Action::Worktrees(WorktreeAction::Switch(i)));
                let text = app.worktree_details(i);
                let text = crate::ui::document::beginning(&text, content.width.saturating_sub(1));
                row(f, cut(content, 1, content.width), 0, text.fg(palette.muted));
            }
            Item::Agent(member, _, count) => {
                draw_agent(f, layout, app, content, member, count);
            }
        }
        if takes_drop(app, i, r, is_project) {
            f.buffer_mut().set_style(r, Style::new().bg(palette.rule));
        }
        if app.preferences.tree_guides {
            row(f, cut(r, 0, offset), 0, guide.fg(palette.muted));
        }
    }
}

/// The title with its buttons, and the filter. Returns what is left below.
fn head(f: &mut Frame, layout: &mut Layout, app: &App, a: Rect) -> Rect {
    let palette = theme::get();
    let line = strip(a, 0);
    let mut end = a.width;
    if app.shared {
        end -= 4;
        let open = Action::Projects(ProjectAction::Open);
        layout.button(f, cut(line, end, 4), "+", false, open);
    }
    end -= 3;
    let arrange = Action::Listing(ListingAction::Menu);
    layout.button(f, cut(line, end, 3), "≡", false, arrange);
    // Only when there is a way back, so that the line stays quiet.
    let ways = [app.can_step(-1), app.can_step(1)];
    if a.width >= 24 && ways.contains(&true) {
        end -= 6;
        for (n, (mark, delta)) in [("←", -1), ("→", 1)].into_iter().enumerate() {
            let area = cut(line, end + 3 * n as u16, 3);
            if ways[n] {
                let step = Action::Jump(crate::jump::JumpAction::Step(delta));
                layout.button(f, area, mark, false, step);
            } else {
                row(f, area, 0, format!(" {mark}").fg(palette.rule));
            }
        }
    }
    let ink = if app.focus_right {
        palette.muted
    } else {
        palette.mint
    };
    row(f, cut(line, 0, end), 0, " WORKSPACE".fg(ink).bold());
    let mut used = 1;
    if app.listing.open {
        let line = strip(a, 1);
        paint(f, line, palette.rule);
        let typing = app.listing.typing;
        let field = cut(line, 1, line.width.saturating_sub(4));
        if app.listing.filter.is_empty() && !typing {
            row(f, field, 0, "Filter".fg(palette.muted));
        } else {
            app.listing.filter.draw(f, field, typing, palette.text);
        }
        layout.add(field, Action::Listing(ListingAction::Filter));
        let clear = Action::Listing(ListingAction::Unfilter);
        layout.button(f, cut(line, line.width - 3, 3), "×", false, clear);
        used = 2;
    }
    Rect::new(a.x, a.y + used, a.width, a.height - used)
}

/// How many worktrees the settings leave out, and that a filter finds none.
fn foot(f: &mut Frame, layout: &mut Layout, a: Rect, shown: usize, hidden: usize) -> Rect {
    let palette = theme::get();
    if shown == 0 {
        row(f, a, 0, "  No match".fg(palette.muted));
        return a;
    }
    if hidden == 0 || a.height < 3 {
        return a;
    }
    let line = strip(a, a.height - 1);
    let text = tree::fit(
        &format!("{hidden} hidden · show"),
        a.width.saturating_sub(2),
    );
    row(f, line, 0, format!("  {text}").fg(palette.muted));
    // The setting `SHOWN`, and its first choice.
    let all = ListingAction::Choose(2, 0);
    layout.add(line, Action::Listing(all));
    Rect::new(a.x, a.y, a.width, a.height - 1)
}

/// How many worktrees of a folded project need the user, and whether there are
/// results to read.
fn folded_news(app: &App, project: &Path) -> Line<'static> {
    let palette = theme::get();
    let inside = |i: &usize| {
        let tree = &app.trees[*i].tree;
        tree.project == project || tree.folder.as_deref() == Some(project)
    };
    let needs: Vec<_> = (0..app.trees.len())
        .filter(inside)
        .map(|i| app.need(i))
        .collect();
    let mut spans = vec![];
    if needs.contains(&Need::New) {
        spans.push(" • ".fg(palette.mint).bold());
    }
    let waiting = needs.iter().filter(|n| **n == Need::You).count();
    if waiting > 0 {
        spans.push(
            format!(" ?{waiting} ")
                .fg(palette.base)
                .bg(palette.gold)
                .bold(),
        );
    }
    Line::from(spans)
}

/// Whether a row that is dragged would land here.
fn takes_drop(app: &App, i: usize, r: Rect, heading: bool) -> bool {
    let Some(Drag::Row {
        root,
        project,
        at: Some(at),
        ..
    }) = &app.drag
    else {
        return false;
    };
    let Some(from) = app.roots.iter().position(|r| r == root) else {
        return false;
    };
    let (from, to) = (&app.trees[from].tree, &app.trees[i].tree);
    let top = |tree: &crate::projects::Tree| tree.folder.clone().unwrap_or(tree.project.clone());
    r.contains(*at)
        && app.own_order()
        && match project {
            true => heading && top(from) != top(to),
            false => !heading && from.root != to.root && from.project == to.project,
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
    /// What the worktrees below it want, in place of their projects.
    Section(crate::listing::Need),
    Project,
    Branch,
    /// The line below a worktree.
    Detail,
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
