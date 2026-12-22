use super::*;
use crate::{
    app::{ListingAction, ProjectAction, WorktreeAction},
    labels::Edit,
    testing::*,
};

/// A window with two projects: `atlas` with the branches `zeta` and `beta`,
/// and `birch`.
struct Fixture {
    _temp: tempfile::TempDir,
    app: App,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    for name in ["birch", "atlas"] {
        let root = base.join(name);
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        let first = ["commit", "-q", "--allow-empty", "--no-gpg-sign", "-m", "x"];
        git(&root, &first);
    }
    for branch in ["zeta", "beta"] {
        let path = format!("../{branch}");
        let add = ["worktree", "add", "-q", "-b", branch, &path];
        git(&base.join("atlas"), &add);
    }
    let app = App::new(vec![base.join("birch"), base.join("atlas")]).unwrap();
    Fixture { _temp: temp, app }
}

impl Fixture {
    fn index(&self, name: &str) -> usize {
        let mut roots = self.app.roots.iter();
        roots.position(|r| r.ends_with(name)).unwrap()
    }

    fn root(&self, name: &str) -> PathBuf {
        self.app.roots[self.index(name)].clone()
    }

    fn choose(&mut self, setting: &'static Setting, choice: usize) {
        self.app.preferences.choose(setting, choice);
        self.app.poll_listing();
    }

    fn agent(&mut self, name: &str, state: State) {
        let i = self.index(name);
        let mut session = session_row(i as u64 + 1, None, &self.app.roots[i].clone());
        session.agent_program = Some("codex".into());
        session.activity.own = Some(state);
        session.activity.state = Some(state);
        self.app.trees[i].sessions = vec![session];
    }

    /// The folders of the listed worktrees from top to bottom.
    fn names(&self) -> Vec<String> {
        let (rows, _) = self.app.listed();
        let root = |row: Row| label(&self.app.trees[row.index].tree.root);
        rows.into_iter().map(root).collect()
    }

    /// As if the user did nothing for a while, with the pointer elsewhere.
    fn rest(&mut self) -> bool {
        self.app.listing.touched = None;
        self.app.listing.made = None;
        self.app.listing.pointer = None;
        self.app.poll_listing()
    }
}

#[test]
fn the_order_follows_the_choice_and_the_main_checkout_comes_first() {
    let mut f = fixture();
    let git_order = ["birch", "atlas", "beta", "zeta"];
    assert_eq!(f.names(), git_order);
    let zeta = f.root("zeta");
    let text = Edit::Text {
        name: "Aardvark".into(),
        note: String::new(),
    };
    f.app.labels.edit(&zeta, text);
    f.choose(&SORT, 1);
    assert_eq!(f.names(), ["atlas", "zeta", "beta", "birch"]);
    f.app.labels.edit(&zeta, Edit::Used(20));
    let birch = f.root("birch");
    f.app.labels.edit(&birch, Edit::Used(10));
    f.choose(&SORT, 2);
    assert_eq!(f.names(), ["atlas", "zeta", "beta", "birch"]);
    f.agent("birch", State::Done);
    f.agent("beta", State::Working);
    f.choose(&SORT, 3);
    assert_eq!(f.names(), ["birch", "atlas", "beta", "zeta"]);
    f.choose(&SORT, 0);
    assert_eq!(f.names(), git_order);
}

#[test]
fn rows_stay_while_the_user_points_or_types_and_move_afterwards() {
    let mut f = fixture();
    f.choose(&SORT, 3);
    draw(&mut f.app, 120, 24);
    let before = f.names();
    f.agent("beta", State::Waiting);
    // The pointer rests in the list.
    pointer_event(&mut f.app, (3, 4), MouseEventKind::Moved);
    f.app.listing.touched = None;
    f.app.listing.made = None;
    assert!(!f.app.poll_listing());
    assert_eq!(f.names(), before);
    // It leaves, but a key was just pressed.
    pointer_event(&mut f.app, (60, 12), MouseEventKind::Moved);
    f.app.listing.touched = Some(Instant::now());
    f.app.listing.made = None;
    assert!(!f.app.poll_listing());
    f.app.listing.touched = Instant::now().checked_sub(QUIET);
    assert!(f.app.poll_listing());
    assert_eq!(f.names(), ["atlas", "beta", "zeta", "birch"]);
    // The keys follow what is on screen.
    f.app.selected = f.index("atlas");
    assert_eq!(f.app.neighbour(1, false), Some(f.index("beta")));
    assert_eq!(f.app.neighbour(-1, true), Some(f.index("birch")));
}

#[test]
fn a_new_worktree_joins_its_project_without_moving_the_others() {
    let mut f = fixture();
    f.rest();
    draw(&mut f.app, 120, 24);
    pointer_event(&mut f.app, (3, 4), MouseEventKind::Moved);
    let atlas = f.root("atlas");
    git(
        &atlas,
        &["worktree", "add", "-q", "-b", "alpha", "../alpha"],
    );
    f.app.rediscover().unwrap();
    f.app.poll_listing();
    assert_eq!(f.names(), ["birch", "atlas", "beta", "zeta", "alpha"]);
    git(&atlas, &["worktree", "remove", "../zeta"]);
    f.app.rediscover().unwrap();
    assert_eq!(f.names(), ["birch", "atlas", "beta", "alpha"]);
}

#[test]
fn groups_by_state_name_the_project_and_put_who_waits_first() {
    let mut f = fixture();
    f.agent("zeta", State::Waiting);
    f.agent("birch", State::Working);
    f.choose(&GROUP, 1);
    assert_eq!(f.names(), ["zeta", "birch", "atlas", "beta"]);
    let lines = screen(&mut f.app, 120, 24);
    let left = |y: usize| lines[y].chars().take(24).collect::<String>();
    assert!(left(1).contains("Needs you"), "{lines:?}");
    assert!(left(2).contains("zeta atlas"), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("Quiet")));
    // Folded projects are of no concern here.
    f.app.collapsed.insert(f.root("atlas"));
    let again = screen(&mut f.app, 120, 24);
    // The panels beside the list fill in their own time.
    let list = |lines: &[String]| -> Vec<String> {
        let left = |l: &String| l.chars().take(24).collect();
        lines[..23].iter().map(left).collect()
    };
    assert_eq!(list(&lines), list(&again));
}

#[test]
fn what_is_left_out_is_counted_and_one_click_brings_it_back() {
    let mut f = fixture();
    f.agent("zeta", State::Idle);
    f.choose(&SHOWN, 2);
    // The selected worktree is always there.
    assert_eq!(f.names(), ["birch", "zeta"]);
    let lines = screen(&mut f.app, 120, 24);
    assert!(lines[22].contains("2 hidden · show"), "{lines:?}");
    click(&mut f.app, Action::Listing(ListingAction::Choose(2, 0)));
    f.app.poll_listing();
    assert_eq!(f.names().len(), 4);
}

#[test]
fn typing_filters_by_every_word_and_enter_opens_the_marked_row() {
    let mut f = fixture();
    let beta = f.root("beta");
    let text = Edit::Text {
        name: "Billing".into(),
        note: "ask Kim".into(),
    };
    f.app.labels.edit(&beta, text);
    draw(&mut f.app, 120, 24);
    key(&mut f.app, Key::Char('G'));
    for c in "atlas K".chars() {
        key(&mut f.app, Key::Char(c));
    }
    assert_eq!(f.names(), ["beta"]);
    key(&mut f.app, Key::Backspace);
    assert_eq!(f.names(), ["atlas", "beta", "zeta"]);
    f.app.collapsed.insert(f.root("atlas"));
    let lines = screen(&mut f.app, 120, 24);
    assert!(lines[1].contains("atlas"), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("zeta")), "{lines:?}");
    key(&mut f.app, Key::Down);
    key(&mut f.app, Key::Down);
    key(&mut f.app, Key::Enter);
    assert_eq!(f.app.selected, f.index("zeta"));
    assert!(!f.app.listing.open);
    assert_eq!(f.names().len(), 4);

    key(&mut f.app, Key::Char('G'));
    key(&mut f.app, Key::Char('q'));
    assert!(screen(&mut f.app, 60, 12).join("").contains("No match"));
    key(&mut f.app, Key::Enter);
    assert!(!f.app.listing.typing);
    assert_eq!(f.app.selected, f.index("zeta"));
}

#[test]
fn the_menu_offers_every_choice_by_pointer_and_key() {
    let mut f = fixture();
    draw(&mut f.app, 60, 14);
    key(&mut f.app, Key::Char('V'));
    let lines = screen(&mut f.app, 60, 14).join("\n");
    assert!(lines.contains("✓ Order: own"), "{lines}");
    for _ in 0..3 {
        key(&mut f.app, Key::Down);
    }
    key(&mut f.app, Key::Enter);
    f.app.poll_listing();
    assert_eq!(f.app.preferences.choice(&SORT), 1);
    assert_eq!(f.names()[0], "atlas");
}

fn at(app: &App, action: Action) -> (u16, u16) {
    let hit = app.layout.targets.iter().find(|(_, a)| *a == action);
    let area = hit.unwrap().0;
    (area.x + 3, area.y)
}

fn row_of(app: &App, i: usize) -> (u16, u16) {
    at(app, Action::Worktrees(WorktreeAction::Switch(i)))
}

fn heading_of(app: &App, name: &str) -> (u16, u16) {
    let fold = |a: &Action| match a {
        Action::Projects(ProjectAction::Fold(i)) => app.roots[*i].ends_with(name),
        _ => false,
    };
    let hit = app.layout.targets.iter().find(|(_, a)| fold(a)).unwrap();
    (hit.0.x + 3, hit.0.y)
}

#[test]
fn dragging_a_row_gives_it_the_place_of_another_and_a_click_still_opens() {
    let mut f = fixture();
    draw(&mut f.app, 120, 24);
    let (beta, zeta) = (f.index("beta"), f.index("zeta"));
    let (from, to) = (row_of(&f.app, zeta), row_of(&f.app, beta));
    drag(&mut f.app, from, to);
    f.app.poll_listing();
    assert_eq!(f.names(), ["birch", "atlas", "zeta", "beta"]);
    assert_eq!(f.app.selected, zeta, "the button already opened it");
    // The order is by worktree, so it holds when the list is made again.
    f.app.rediscover().unwrap();
    f.rest();
    assert_eq!(f.names(), ["birch", "atlas", "zeta", "beta"]);

    draw(&mut f.app, 120, 24);
    let (from, to) = (heading_of(&f.app, "atlas"), heading_of(&f.app, "birch"));
    drag(&mut f.app, from, to);
    f.app.poll_listing();
    assert_eq!(f.names(), ["atlas", "zeta", "beta", "birch"]);
    assert!(f.app.collapsed.is_empty(), "a drag does not fold");
    draw(&mut f.app, 120, 24);
    let point = heading_of(&f.app, "atlas");
    drag(&mut f.app, point, point);
    assert_eq!(f.app.collapsed.len(), 1, "a click does");
}

#[test]
fn rows_that_move_below_a_resting_pointer_make_no_drag_of_a_click() {
    let mut f = fixture();
    draw(&mut f.app, 120, 24);
    let zeta = f.index("zeta");
    let point = row_of(&f.app, zeta);
    pointer_event(&mut f.app, point, MouseEventKind::Down(MouseButton::Left));
    // An agent starts in the worktree above before the button is released.
    f.agent("beta", State::Working);
    draw(&mut f.app, 120, 24);
    assert_ne!(f.app.row_at(point.into()), Some((zeta, false)));
    pointer_event(&mut f.app, point, MouseEventKind::Up(MouseButton::Left));
    assert_eq!(f.names(), ["birch", "atlas", "beta", "zeta"]);
    assert!(
        f.app.labels.of(&f.root("zeta")).is_none(),
        "no order is kept"
    );
}

#[test]
fn a_row_stays_in_its_project_and_other_orders_say_why_it_does_not_move() {
    let mut f = fixture();
    let (birch, beta) = (f.index("birch"), f.index("beta"));
    let why = f.app.move_row(beta, birch, false).unwrap_err();
    assert_eq!(why, "A worktree stays below its project");
    f.choose(&SORT, 1);
    let why = f.app.move_row(beta, f.index("zeta"), false).unwrap_err();
    assert!(why.contains("your own order"), "{why}");
    f.choose(&SORT, 0);
    f.app
        .act(Action::Listing(ListingAction::Move(f.index("zeta"), -1)))
        .unwrap();
    f.app.poll_listing();
    assert_eq!(f.names(), ["birch", "atlas", "zeta", "beta"]);
    f.app
        .act(Action::Listing(ListingAction::MoveProject(birch, 1)))
        .unwrap();
    f.app.poll_listing();
    assert_eq!(f.names(), ["atlas", "zeta", "beta", "birch"]);
}

#[test]
fn details_are_one_quiet_line_that_fits_a_narrow_list() {
    let mut f = fixture();
    let beta = f.root("beta");
    let facts = crate::facts::Facts {
        ahead: 2,
        behind: 1,
        changes: 3,
        ..Default::default()
    };
    f.app.facts.set(&beta, facts);
    let text = Edit::Text {
        name: "Billing".into(),
        note: "ask Kim about the 세금 rules".into(),
    };
    f.app.labels.edit(&beta, text);
    let before = screen(&mut f.app, 100, 24);
    assert!(!before.join("").contains("↑2"));
    f.choose(&DETAILS, 1);
    let lines = screen(&mut f.app, 100, 24);
    let at = lines.iter().position(|l| l.contains("Billing")).unwrap();
    let detail: String = lines[at + 1].chars().take(24).collect();
    assert!(detail.contains("beta  ↑2 ↓1 ±3"), "{detail:?}");
    // A click on the line is a click on the worktree.
    let action = Action::Worktrees(WorktreeAction::Switch(f.index("beta")));
    assert_eq!(f.app.layout.hit((4, at as u16 + 1).into()), Some(action));
    // The line is there before anything is known, so no row moves later.
    let zeta = lines.iter().position(|l| l.contains("zeta")).unwrap();
    f.app.facts.set(&f.root("zeta"), Default::default());
    let later = screen(&mut f.app, 100, 24);
    assert_eq!(later.iter().position(|l| l.contains("zeta")), Some(zeta));
    assert!(later[zeta + 1].contains("clean"));
    let merged = crate::facts::Facts {
        merged: Some("main".into()),
        ..Default::default()
    };
    f.app.facts.set(&f.root("zeta"), merged);
    let later = screen(&mut f.app, 100, 24);
    assert!(later[zeta + 1].contains("merged"), "{later:?}");
}

#[test]
fn new_results_are_marked_until_the_user_was_there() {
    let mut f = fixture();
    f.agent("beta", State::Done);
    let beta = f.index("beta");
    assert_eq!(f.app.need(beta), Need::New);
    let marked = |app: &mut App| screen(app, 120, 24).iter().any(|l| l.contains("• beta"));
    assert!(marked(&mut f.app));
    // Folded, the project tells.
    let atlas = f.root("atlas");
    f.app.collapsed.insert(atlas.clone());
    let lines = screen(&mut f.app, 120, 24);
    let heading = lines.iter().find(|l| l.contains("atlas")).unwrap();
    assert!(heading.contains('•'), "{lines:?}");
    f.app.collapsed.clear();

    f.app.set_unread(beta, false);
    assert_eq!(f.app.need(beta), Need::Quiet);
    f.app.set_unread(beta, true);
    assert!(marked(&mut f.app));
    f.app.switch(beta).unwrap();
    assert!(!f.app.labels.unread(&f.root("beta")));
    assert_eq!(f.app.need(beta), Need::Quiet, "switching there clears it");
}

#[test]
fn several_worktrees_are_chosen_by_click_and_key_and_share_a_menu() {
    let mut f = fixture();
    draw(&mut f.app, 120, 24);
    let press = |app: &mut App, i: usize, modifiers| {
        let (column, row) = row_of(app, i);
        let kind = MouseEventKind::Down(MouseButton::Left);
        let event = crossterm::event::MouseEvent {
            kind,
            column,
            row,
            modifiers,
        };
        app.handle(Event::Mouse(event)).unwrap();
        draw(app, 120, 24);
    };
    let (zeta, beta) = (f.index("zeta"), f.index("beta"));
    let selected = f.app.selected;
    press(&mut f.app, zeta, KeyModifiers::CONTROL);
    press(&mut f.app, beta, KeyModifiers::SHIFT);
    assert_eq!(f.app.marked(), [beta, zeta]);
    assert_eq!(f.app.selected, selected, "choosing opens nothing");
    let menu = f.app.marked_menu();
    let names: Vec<_> = menu.iter().map(|(name, _)| &**name).collect();
    assert_eq!(names, ["Remove 2 worktrees…", "Clear selected worktrees"]);
    key(&mut f.app, Key::Esc);
    assert!(f.app.marked().is_empty());
    key(&mut f.app, Key::Char('K'));
    assert_eq!(f.app.marked(), [selected]);
    press(&mut f.app, zeta, KeyModifiers::NONE);
    assert!(f.app.marked().is_empty(), "a plain click starts again");
}

#[test]
fn one_session_can_be_ended_from_its_menus_after_a_question() {
    let mut f = fixture();
    f.agent("zeta", State::Idle);
    let i = f.index("zeta");
    let id = f.app.trees[i].sessions[0].id;
    f.app
        .act(Action::Sessions(SessionAction::Open(id)))
        .unwrap();
    f.app
        .act(Action::View(ViewAction::Select(Panel::Agents)))
        .unwrap();
    for (left, target) in [
        (true, Action::Sessions(SessionAction::Open(id))),
        (false, Action::View(ViewAction::Open(0))),
    ] {
        draw(&mut f.app, 120, 24);
        let columns = if left { 0..24 } else { 90..119 };
        let at = (0..24)
            .flat_map(|y| columns.clone().map(move |x| (x, y)))
            .find(|&p| f.app.layout.hit(p.into()) == Some(target))
            .unwrap();
        pointer_event(&mut f.app, at, MouseEventKind::Down(MouseButton::Right));
        let end = rendered_point(&mut f.app, "End session…", 120, 24);
        pointer_event(&mut f.app, end, MouseEventKind::Down(MouseButton::Left));
        let text = screen(&mut f.app, 100, 24).join("\n");
        assert!(
            text.contains("End session ") && text.contains("?"),
            "{text}"
        );
        key(&mut f.app, Key::Esc);
        assert!(!f.app.overlay.is_open());
    }
}

#[test]
fn ending_sessions_of_several_worktrees_names_them_first() {
    let mut f = fixture();
    f.agent("zeta", State::Idle);
    f.agent("beta", State::Working);
    for name in ["zeta", "beta"] {
        let i = f.index(name);
        f.app.mark_worktree(i, false);
    }
    f.app.act(Action::Listing(ListingAction::End)).unwrap();
    let text = screen(&mut f.app, 100, 24).join("\n");
    assert!(text.contains("End 2 sessions?"), "{text}");
    assert!(
        text.contains("zeta · ") && text.contains("beta · "),
        "{text}"
    );
    key(&mut f.app, Key::Esc);
    // Nobody agrees to names that were not on screen.
    let i = f.index("beta");
    let root = f.root("beta");
    let many = (10..40).map(|id| session_row(id, None, &root));
    f.app.trees[i].sessions.extend(many);
    assert_eq!(f.app.marked().len(), 2, "the choice outlives a look");
    f.app.act(Action::Listing(ListingAction::End)).unwrap();
    draw(&mut f.app, 100, 24);
    key(&mut f.app, Key::Char('e'));
    assert!(f.app.overlay.is_open() && f.app.sending.is_none());
}
