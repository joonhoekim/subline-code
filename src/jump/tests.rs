use super::*;
use crate::testing::*;

fn window(names: &[&str]) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let roots = names.iter().map(|name| {
        let root = base.join(name);
        fs::create_dir(&root).unwrap();
        for file in ["alpha.rs", "beta.rs", "gamma.rs"] {
            fs::write(root.join(file), "text\n").unwrap();
        }
        root
    });
    let mut app = App::new(roots.collect()).unwrap();
    show(&mut app);
    (dir, app)
}

/// One pass of the event loop.
fn show(app: &mut App) {
    app.tick();
    draw(app, 120, 24);
}

fn visit(app: &mut App, file: &str) {
    let path = app.current().tree.root.join(file);
    app.open_file(&path, None).unwrap();
    show(app);
}

fn title(app: &App) -> String {
    let w = app.current();
    w.page().map_or("Overview".into(), |page| page.title(w))
}

fn open(app: &mut App, query: &str) {
    key(app, Key::F(12));
    for c in query.chars() {
        key(app, Key::Char(c));
    }
    show(app);
}

/// The group and label of each row.
fn rows(app: &App) -> Vec<(Group, String)> {
    let dialog = app.overlay.get::<Dialog>().unwrap();
    let entry = |row: &Row| match row {
        Row::Entry(i) => Some(&dialog.entries[*i]),
        Row::Heading(_) => None,
    };
    let entries = dialog.rows.iter().filter_map(entry);
    entries.map(|e| (e.group, e.label.clone())).collect()
}

fn labels(app: &App, group: Group) -> Vec<String> {
    let rows = rows(app).into_iter().filter(|(g, _)| *g == group);
    rows.map(|(_, label)| label).collect()
}

#[test]
fn the_key_and_enter_go_back_and_forth_between_two_places() {
    let (_dir, mut app) = window(&["one", "two"]);
    visit(&mut app, "alpha.rs");
    visit(&mut app, "beta.rs");
    for expected in ["alpha.rs", "beta.rs", "alpha.rs"] {
        key(&mut app, Key::F(12));
        key(&mut app, Key::Enter);
        show(&mut app);
        assert_eq!(title(&app), expected);
    }
    // The way back also leads to another worktree.
    app.switch(1).unwrap();
    show(&mut app);
    key(&mut app, Key::F(12));
    key(&mut app, Key::Enter);
    assert_eq!((app.selected, title(&app)), (0, "alpha.rs".into()));
    // A closed tab opens again.
    visit(&mut app, "gamma.rs");
    app.act(Action::Tabs(TabAction::Select(0))).unwrap();
    app.act(Action::Tabs(TabAction::CloseActive)).unwrap();
    show(&mut app);
    open(&mut app, "");
    assert!(labels(&app, Group::Recent).contains(&"alpha.rs".into()));
}

#[test]
fn a_waiting_session_comes_before_others_that_match_as_well() {
    let (_dir, mut app) = window(&["one"]);
    let root = app.roots[0].clone();
    let mut sessions: Vec<_> = (1..=3).map(|id| session_row(id, None, &root)).collect();
    sessions[2].activity.state = Some(State::Waiting);
    app.update(Ok(sessions));
    show(&mut app);
    open(&mut app, "");
    assert_eq!(labels(&app, Group::Waiting), ["job-3"]);
    for c in "job".chars() {
        key(&mut app, Key::Char(c));
    }
    let found = rows(&app);
    assert_eq!(found[0], (Group::Waiting, "job-3".into()));
    key(&mut app, Key::Enter);
    assert_eq!(app.terminal(), Some(3));
}

#[test]
fn a_command_runs_and_is_first_the_next_time() {
    let (_dir, mut app) = window(&["one"]);
    open(&mut app, "keyboard shortcuts");
    key(&mut app, Key::Enter);
    assert!(app.overlay.is::<ui::Help>());
    app.close_overlay();
    open(&mut app, "");
    assert_eq!(labels(&app, Group::Commands)[0], "Keyboard shortcuts");
    for hidden in [OPEN.name, command::view::DOWN.name] {
        assert!(!labels(&app, Group::Commands).contains(&hidden.to_owned()));
    }
}

#[test]
fn a_name_that_is_not_here_goes_on_to_the_files_of_the_worktree() {
    let (_dir, mut app) = window(&["one"]);
    open(&mut app, "zzqx.rs");
    assert_eq!(rows(&app).len(), 1);
    key(&mut app, Key::Enter);
    let files = app.overlay.get::<quick_open::Dialog>().unwrap();
    assert_eq!(files.query(), "zzqx.rs");
}

#[test]
fn the_dialog_opens_from_a_focused_terminal_and_returns_to_it() {
    let (_dir, mut app) = window(&["one"]);
    let root = app.roots[0].clone();
    app.update(Ok(vec![session_row(7, None, &root)]));
    app.current_mut().open(Page::Terminal(7));
    app.attached = true;
    key(&mut app, Key::F(12));
    assert!(app.overlay.is::<Dialog>());
    key(&mut app, Key::Esc);
    assert!(app.attached && !app.overlay.is_open());
}

#[test]
fn projects_and_worktrees_are_found_by_name_and_a_click_goes_there() {
    // A path matches by letters far apart too, and a folder of random letters
    // is in every path here. No such folder has a plus.
    let (_dir, mut app) = window(&["one", "two+"]);
    open(&mut app, "two+");
    assert_eq!(labels(&app, Group::Projects), ["two+"]);
    assert_eq!(labels(&app, Group::Worktrees).len(), 1);
    let dialog = app.overlay.get::<Dialog>().unwrap();
    let first = dialog.list.index;
    click(&mut app, Action::Jump(JumpAction::Row(first)));
    assert_eq!(app.selected, 1);
}

#[test]
fn moving_skips_headings_and_stays_in_the_list() {
    let (_dir, mut app) = window(&["one", "two"]);
    visit(&mut app, "alpha.rs");
    open(&mut app, "");
    let on_entry = |app: &App| {
        let dialog = app.overlay.get::<Dialog>().unwrap();
        matches!(dialog.rows[dialog.list.index], Row::Entry(_))
    };
    let count = app.overlay.get::<Dialog>().unwrap().rows.len();
    for code in [Key::Down, Key::Up, Key::PageDown, Key::PageUp] {
        for _ in 0..count {
            key(&mut app, code);
            assert!(on_entry(&app), "{code:?}");
        }
    }
    for (width, height) in [(44, 10), (80, 24), (200, 60)] {
        draw(&mut app, width, height);
    }
}

#[test]
fn linked_issues_and_the_pull_request_of_a_worktree_are_offered() {
    let (_dir, mut app) = window(&["one"]);
    let root = app.roots[0].clone();
    let link = |url: &str| subline_forge::Link::parse(url).unwrap();
    let issue = link("https://github.com/acme/tool/issues/12");
    let page = link("https://example.org/plan");
    let project = app.current().tree.project.clone();
    let known = app.forge.pulls.projects.entry(project).or_default();
    known.repo = issue.repo.clone();
    app.forge.pulls.links.insert(root, vec![issue, page]);
    open(&mut app, "");
    let found = labels(&app, Group::Forge);
    assert_eq!(found, ["#12", "https://example.org/plan"]);
    for c in "issue 12".chars() {
        key(&mut app, Key::Char(c));
    }
    key(&mut app, Key::Enter);
    assert_eq!(app.current().page(), Some(&Page::Issue(12)));
}

#[test]
fn the_key_shows_the_list_over_a_focused_terminal() {
    let (_dir, mut app) = window(&["one"]);
    let root = app.roots[0].clone();
    app.update(Ok(vec![session_row(7, None, &root)]));
    app.current_mut().open(Page::Terminal(7));
    app.attached = true;
    assert!(!app.redraw_after_input(), "typing redraws with the session");
    app.handle(Event::Key(Key::F(12).into())).unwrap();
    assert!(app.overlay.is::<Dialog>() && app.attached);
    assert!(app.redraw_after_input());
}

fn go(app: &mut App, way: char) {
    let code = if way == '<' { Key::Left } else { Key::Right };
    let event = KeyEvent::new(code, KeyModifiers::ALT);
    app.handle(Event::Key(event)).unwrap();
}

#[test]
fn back_and_forward_follow_the_way_and_a_new_place_ends_what_was_ahead() {
    let (_dir, mut app) = window(&["one", "two"]);
    visit(&mut app, "alpha.rs");
    visit(&mut app, "beta.rs");
    app.switch(1).unwrap();
    show(&mut app);
    let step = |app: &mut App, c| {
        go(app, c);
        show(app);
        (app.selected, title(app))
    };
    assert_eq!(step(&mut app, '<'), (0, "beta.rs".into()));
    assert_eq!(step(&mut app, '<'), (0, "alpha.rs".into()));
    assert_eq!(step(&mut app, '<'), (0, "Overview".into()));
    assert!(!app.can_step(-1));
    assert_eq!(step(&mut app, '>'), (0, "alpha.rs".into()));
    visit(&mut app, "gamma.rs");
    assert!(!app.can_step(1));
    assert_eq!(step(&mut app, '<'), (0, "alpha.rs".into()));
    // The buttons are there once there is a way.
    let forward = Action::Jump(JumpAction::Step(1));
    click(&mut app, forward);
    show(&mut app);
    assert_eq!(title(&app), "gamma.rs");
}

#[test]
fn places_that_are_gone_are_passed_over() {
    let (_dir, mut app) = window(&["one"]);
    visit(&mut app, "alpha.rs");
    app.current_mut().open(Page::Terminal(77));
    show(&mut app);
    visit(&mut app, "beta.rs");
    go(&mut app, '<');
    show(&mut app);
    assert_eq!(title(&app), "alpha.rs");
}
