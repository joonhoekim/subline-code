use super::{dialog::*, *};
use crate::{app::QuickAction, testing::*};

fn quick(name: &str, text: &str, run: Run) -> Quick {
    Quick {
        name: name.into(),
        text: text.into(),
        run,
        project: None,
    }
}

fn values() -> Values {
    Values {
        worktree: "/w/it's here".into(),
        branch: Some("topic/$x".into()),
        file: None,
    }
}

#[test]
fn placeholders_become_single_words_and_shell_variables_stay() {
    let text = expand(
        "cd {worktree} && echo ${branch} {branch} {other} {",
        &values(),
        true,
    );
    assert_eq!(
        text.unwrap(),
        r"cd '/w/it'\''s here' && echo ${branch} 'topic/$x' {other} {"
    );
    assert_eq!(
        expand("Review {branch}", &values(), false).unwrap(),
        "Review topic/$x"
    );
    assert!(
        expand("{file}", &values(), true)
            .unwrap_err()
            .contains("Open a file")
    );
    let folder = Values::default();
    assert!(expand("{branch}", &folder, true).is_err());
    let odd = Values {
        worktree: "/a\nrm".into(),
        ..values()
    };
    assert!(expand("{worktree}", &odd, true).is_err());
}

#[test]
fn an_approval_covers_one_text_in_one_project() {
    let state = tempfile::tempdir().unwrap();
    let project = Path::new("/p");
    let test = quick("Test", "cargo test", Run::Tab);
    approve_in(&state.path().join("s"), project, &test).unwrap();
    let all = approvals(&state.path().join("s")).unwrap();
    let approved = |quick: Quick, project: &str| {
        let texts = all.get(project).cloned().unwrap_or_default();
        combine(vec![], vec![quick], Path::new(project), &texts)[0]
            .source
            .clone()
    };
    let yes = Source::Repository { approved: true };
    let no = Source::Repository { approved: false };
    assert_eq!(approved(test.clone(), "/p"), yes);
    assert_eq!(
        approved(quick("Other name", "cargo test", Run::Tab), "/p"),
        yes
    );
    assert_eq!(approved(test.clone(), "/q"), no);
    assert_eq!(approved(quick("Test", "cargo test; x", Run::Tab), "/p"), no);
    assert_eq!(approved(quick("Test", "cargo test", Run::Send), "/p"), no);
}

#[test]
fn a_command_of_another_project_is_not_offered() {
    let mut other = quick("a", "a", Run::Tab);
    other.project = Some("/other".into());
    let mut here = quick("b", "b", Run::Tab);
    here.project = Some("/here".into());
    let list = combine(
        vec![other, here, quick("c", "c", Run::Tab)],
        vec![],
        Path::new("/here"),
        &[],
    );
    let names: Vec<_> = list.iter().map(|e| e.quick.name.as_str()).collect();
    assert_eq!(names, ["b", "c"]);
}

fn window(root: &Path, entries: Vec<Entry>) -> App {
    let mut app = App::new(vec![root.into()]).unwrap();
    let place = Place {
        root: root.into(),
        project: root.into(),
        values: values(),
        session: None,
    };
    let listing = Listing {
        entries,
        problem: None,
    };
    app.overlay.open(Dialog::with(place, listing));
    app
}

#[test]
fn an_unapproved_text_is_shown_whole_before_it_can_run() {
    let root = tempfile::tempdir().unwrap();
    let long: String = (0..60).map(|i| format!("step {i}\n")).collect();
    let mut app = window(
        root.path(),
        vec![Entry {
            quick: quick("Setup", &long, Run::Tab),
            source: Source::Repository { approved: false },
        }],
    );
    draw(&mut app, 60, 14);
    key(&mut app, Key::Enter);
    assert!(app.overlay.is::<Approval>() && app.starting.is_none());
    rendered_point(&mut app, "step 0", 60, 14);
    rendered_point(&mut app, "more lines", 60, 14);
    for _ in 0..10 {
        key(&mut app, Key::PageDown);
        draw(&mut app, 60, 14);
    }
    rendered_point(&mut app, "step 59", 60, 14);
    key(&mut app, Key::Esc);
    assert!(app.overlay.is::<Dialog>() && app.starting.is_none());
}

#[test]
fn a_text_for_a_session_needs_one() {
    let root = tempfile::tempdir().unwrap();
    let entry = Entry {
        quick: quick("Review", "Review it", Run::Send),
        source: Source::User,
    };
    let mut app = window(root.path(), vec![entry]);
    draw(&mut app, 100, 24);
    key(&mut app, Key::Enter);
    assert!(app.overlay.is::<Dialog>() && app.sending.is_none());
    rendered_point(&mut app, "Open a session's tab first", 100, 24);
}

#[test]
fn every_button_of_both_dialogs_is_on_screen_at_each_size() {
    let root = tempfile::tempdir().unwrap();
    for (width, height) in [(44, 10), (80, 24)] {
        let entry = Entry {
            quick: quick("한글 이름", "echo hi", Run::Tab),
            source: Source::User,
        };
        let mut app = window(root.path(), vec![entry]);
        draw(&mut app, width, height);
        let on_screen = |app: &App, action| {
            assert!(
                visible(app, app.layout.screen, action),
                "{action:?} at {width}x{height}"
            );
        };
        for action in [
            QuickAction::New,
            QuickAction::Edit,
            QuickAction::Delete,
            QuickAction::Up,
            QuickAction::Down,
        ] {
            on_screen(&app, Action::Quick(action));
        }
        on_screen(&app, Action::Choice(0));
        app.handle(Event::Key(KeyEvent::new(
            Key::Char('e'),
            KeyModifiers::CONTROL,
        )))
        .unwrap();
        draw(&mut app, width, height);
        for run in Run::ALL {
            on_screen(&app, Action::Quick(QuickAction::Runs(run)));
        }
        on_screen(&app, Action::Quick(QuickAction::Here(true)));
        on_screen(&app, Action::Quick(QuickAction::Field(true)));
        on_screen(&app, Action::Submit);
    }
}

#[test]
fn a_wrapped_text_keeps_every_character() {
    let text = "ab한글cd\n\tx";
    assert_eq!(wrap(text, 4), ["ab한", "글cd", "    ", "x"]);
}

#[test]
fn a_placeholder_the_shell_would_look_into_is_refused() {
    let values = Values {
        branch: Some("$(touch${IFS}x)".into()),
        ..values()
    };
    for text in [
        "echo \"{branch}\"",
        "echo '{branch}'",
        "echo \"$(cat {branch})\"",
        "echo `cat {branch}`",
        "echo $'it\\'s {branch}'",
        "echo \\{branch}",
        "cat <<E\n{branch}\nE",
        "ls # {branch}",
        "echo 'it\\'s {branch}'",
    ] {
        assert!(expand(text, &values, true).is_err(), "{text}");
        assert!(expand(text, &values, false).is_ok(), "{text}");
    }
    for text in [
        "echo {branch}",
        "echo \"a\" 'b' {branch}",
        "echo $(cat {branch})",
        "# don't\necho {branch}",
        "echo it\\'s a#b {branch}{worktree}",
        "tr / '\\\\' < {branch}",
    ] {
        let text = expand(text, &values, true).unwrap();
        assert!(text.contains("'$(touch${IFS}x)'"), "{text}");
    }
}

/// Without its agent the session is a shell, which would run what a branch
/// name holds.
#[test]
fn a_text_for_an_agent_never_reaches_the_shell_it_left() {
    let root = tempfile::tempdir().unwrap();
    let mut app = window(root.path(), vec![]);
    let mut row = session_row(4, None, root.path());
    row.agent_program = Some("claude".into());
    app.update(Ok(vec![row.clone()]));
    let place = Place {
        root: root.path().into(),
        project: root.path().into(),
        values: values(),
        session: app.reports.first().map(Into::into),
    };
    let review = quick("Review", "Review {branch}", Run::Send);
    row.agent_program = None;
    app.update(Ok(vec![row]));
    app.run_quick(&place, &review, "Review $(x)".into());
    assert!(app.sending.is_none());
    assert!(app.error.unwrap().contains("changed"));
}
