use super::*;

pub(super) fn draw(f: &mut Frame, layout: &mut Layout, app: &App) {
    let palette = theme::get();
    let a = layout.left;
    paint(f, a, palette.side);
    row(
        f,
        a,
        0,
        "  WORKSPACE"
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
            Action::Project,
        );
    }
    let mut items = Vec::new();
    let mut project = None;
    let mut active = 0;
    let mut children = std::collections::HashMap::<_, Vec<_>>::new();
    for (owner, w) in app.trees.iter().enumerate() {
        for s in &w.sessions {
            if let Some(parent) = s.parent {
                children.entry(parent).or_default().push((owner, s));
            }
        }
    }
    for (i, w) in app.trees.iter().enumerate() {
        let hidden = w
            .tree
            .folder
            .as_ref()
            .is_some_and(|p| app.collapsed.contains(p));
        if !hidden && project != Some(&w.tree.project) {
            project = Some(&w.tree.project);
            if w.tree.folder.is_none() {
                items.push((i, Item::Space));
            }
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
            active = items.len();
        }
        items.push((i, Item::Branch));
        let tasks = w.tasks.iter().filter(|t| {
            matches!(
                t.state.as_str(),
                "starting" | "running" | "waiting" | "answered" | "review"
            )
        });
        if w.sessions.is_empty() && tasks.clone().next().is_none() {
            continue;
        }

        // A child may work in another checkout. Keep it under its lead here,
        // but open its terminal in the checkout that owns it.
        let mut group = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for root in &w.sessions {
            let mut stack = vec![(i, root, 0)];
            while let Some((owner, s, depth)) = stack.pop() {
                if !seen.insert(s.id) {
                    continue;
                }
                group.push((s, depth, owner));
                if let Some(members) = children.get(&s.id) {
                    stack.extend(
                        members
                            .iter()
                            .rev()
                            .map(|&(owner, child)| (owner, child, depth + 1)),
                    );
                }
            }
        }
        let width = a.width.saturating_sub(indent(w));
        let summary = summary(w.show_activity, &group, tasks.clone(), width);
        items.push((i, Item::Summary(summary)));
        if w.show_activity {
            items.extend(tasks.map(|t| (i, Item::Task(t))));
            items.extend(
                group
                    .into_iter()
                    .map(|(s, depth, owner)| (i, Item::Session(s, depth, owner))),
            );
        }
    }
    let first = app
        .workspace_view
        .layout(items.len(), a.height as usize - 1, active);
    for (r, (i, item)) in a.rows().skip(1).zip(items.into_iter().skip(first)) {
        let w = &app.trees[i];
        let content = cut(r, indent(w), r.width);
        if !matches!(item, Item::Space | Item::Project) && layout.visible_trees.last() != Some(&i) {
            layout.visible_trees.push(i);
        }
        match item {
            Item::Space => (),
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
                        Action::RemoveProject(i),
                    )
                }
                let selected = collapsed && active_project(app, &w.tree.project);
                if selected {
                    paint(f, header, palette.selected);
                }
                row(
                    f,
                    cut(header, indent(w), header.width),
                    0,
                    Line::from(vec![
                        if collapsed { "  ▸ " } else { "  ▾ " }.fg(palette.muted),
                        heading(&w.tree, header.width.saturating_sub(indent(w) + 4))
                            .fg(palette.text)
                            .bold(),
                    ]),
                );
                layout.add(header, Action::Toggle(i));
                if git {
                    let button = cut(r, end, button_width);
                    row(
                        f,
                        button,
                        0,
                        Line::from("+".fg(palette.mint).bold()).centered(),
                    );
                    layout.add(button, Action::Add(i));
                }
            }
            Item::Branch => {
                let selected = i == app.selected;
                if selected {
                    paint(f, r, palette.selected)
                }
                let mark = if selected { "  ›  " } else { "     " };
                let color = if selected { palette.mint } else { palette.text };
                row(
                    f,
                    content,
                    0,
                    format!("{mark}{}", clean(&w.tree.branch)).fg(color),
                );
                layout.add(r, Action::Switch(i))
            }
            Item::Summary(line) => {
                row(f, content, 0, line);
                layout.add(r, Action::Activity(i));
            }
            Item::Session(s, depth, owner) => {
                let linked = owner != i;
                let (tone, state) = status(s);
                let prefix = if linked {
                    "↗ "
                } else if depth > 0 {
                    "↳ "
                } else {
                    "● "
                };
                let indent = 3 + 2 * depth.min(3) as u16;
                let active = !linked && app.terminal() == Some(s.id);
                detail(
                    f,
                    content,
                    indent,
                    format!("{prefix}{}", app.trees[owner].session_label(s)),
                    &state,
                    tone,
                    active,
                );
                layout.add(r, Action::Session(s.id));
                link_source(layout, content, s);
            }
            Item::Task(t) => {
                let active = app.current().page() == Some(&Page::Task(t.id));
                detail(
                    f,
                    content,
                    3,
                    format!("T{} {}", t.id, t.title),
                    &t.state,
                    task_color(t),
                    active,
                );
                layout.add(r, Action::Task(t.id));
            }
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
    format!("…{}", tail(&name, width.saturating_sub(1)))
}

fn active_project(app: &App, project: &Path) -> bool {
    let current = &app.current().tree;
    current.project == project || current.folder.as_deref() == Some(project)
}

fn indent(w: &Worktree) -> u16 {
    if w.tree.folder.is_some() { 2 } else { 0 }
}

enum Item<'a> {
    Space,
    Project,
    Branch,
    Summary(Line<'static>),
    Session(&'a Session, usize, usize),
    Task(&'a Card),
}

fn summary<'a>(
    open: bool,
    group: &[(&Session, usize, usize)],
    tasks: impl Iterator<Item = &'a Card> + Clone,
    width: u16,
) -> Line<'static> {
    let p = theme::get();
    let count = |state| {
        group
            .iter()
            .filter(|(s, _, _)| s.activity.counted() == Some(state))
            .count()
    };
    let task_ink = if tasks.clone().any(|t| t.state == "waiting") {
        p.gold
    } else {
        p.text
    };
    let width = width as usize;
    let mut parts = vec![if open { "  ▾" } else { "  ▸" }.fg(p.muted)];
    let mut remaining = width.saturating_sub(parts[0].width());
    let tasks = tasks.count();
    let live = group.len();
    let states = [
        (live, "live", "●", p.text),
        (
            tasks,
            if tasks == 1 { "task" } else { "tasks" },
            "T",
            task_ink,
        ),
        (count(State::Waiting), "waiting", "?", p.gold),
        (count(State::Error), "error", "!", p.red),
        (count(State::Working), "working", "▸", p.blue),
        (count(State::Monitoring), "monitoring", "◉", p.blue),
        (count(State::Done), "done", "✓", p.mint),
    ];
    let mut reserved: usize = states
        .iter()
        .filter(|s| s.0 > 0)
        .map(|s| s.0.ilog10() as usize + 3)
        .sum();
    for (num, name, glyph, ink) in states {
        if num == 0 {
            continue;
        }
        let short = format!(" {glyph}{num}");
        reserved = reserved.saturating_sub(short.width());
        let full = format!(" {num} {name}");
        let text = if full.width() + reserved <= remaining {
            full
        } else {
            short
        };
        if text.width() > remaining {
            break;
        }
        remaining -= text.width();
        parts.push(text.fg(ink));
    }
    Line::from(parts)
}

fn detail(
    f: &mut Frame,
    r: Rect,
    indent: u16,
    name: String,
    state: &str,
    tone: Color,
    active: bool,
) {
    let p = theme::get();
    if active {
        paint(f, r, p.selected);
    }
    let status_width = state.width() as u16 + 1;
    let start = indent.min(r.width.saturating_sub(status_width + 6));
    row(
        f,
        cut(r, start, r.width.saturating_sub(start + status_width)),
        0,
        name.fg(if active { p.mint } else { p.text }),
    );
    row(
        f,
        r,
        0,
        Line::from(state.to_owned().fg(tone)).right_aligned(),
    );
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
        assert!(rows.contains(&Action::Switch(0)));
        assert!(rows.contains(&Action::RemoveProject(0)));
        assert!(rows.contains(&Action::Switch(1)));
        assert!(rows.contains(&Action::Add(1)));
        assert!(!rows.contains(&Action::RemoveProject(1)));

        app.paths.push(repo);
        assert!(actions(&app).contains(&Action::RemoveProject(1)));
        app.act(Action::Toggle(1)).unwrap();
        app.act(Action::Toggle(0)).unwrap();
        let folded = actions(&app);
        assert!(folded.contains(&Action::Toggle(0)));
        assert!(!folded.contains(&Action::Switch(0)));
        assert!(!folded.contains(&Action::Toggle(1)));
        assert!(!folded.contains(&Action::Add(1)));

        app.act(Action::Toggle(0)).unwrap();
        let reopened = actions(&app);
        assert!(reopened.contains(&Action::Toggle(1)));
        assert!(!reopened.contains(&Action::Switch(1)));
        app.act(Action::Toggle(0)).unwrap();
        app.switch(1).unwrap();
        assert!(actions(&app).contains(&Action::Switch(1)));
    }
}
