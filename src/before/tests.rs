use super::{
    Key as Number,
    dialog::Dialog,
    store::{Contents, Seen, change, claim_in, dismiss_in, screens},
    *,
};
use crate::{
    agents::{catalog::Prompt, options::Options},
    app::BeforeAction,
    project_settings::{Place as File, Stores},
    testing::*,
};
use crossterm::event::KeyCode as Key;
use std::collections::HashSet;

fn entry(daemon: &str, id: u64) -> Entry {
    Entry {
        key: Number {
            daemon: daemon.into(),
            id,
        },
        identity: Some(format!("{daemon}-{id}")),
        name: format!("job-{id}"),
        project: "/p".into(),
        root: "/p".into(),
        dir: None,
        agent: None,
        conversation: None,
        seen: 0,
        gone: None,
    }
}

fn seen(daemon: &str, ids: &[u64], now: u64) -> Seen {
    let here: Vec<_> = ids.iter().map(|&id| entry(daemon, id)).collect();
    Seen {
        daemon: Some(daemon.into()),
        alive: here
            .iter()
            .map(|e| (e.key.id, e.identity.clone()))
            .collect(),
        here,
        closed: HashSet::new(),
        places: vec![],
        now,
    }
}

fn ids(list: &[Entry]) -> Vec<u64> {
    list.iter().map(|e| e.key.id).collect()
}

#[test]
fn sessions_of_a_daemon_that_is_gone_are_offered() {
    let mut all = Contents::default();
    all.update(seen("a", &[1, 2], 0));
    assert!(all.before.is_empty());
    all.update(seen("b", &[1], 100));
    assert_eq!((ids(&all.before), ids(&all.open)), (vec![1, 2], vec![1]));
    assert_eq!(all.before[0].key.daemon, "a");
    // They stay on offer, also after another reboot.
    all.update(seen("c", &[], 200));
    assert_eq!(ids(&all.before), [1, 2, 1]);
}

#[test]
fn a_session_the_user_closed_is_not_offered() {
    let mut all = Contents::default();
    all.update(seen("a", &[1, 2, 3], 0));
    let mut now = seen("a", &[3], 100);
    now.closed.insert(1);
    all.update(now);
    // Session 2 was killed. That can be the start of a shutdown.
    assert_eq!(ids(&all.open), [2, 3]);
    all.update(seen("a", &[3], 131));
    assert_eq!(ids(&all.open), [3]);
    all.update(seen("b", &[], 140));
    assert_eq!(ids(&all.before), [3]);
}

#[test]
fn a_shutdown_ends_the_sessions_before_the_daemon() {
    let mut all = Contents::default();
    all.update(seen("a", &[1], 0));
    all.update(seen("a", &[], 100));
    let gone = Seen {
        daemon: None,
        ..seen("a", &[], 105)
    };
    all.update(gone);
    assert_eq!(ids(&all.before), [1]);
}

#[test]
fn a_hot_restart_keeps_its_sessions_out_of_the_list() {
    let mut all = Contents::default();
    all.update(seen("a", &[1, 2], 0));
    // For a moment nothing answers.
    all.update(Seen {
        daemon: None,
        ..seen("a", &[], 1)
    });
    assert_eq!(ids(&all.before), [1, 2]);
    let mut after = seen("b", &[1], 2);
    after.alive = vec![(1, Some("a-1".into()))];
    after.here[0].identity = Some("a-1".into());
    all.update(after);
    assert_eq!((ids(&all.before), ids(&all.open)), (vec![2], vec![1]));
}

#[test]
fn only_one_window_gets_an_entry_and_forgetting_deletes_the_screen() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path().join("state");
    change(&state, |all| {
        all.update(seen("a", &[1, 2], 0));
        all.update(seen("b", &[], 9));
    })
    .unwrap();
    let (one, two) = (entry("a", 1).key, entry("a", 2).key);
    screens(&state, |all| {
        all.push((one.clone(), "secret".into()));
        all.push((two.clone(), "other".into()));
    })
    .unwrap();
    assert_eq!(
        ids(&claim_in(&state, std::slice::from_ref(&two)).unwrap()),
        [2]
    );
    assert!(claim_in(&state, &[two]).unwrap().is_empty());
    let file = state.join("before/last-screens.json");
    assert!(fs::read_to_string(&file).unwrap().contains("secret"));
    dismiss_in(&state, &[one]).unwrap();
    assert!(!fs::read_to_string(&file).unwrap().contains("secret"));
    // The oldest go when there are too many.
    screens(&state, |all| {
        for id in 0..100 {
            all.push((entry("z", id).key, "x".repeat(64 * 1024)));
        }
    })
    .unwrap();
    screens(&state, |all| {
        assert_eq!((all.len(), all[0].0.id), (80, 20));
    })
    .unwrap();
    // Turning the setting off leaves no file.
    screens(&state, Vec::clear).unwrap();
    assert!(!file.exists());
    assert!(change(&state, |all| all.before.is_empty()).unwrap());
}

#[test]
fn a_damaged_list_is_kept_aside() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path().join("state");
    change(&state, |all| all.update(seen("a", &[1], 0))).unwrap();
    let folder = state.join("before");
    fs::write(folder.join("sessions.json"), "{").unwrap();
    change(&state, |all| assert!(all.open.is_empty())).unwrap();
    let kept = fs::read_to_string(folder.join("sessions.unreadable.json"));
    assert_eq!(kept.unwrap(), "{");
}

fn agent(id: &str, program: &str) -> Agent {
    Agent {
        id: id.into(),
        name: id.into(),
        command: vec![program.into()],
        prompt: Prompt::None,
        resume: vec![program.into(), "--resume".into(), "{id}".into()],
    }
}

fn report(resume: &str) -> subline_terminal_proto::Agent {
    subline_terminal_proto::Agent {
        transcript: None,
        resume: Some(resume.into()),
        cwd: None,
        at_ms: 0,
    }
}

#[test]
fn a_conversation_from_two_reboots_is_offered_once() {
    let mut all = Contents::default();
    for (daemon, id) in [("a", 1), ("b", 7)] {
        let mut now = seen(daemon, &[id], 0);
        now.here[0].agent = Some("claude".into());
        now.here[0].conversation = Some("c-1".into());
        all.update(now);
    }
    all.update(seen("c", &[], 9));
    assert_eq!(ids(&all.before), [7]);
}

#[test]
fn each_entry_says_what_it_runs_or_why_it_cannot() {
    let dir = tempfile::tempdir().unwrap();
    let mut old = entry("a", 1);
    old.root = dir.path().into();
    let agents = [agent("claude", "/bin/sh"), agent("codex", "/not/there")];
    let stores = Stores::at(dir.path());
    let plan = |e: &Entry| e.plan(&agents, &[], &stores).map(|p| p.note);
    assert_eq!(plan(&old).unwrap(), "a shell");
    old.agent = Some("claude".into());
    assert_eq!(plan(&old).unwrap(), "/bin/sh (a new conversation)");
    old.conversation = Some("c-1".into());
    assert_eq!(plan(&old).unwrap(), "/bin/sh --resume c-1");
    let set = |o: &mut Options| {
        o.set("model", Some(vec!["m".into()]))?;
        o.set("permissions", Some(vec!["plan".into()]))
    };
    let place = File::Everywhere;
    stores
        .change_agent(&old.project, place, "claude", set)
        .unwrap();
    let kept = "/bin/sh --resume c-1 --permission-mode=plan";
    assert_eq!(plan(&old).unwrap(), kept, "the conversation has its model");
    let never = |o: &mut Options| o.set("permissions", Some(vec!["skip".into()]));
    stores
        .change_agent(&old.project, place, "claude", never)
        .unwrap();
    assert!(plan(&old).unwrap().starts_with("NEVER ASKS PERMISSION · "));
    let mut running = session_row(5, None, dir.path());
    running.agent_program = Some("claude".into());
    running.agents = vec![report("claude --resume c-1")];
    let twice = old.plan(&agents, &[running], &stores).unwrap_err();
    assert!(twice.contains("open already"));
    old.agent = Some("codex".into());
    assert!(plan(&old).unwrap_err().contains("not installed"));
    old.dir = Some("/gone/away".into());
    assert!(plan(&old).unwrap_err().contains("Folder is gone"));
}

#[test]
fn a_session_is_noted_with_its_conversation_only_while_the_agent_runs() {
    let root = tempfile::tempdir().unwrap();
    let app = App::new(vec![root.path().into()]).unwrap();
    let tree = &app.current().tree;
    let mut session = session_row(3, None, root.path());
    session.agents = vec![report("claude --resume c-9")];
    let note = |s: &Session| {
        let e = Entry::of(s, tree, "a", 1);
        (e.agent, e.conversation)
    };
    assert_eq!(note(&session), (None, None));
    session.agent_program = Some("Agent".into());
    assert_eq!(note(&session), (Some("claude".into()), Some("c-9".into())));
}

#[test]
fn the_page_starts_nothing_and_leaves_out_what_cannot_open() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let here = app.current().tree.root.clone();
    draw(&mut app, 80, 24);
    key(&mut app, Key::Char('B'));
    assert!(!app.overlay.is_open());
    let entries: Vec<_> = [1, 2, 3]
        .map(|id| Entry {
            root: here.clone(),
            ..entry("a", id)
        })
        .into();
    app.before.entries = entries.clone();
    rendered_point(&mut app, "3 sessions from before", 80, 24);
    key(&mut app, Key::Char('B'));
    assert!(app.overlay.is::<Dialog>());
    let mut dialog = Dialog::with(here, entries);
    dialog.planned(vec![
        Ok("a shell".into()),
        Err("Folder is gone: /x".into()),
        Ok("claude --resume c".into()),
    ]);
    app.overlay.open(dialog);
    for (width, height) in [(44, 10), (80, 24)] {
        rendered_point(&mut app, "Open 2", width, height);
        rendered_point(&mut app, "Folder is", width, height);
        for action in [
            Action::Submit,
            Action::Cancel,
            Action::Before(BeforeAction::Dismiss),
            Action::Before(BeforeAction::Screen),
        ] {
            assert!(
                visible(&app, app.layout.screen, action),
                "{action:?} {width}"
            );
        }
    }
    click(&mut app, Action::Choice(0));
    rendered_point(&mut app, "Open 1", 80, 24);
    click(&mut app, Action::Choice(1));
    rendered_point(&mut app, "Open 1", 80, 24);
    assert!(app.reopening.is_none());
    key(&mut app, Key::Esc);
    assert_eq!(app.before.entries.len(), 3);
}

#[test]
fn opened_sessions_return_to_their_splits() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let here = app.current().tree.root.clone();
    let row = |id: u64, identity: &str| {
        let mut row = session_row(id, None, &here);
        row.identity = Some(identity.into());
        row
    };
    app.update(Ok(vec![row(1, "a-1"), row(2, "a-2")]));
    draw(&mut app, 100, 24);
    let w = app.current_mut();
    w.open(Page::Terminal(1));
    w.open(Page::Terminal(2));
    app.act(Action::Tabs(crate::app::TabAction::Split(
        crate::dock::Edge::Right,
    )))
    .unwrap();
    draw(&mut app, 100, 24);
    let place = Place::of(app.current());
    let panes = app.layout.geometry.panes.len();
    assert_eq!(panes, 2);
    let saved = serde_json::to_string(&place).unwrap();

    let mut app = App::new(vec![root.path().into()]).unwrap();
    let spots = [Spot {
        daemon: "a".into(),
        root: here.clone(),
        place: serde_json::from_str(&saved).unwrap(),
    }];
    app.update(Ok(vec![row(8, "b-8"), row(9, "b-9")]));
    app.arrange(&here, &spots, &[(entry("a", 2), 8), (entry("a", 1), 9)]);
    draw(&mut app, 100, 24);
    assert_eq!(app.layout.geometry.panes.len(), 2);
    let pages: Vec<_> = app.current().tabs.iter().map(|t| t.page.clone()).collect();
    assert_eq!(pages, [Page::Terminal(9), Page::Terminal(8)]);
}

#[test]
fn a_missing_daemon_offers_what_was_noted_and_turning_screens_off_deletes_them() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    change(&state, |all| all.update(seen("a", &[1], 0))).unwrap();
    screens(&state, |all| all.push((entry("a", 1).key, "old".into()))).unwrap();
    let job = |screens| job::NoteJob::for_test(state.clone(), vec![entry("", 1)], screens);
    let before = job(true).note().unwrap();
    assert_eq!(ids(&before.entries), [1]);
    let file = state.join("before/last-screens.json");
    assert!(file.exists());
    job(false).note().unwrap();
    assert!(!file.exists());
}

#[test]
fn a_window_notes_the_places_of_its_tabs_only_when_they_change() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let here = app.current().tree.root.clone();
    let mut row = session_row(1, None, &here);
    row.identity = Some("a-1".into());
    app.update(Ok(vec![row]));
    let noted = |app: &App| job::NoteJob::of(app, "/state".into()).places();
    assert_eq!(noted(&app), 0);
    app.current_mut().open(Page::Terminal(1));
    assert_eq!(noted(&app), 1);
    let place = Place::of(app.current());
    app.before.noted.insert(here, place);
    assert_eq!(noted(&app), 0);
    // Closing the last tab is a change.
    app.current_mut().close_at(0);
    assert_eq!(noted(&app), 1);
}

#[test]
fn places_wait_while_a_shutdown_is_possible() {
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    app.current_mut().open(Page::Terminal(1));
    let place = Place::of(app.current());
    let mut all = Contents::default();
    all.update(seen("a", &[1, 2], 0));
    let with_place = |ids: &[u64], now| Seen {
        places: vec![("/p".into(), place.clone())],
        ..seen("a", ids, now)
    };
    all.update(with_place(&[1], 10));
    assert!(all.spots.is_empty());
    all.update(with_place(&[1], 50));
    assert_eq!(all.spots.len(), 1);
    // They go with the last session.
    all.update(seen("a", &[], 60));
    all.update(seen("a", &[], 100));
    assert!(all.spots.is_empty());
}

#[test]
fn a_second_reboot_offers_the_conversation_the_agent_has_not_reported_yet() {
    let mut old = entry("a", 1);
    old.agent = Some("claude".into());
    old.conversation = Some("c-1".into());
    let mut all = Contents::default();
    all.update(seen("b", &[], 0));
    all.reopened("b", &[(old, 5)]);
    let mut now = seen("b", &[5], 1);
    now.here[0].agent = Some("claude".into());
    all.update(now);
    assert_eq!(all.open[0].conversation.as_deref(), Some("c-1"));
    // Without the agent there is no conversation to continue.
    all.update(seen("b", &[5], 2));
    all.update(seen("c", &[], 3));
    assert_eq!(
        (ids(&all.before), &all.before[0].conversation),
        (vec![5], &None)
    );
}

#[test]
fn a_new_name_of_the_socket_keeps_what_is_known_of_running_sessions() {
    // Another window shows their worktree, so this one does not list them.
    let mut all = Contents::default();
    let root = tempfile::tempdir().unwrap();
    let app = App::new(vec![root.path().into()]).unwrap();
    all.update(Seen {
        places: vec![("/p".into(), Place::of(app.current()))],
        ..seen("a", &[1, 2], 0)
    });
    let alive = vec![(1, Some("a-1".into()))];
    all.update(Seen {
        alive: alive.clone(),
        ..seen("b", &[], 1)
    });
    assert_eq!((ids(&all.before), ids(&all.open)), (vec![2], vec![1]));
    assert_eq!(all.spots.iter().filter(|s| s.daemon == "b").count(), 1);
    all.update(seen("c", &[], 2));
    assert_eq!(ids(&all.before), [2, 1]);
}

#[test]
fn a_folder_that_is_not_utf8_does_not_stop_the_others_from_being_noted() {
    use std::os::unix::ffi::OsStrExt;
    let temp = tempfile::tempdir().unwrap();
    let odd = temp.path().join(std::ffi::OsStr::from_bytes(b"a\xff"));
    let plain = temp.path().join("plain");
    fs::create_dir(&odd).unwrap();
    fs::create_dir(&plain).unwrap();
    let mut app = App::new(vec![odd.clone(), plain.clone()]).unwrap();
    let mut rows = vec![session_row(1, None, &odd), session_row(2, None, &plain)];
    rows.iter_mut().for_each(|r| r.identity = Some("i".into()));
    app.update(Ok(rows));
    for w in &mut app.trees {
        w.open(Page::File(odd.join("x")));
    }
    let state = temp.path().join("state");
    let mut job = job::NoteJob::of(&app, state);
    job.drop_unsaved();
    let text = serde_json::to_string(&job.to_save()).unwrap();
    assert!(text.contains("plain"));
}

#[test]
fn a_conversation_that_was_just_resumed_does_not_start_twice() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path().join("state");
    let mut wanted = entry("", 0);
    wanted.agent = Some("claude".into());
    wanted.conversation = Some("c-1".into());
    let start = |rows: &[Session], alive: &[u64], id: u64| {
        let alive: Vec<_> = alive.iter().map(|&id| (id, None)).collect();
        let running = || Ok(Some(("a".to_owned(), alive.clone())));
        store::once_in(&state, &wanted, rows, running, || Ok(id)).unwrap()
    };
    assert_eq!(start(&[], &[], 5), Once::Started(5));
    // No window lists the session yet, and then it has not reported.
    assert_eq!(start(&[], &[5], 6), Once::Runs(5));
    let mut row = session_row(5, None, Path::new("/p"));
    row.agent_program = Some("claude".into());
    assert_eq!(start(&[row.clone()], &[5], 6), Once::Runs(5));
    // It went on to another conversation.
    row.agents = vec![report("claude --resume c-2")];
    assert_eq!(start(&[row], &[5], 6), Once::Started(6));
    // It ended.
    assert_eq!(start(&[], &[], 7), Once::Started(7));
    let failed = store::once_in(&state, &wanted, &[], || Ok(None), || Err("no".into()));
    assert_eq!(failed.unwrap_err(), "no");
}
