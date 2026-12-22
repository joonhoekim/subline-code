use super::*;
use crate::{
    branch::{
        fetch::{EVERY, FetchJob, Turn},
        tests::{Remote, commit as write, line, remote},
    },
    overlay::Overlay,
    sync::Updates,
    testing::*,
};

use std::sync::atomic::AtomicBool;

struct Window {
    app: App,
    updates: Updates,
    r: Remote,
}

fn window(r: Remote) -> Window {
    let mut app = App::new(vec![r.root.clone()]).unwrap();
    draw(&mut app, 120, 40);
    let updates = Updates::start();
    let mut w = Window { app, updates, r };
    w.app.act(Action::Branch(BranchAction::Open(None))).unwrap();
    w.ready();
    w
}

impl Window {
    fn wait(&mut self, done: impl Fn(&App) -> bool) {
        wait_until(&mut self.app, &mut self.updates, done);
    }

    /// Wait for what the repository is like now.
    fn ready(&mut self) {
        let root = self.r.root.clone();
        // Only what is on the screen is read.
        draw(&mut self.app, 120, 40);
        self.app.branches.refresh();
        self.wait(|app| {
            let desk = app.branches.desk(&root);
            app.branches.asked == app.branches.answered
                && desk.is_some_and(|d| d.shown.is_some() && d.run.is_none())
        });
        draw(&mut self.app, 120, 40);
    }

    fn key(&mut self, c: char) {
        draw(&mut self.app, 120, 40);
        // A question that opens by itself takes no answer at once.
        self.wait(|app| {
            let ask = app.overlay.get::<crate::widgets::Ask>();
            ask.is_none_or(|a| a.ready())
        });
        key(&mut self.app, Key::Char(c));
    }

    /// Press a key that starts Git, and wait for the end.
    fn run(&mut self, c: char) {
        self.key(c);
        self.finish();
    }

    fn finish(&mut self) {
        self.wait(|app| !app.branches.running());
    }

    fn text(&mut self) -> String {
        screen(&mut self.app, 120, 40).join("\n")
    }

    fn shows(&mut self, text: &str) {
        let screen = self.text();
        assert!(screen.contains(text), "no {text:?} in\n{screen}");
    }

    fn desk(&self) -> &Desk {
        self.app.branches.desk(&self.r.root).unwrap()
    }
}

#[test]
fn a_new_branch_is_published_and_then_pushed_from_its_tab() {
    let r = remote();
    r.topic();
    write(&r.root, "a", "1");
    let mut w = window(r);
    w.shows("Not published");
    w.shows("Publish to origin/topic");
    w.shows("write a 1");
    assert_eq!(w.r.there("topic"), "");
    w.run('p');
    w.shows("✓ Published origin/topic with 1 commit");
    assert_eq!(w.r.there("topic"), w.r.head());
    write(&w.r.root, "a", "2");
    w.ready();
    w.shows("1 commit ahead of origin/topic");
    let push = Action::Branch(BranchAction::Push(0));
    let area = w.app.layout.screen;
    assert!(visible(&w.app, area, push));
    w.app.act(push).unwrap();
    w.finish();
    assert_eq!(w.r.there("topic"), w.r.head());
    w.ready();
    // There is nothing to push now, by key either.
    assert!(!visible(&w.app, area, push));
    assert!(w.app.act(push).unwrap_err().contains("has all commits"));
}

#[test]
fn several_remotes_are_offered_for_the_first_push() {
    let r = remote();
    git(&r.base, &["init", "-q", "--bare", "fork.git"]);
    git(&r.root, &["remote", "add", "fork", "../fork.git"]);
    r.topic();
    write(&r.root, "a", "1");
    let mut w = window(r);
    w.key('p');
    w.shows("Push 1 commit of topic to");
    w.shows("fork/topic · a new branch there");
    assert!(!w.app.branches.running());
    for c in "fork".chars() {
        w.key(c);
    }
    key(&mut w.app, Key::Enter);
    w.finish();
    let fork = w.r.base.join("fork.git");
    assert_eq!(line(&fork, &["rev-parse", "topic"]), w.r.head());
    assert_eq!(w.r.there("topic"), "");
}

#[test]
fn a_force_push_names_what_is_lost_and_asks_twice_for_the_base_branch() {
    let r = remote();
    let lost = r.arrives("main", "b", "theirs");
    git(&r.root, &["fetch", "-q"]);
    write(&r.root, "a", "1");
    let mut w = window(r);
    assert!(w.app.act(Action::Branch(BranchAction::Push(0))).is_err());
    w.key('!');
    w.shows("Rewrite the base branch origin/main?");
    // The key of the second question does not answer the first.
    w.key('f');
    w.shows("Rewrite the base branch origin/main?");
    w.key('w');
    w.shows("Replace 1 commit on origin/main?");
    w.shows("write b theirs · Colleague · NOT FROM HERE");
    w.shows("write a 1");
    draw(&mut w.app, 120, 40);
    key(&mut w.app, Key::Esc);
    assert!(!w.app.branches.running());
    assert_eq!(w.r.there("main"), lost);
    w.key('!');
    w.key('w');
    w.run('f');
    w.shows("✓ Replaced 1 commit on origin/main with 1 commit");
    assert_eq!(w.r.there("main"), w.r.head());
}

#[test]
fn a_pull_of_two_sides_shows_both_before_it_rebases_or_merges() {
    let r = remote();
    r.arrives("main", "b", "theirs");
    write(&r.root, "a", "mine");
    let mut w = window(r);
    let head = w.r.head();
    w.run('u');
    w.shows("Bring origin/main into main?");
    w.shows("write a mine");
    w.shows("write b theirs");
    assert_eq!(w.r.head(), head);
    draw(&mut w.app, 120, 40);
    key(&mut w.app, Key::Esc);
    assert_eq!(w.r.head(), head);
    w.run('u');
    w.run('r');
    w.shows("✓ Rebased onto origin/main");
    assert!(!w.r.look().apart());
}

#[test]
fn a_dirty_worktree_is_told_that_a_rebase_is_not_possible() {
    let r = remote();
    r.arrives("main", "b", "theirs");
    write(&r.root, "a", "mine");
    fs::write(r.root.join("file"), "edit").unwrap();
    let mut w = window(r);
    w.shows("1 file with changes that are not committed");
    let head = w.r.head();
    w.run('u');
    w.shows("Rebase needs a clean worktree");
    // The key of the missing choice does nothing.
    w.key('r');
    w.shows("Bring origin/main into main?");
    assert_eq!(w.r.head(), head);
    w.run('m');
    w.shows("✓ Merged origin/main");
    let kept = fs::read_to_string(w.r.root.join("file")).unwrap();
    assert_eq!(kept, "edit");
}

/// The list of branches is read.
fn listed(app: &App) -> bool {
    app.overlay
        .get::<chooser::Chooser>()
        .is_some_and(|c| !c.waits())
}

/// A rebase that waits with one file in conflict.
fn conflict() -> Window {
    let r = remote();
    r.topic();
    write(&r.root, "file", "topic\n");
    r.arrives("main", "file", "main\n");
    let mut w = window(r);
    w.run('o');
    w.shows("Bring origin/main into topic?");
    w.run('r');
    w.shows("1 file in conflict");
    w
}

#[test]
fn a_conflict_is_resolved_by_side_and_the_rebase_continued() {
    let mut w = conflict();
    w.shows("Rebasing topic onto origin/main · 1 of 1");
    w.shows("Take origin/main");
    w.shows("Take topic");
    let go = Action::Branch(BranchAction::Go(0, Step::Continue));
    let error = w.app.act(go).unwrap_err();
    assert!(error.contains("Resolve the conflicts"));
    w.key('2');
    w.shows("Take the whole file from topic?");
    key(&mut w.app, Key::Enter);
    w.finish();
    let text = fs::read_to_string(w.r.root.join("file")).unwrap();
    assert_eq!(text, "topic\n");
    w.run('g');
    w.shows("✓ The rebase is finished");
    assert!(w.r.look().operation.is_none());
}

#[test]
fn markers_that_remain_ask_before_a_file_counts_as_resolved() {
    let mut w = conflict();
    w.key('v');
    w.wait(|app| app.overlay.is_open());
    assert_eq!(w.r.look().conflicts.len(), 1);
    draw(&mut w.app, 120, 40);
    key(&mut w.app, Key::Esc);
    fs::write(w.r.root.join("file"), "both\n").unwrap();
    w.key('v');
    let root = w.r.root.clone();
    w.wait(|app| {
        let desk = app.branches.desk(&root).unwrap();
        desk.snapshot().is_some_and(|s| s.conflicts.is_empty())
    });
}

#[test]
fn an_abort_says_what_is_thrown_away() {
    let mut w = conflict();
    w.key('x');
    w.shows("Abort the rebase?");
    w.shows("topic goes back to");
    w.shows("The changes in 1 file are lost");
    w.run('a');
    w.shows("✓ The rebase is aborted");
    assert_eq!(line(&w.r.root, &["branch", "--show-current"]), "topic");
}

#[test]
fn a_switch_names_the_sessions_and_changes_it_affects() {
    let r = remote();
    git(&r.root, &["branch", "quiet"]);
    let mut w = window(r);
    let choose = |w: &mut Window| {
        w.key('b');
        w.wait(listed);
        for c in "quiet".chars() {
            w.key(c);
        }
        key(&mut w.app, Key::Enter);
        draw(&mut w.app, 120, 40);
    };
    let root = w.r.root.clone();
    w.app.trees[0].sessions = vec![session_row(7, None, &root)];
    // The tab has not seen this yet. The list looks for itself.
    fs::write(root.join("file"), "edit").unwrap();
    choose(&mut w);
    w.shows("Switch this worktree to quiet?");
    w.shows("1 session works in these files: job-7");
    w.shows("1 file with changes come along");
    draw(&mut w.app, 120, 40);
    key(&mut w.app, Key::Esc);
    assert_eq!(line(&root, &["branch", "--show-current"]), "main");
    choose(&mut w);
    w.run('s');
    assert_eq!(line(&root, &["branch", "--show-current"]), "quiet");
    assert_eq!(w.app.current().tree.branch, "quiet");
}

#[test]
fn a_branch_of_another_worktree_leads_there() {
    let r = remote();
    git(&r.root, &["worktree", "add", "-q", "-b", "busy", "../busy"]);
    let place = r.base.join("busy");
    let mut w = window(r);
    w.key('b');
    w.wait(listed);
    w.shows("busy · open in");
    for c in "busy".chars() {
        w.key(c);
    }
    key(&mut w.app, Key::Enter);
    assert_eq!(w.app.current().tree.root, place);
    assert_eq!(line(&w.r.root, &["branch", "--show-current"]), "main");
}

#[test]
fn a_typed_name_becomes_a_new_branch_where_the_user_wants_it() {
    let mut w = window(remote());
    w.key('b');
    w.wait(listed);
    for c in "new one".chars() {
        w.key(c);
    }
    draw(&mut w.app, 120, 40);
    key(&mut w.app, Key::Enter);
    w.shows("Where does new-one start?");
    w.run('h');
    assert_eq!(line(&w.r.root, &["branch", "--show-current"]), "new-one");
}

#[test]
fn the_base_is_chosen_from_the_list_of_branches() {
    let r = remote();
    git(&r.root, &["branch", "release"]);
    r.topic();
    let mut w = window(r);
    w.key('=');
    w.wait(listed);
    w.shows("Compare topic with");
    for c in "release".chars() {
        w.key(c);
    }
    key(&mut w.app, Key::Enter);
    w.finish();
    w.shows("Even with the base branch release");
}

#[test]
fn nothing_is_fetched_unless_the_setting_says_so() {
    let r = remote();
    write(&r.root, "a", "mine");
    let theirs = r.arrives("main", "b", "theirs");
    let mut w = window(r);
    assert!(FetchJob::visible(&w.app).is_none());
    w.app.preferences.choose(&EVERY, 1);
    // A task of the user in another window goes first.
    let user = Turn::take(&w.r.root, &AtomicBool::new(false)).unwrap();
    let reply = FetchJob::visible(&w.app).unwrap().read();
    assert!(!FetchJob::apply(reply, &mut w.app));
    drop(user);
    let job = FetchJob::visible(&w.app).unwrap();
    let reply = job.read();
    assert!(FetchJob::apply(reply, &mut w.app));
    let known = line(&w.r.root, &["rev-parse", "origin/main"]);
    assert_eq!(known, theirs);
    assert!(w.desk().unfetched.is_none());
    // It only reads. The branch and the remote stay as they are.
    assert_eq!(w.r.there("main"), theirs);
    // Another window asks too early.
    let job = FetchJob::visible(&w.app).unwrap();
    let reply = job.read();
    assert!(!FetchJob::apply(reply, &mut w.app));
    git(&w.r.root, &["remote", "set-url", "origin", "../nowhere"]);
    fs::remove_file(w.r.root.join(".git/slc-fetched")).unwrap();
    let job = FetchJob::visible(&w.app).unwrap();
    let reply = job.read();
    FetchJob::apply(reply, &mut w.app);
    w.shows("Fetching by itself failed");
}

#[test]
fn every_part_can_be_reached_in_a_small_window() {
    let mut w = conflict();
    let mut seen = String::new();
    for _ in 0..30 {
        seen += &screen(&mut w.app, 44, 10).join("\n");
        key(&mut w.app, Key::PageDown);
    }
    for text in [
        "Rebasing topic",
        "Continue",
        "Abort",
        "in conflict",
        "Mark resolved",
    ] {
        assert!(seen.contains(text), "no {text:?} in\n{seen}");
    }
}

#[test]
fn after_a_rewrite_a_force_push_is_offered_first() {
    let r = remote();
    r.topic();
    write(&r.root, "a", "1");
    let mut w = window(r);
    w.run('p');
    git(&w.r.root, &["commit", "-q", "--amend", "-m", "better"]);
    w.ready();
    w.shows("origin/topic still has 1 commit from before");
    w.shows("Old commits on origin/topic · 1");
    // A commit of somebody else on top makes it a case for a pull again.
    w.r.arrives("topic", "b", "theirs");
    git(&w.r.root, &["fetch", "-q"]);
    w.ready();
    w.shows("Went apart from origin/topic");
    w.shows("To pull from origin/topic · 2");
}

#[test]
fn only_what_the_server_says_to_the_user_stays() {
    assert!(said(
        "remote: Create a pull request: https://example.org/new"
    ));
    for line in ["remote: ", "remote: Total 3 (delta 0)", "To ../origin.git"] {
        assert!(!said(line));
    }
}

#[test]
fn running_work_keeps_a_commit_and_the_window_from_ending_unasked() {
    use std::os::unix::fs::PermissionsExt;
    let r = remote();
    let hook = r.root.join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\nexec sleep 600\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    write(&r.root, "a", "1");
    let mut w = window(r);
    let before = w.r.there("main");
    w.key('p');
    w.shows("Pushing to origin/main…");
    // One task at a time.
    let sync = w.app.act(Action::Branch(BranchAction::Sync(0)));
    assert!(sync.unwrap_err().contains("still running"));
    w.app.act(Action::Quit).unwrap();
    w.shows("Stop Git and quit?");
    key(&mut w.app, Key::Esc);
    draw(&mut w.app, 120, 40);
    w.app
        .handle(Event::Key(KeyEvent::new(Key::Char('x'), KeyModifiers::ALT)))
        .unwrap();
    w.finish();
    w.shows("Stopped");
    assert_eq!(w.r.there("main"), before);
}

#[test]
fn the_keys_of_the_tab_never_act_on_the_window() {
    let r = remote();
    let mut w = window(r);
    let before = w.text();
    for c in ['g', 's', 'x', '1', '2', 'v'] {
        draw(&mut w.app, 120, 40);
        let event = KeyEvent::new(Key::Char(c), KeyModifiers::NONE);
        let error = w.app.handle(Event::Key(event)).unwrap_err();
        assert!(error.starts_with("No "), "{c}: {error}");
        assert_eq!(w.text(), before, "{c}");
    }
    // The same key twice aborts the rebase and then does nothing.
    let mut w = conflict();
    w.key('x');
    w.run('a');
    assert!(commands::find(&w.app, &KeyEvent::new(Key::Char('x'), KeyModifiers::NONE)).is_some());
    let _ = w.app.handle(Event::Key(KeyEvent::new(
        Key::Char('x'),
        KeyModifiers::NONE,
    )));
    assert!(matches!(w.app.current().page(), Some(Page::Branch(_))));
}

#[test]
fn the_work_of_others_has_a_question_of_its_own() {
    let r = remote();
    r.topic();
    write(&r.root, "a", "1");
    let mut w = window(r);
    w.run('p');
    let theirs = w.r.arrives("topic", "b", "theirs");
    git(&w.r.root, &["fetch", "-q"]);
    git(&w.r.root, &["commit", "-q", "--amend", "-m", "better"]);
    w.ready();
    w.key('!');
    w.shows("Remove the work of others from origin/topic?");
    w.shows("write b theirs · Colleague");
    w.key('f');
    w.shows("Remove the work of others");
    w.key('d');
    w.shows("Replace 2 commits on origin/topic?");
    w.shows("NOT FROM HERE");
    draw(&mut w.app, 120, 40);
    key(&mut w.app, Key::Esc);
    assert_eq!(w.r.there("topic"), theirs);
}

#[test]
fn leaving_a_commit_on_no_branch_asks_first() {
    let r = remote();
    git(&r.root, &["switch", "-q", "--detach"]);
    write(&r.root, "a", "loose");
    let head = r.head();
    let mut w = window(r);
    w.key('b');
    w.wait(listed);
    key(&mut w.app, Key::Enter);
    w.shows("1 commit here on no branch");
    w.shows("write a loose");
    assert_eq!(w.r.head(), head);
}

#[test]
fn a_task_of_the_user_ends_a_fetch_by_itself() {
    use std::os::unix::fs::PermissionsExt;
    let r = remote();
    let (ready, ssh) = (r.base.join("ready"), r.base.join("ssh"));
    let script = format!("#!/bin/sh\ntouch '{}'\nexec sleep 600\n", ready.display());
    fs::write(&ssh, script).unwrap();
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
    let mut w = window(r);
    w.app.preferences.choose(&EVERY, 1);
    git(
        &w.r.root,
        &["config", "core.sshCommand", ssh.to_str().unwrap()],
    );
    git(&w.r.root, &["remote", "set-url", "origin", "host:x"]);
    let job = FetchJob::visible(&w.app).unwrap();
    let timed = std::thread::spawn(move || job.read());
    w.wait(|_| ready.exists());
    assert!(!w.r.root.join(".git/refs/remotes/origin/main.lock").exists());
    git(&w.r.root, &["remote", "set-url", "origin", "../origin.git"]);
    w.run('f');
    w.shows("✓ Fetched");
    // Making way is not a failure to report.
    assert!(!FetchJob::apply(timed.join().unwrap(), &mut w.app));
    assert!(w.desk().unfetched.is_none());
}

fn takes_work(w: &mut Window) {
    w.app.stores = crate::project_settings::Stores::at(w.r.root.parent().unwrap());
    w.app.hands.agents = vec![crate::agents::catalog::Agent {
        prompt: crate::agents::catalog::Prompt::Argument,
        ..agent_named("no-such-agent")
    }];
}

fn brief(w: &mut Window, action: HandAction) -> String {
    draw(&mut w.app, 120, 40);
    click(&mut w.app, Action::Hand(action));
    w.wait(|app| !app.overlay.has(|o| o.waits()));
    screen(&mut w.app, 120, 70).join("\n")
}

#[test]
fn a_refused_push_is_handed_over_with_what_the_hook_said() {
    use std::os::unix::fs::PermissionsExt;
    let r = remote();
    r.topic();
    write(&r.root, "a", "1");
    let hook = r.root.join(".git/hooks/pre-push");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(&hook, "#!/bin/sh\necho 'tests: 2 failed' >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let mut w = window(r);
    takes_work(&mut w);
    assert!(!w.text().contains("Hand to an agent"));
    w.run('p');
    let text = brief(&mut w, HandAction::Git(0));
    assert!(
        text.contains("> tests: 2 failed") && text.contains("What failed"),
        "{text}"
    );
}

#[test]
fn conflicts_are_handed_over_with_the_operation_and_the_files() {
    let mut w = conflict();
    assert!(!w.text().contains("Hand to an agent"), "no agent is here");
    takes_work(&mut w);
    let text = brief(&mut w, HandAction::Conflicts(0));
    for part in ["A rebase has stopped", "> origin/main"] {
        assert!(text.contains(part), "{part}\n{text}");
    }
    // The files stand further down.
    for _ in 0..60 {
        let down = crossterm::event::KeyCode::Down;
        w.app.handle(Event::Key(down.into())).unwrap();
    }
    let text = screen(&mut w.app, 120, 70).join("\n");
    assert!(text.contains("> file · changed on both"), "{text}");
}
