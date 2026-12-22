use super::*;
use crate::{
    resources::Space,
    testing::{click, draw, key, rendered_point, screen},
};
use std::process::Command as Run;

fn app(root: &std::path::Path) -> App {
    let mut app = App::new(vec![root.into()]).unwrap();
    app.act(Action::Resources(ResourceAction::Show)).unwrap();
    app
}

fn program(process: Process, name: &str, cpu: f32, memory: u64) -> Program {
    Program {
        process,
        name: name.into(),
        cpu: Some(cpu),
        memory: Some(memory),
        whole: false,
    }
}

fn group(id: u64, name: &str, worker: bool, programs: Vec<Program>) -> Group {
    let owner = Owner::Session {
        id,
        name: name.into(),
        agent: (id == 1).then(|| "codex".into()),
        worker,
        own: name == "host",
    };
    Group { owner, programs }
}

fn show(app: &mut App, groups: Vec<Group>) {
    let sample = Sample {
        groups,
        memory: Some(Space {
            free: 8 << 30,
            total: 16 << 30,
        }),
        processors: 4,
    };
    SampleJob::apply(Ok(sample), app);
}

/// Processes that exist, for rows that only have to differ.
fn sleeps(count: usize) -> (Vec<std::process::Child>, Vec<Process>) {
    let sleep = || Run::new("sleep").arg("60").spawn().unwrap();
    let children: Vec<_> = (0..count).map(|_| sleep()).collect();
    let processes = children.iter().map(|c| Process::read(c.id()).unwrap());
    let processes = processes.collect();
    (children, processes)
}

fn finish(children: Vec<std::process::Child>) {
    for mut child in children {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[test]
fn a_program_is_ended_only_after_a_question_that_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let (children, p) = sleeps(4);
    let groups = |heavy: u64| {
        vec![
            group(
                1,
                "lead",
                false,
                vec![
                    program(p[0], "sh", 1.0, 10),
                    program(p[1], "node", 93.0, 3 << 30),
                ],
            ),
            group(2, "build", false, vec![program(p[2], "make", 2.0, heavy)]),
            group(
                3,
                "slc-worker-R98765",
                true,
                vec![program(p[3], "worker", 1.0, 5)],
            ),
        ]
    };
    show(&mut app, groups(1 << 20));
    for (width, height) in [(44, 10), (120, 24)] {
        let text = screen(&mut app, width, height).join("\n");
        assert!(text.contains("lead") && text.contains("3.0 GB"), "{text}");
    }
    let text = screen(&mut app, 120, 24).join("\n");
    assert!(
        text.contains("Task workers") && !text.contains("R98765"),
        "{text}"
    );
    assert_eq!(app.resources.selected, Some(Item::Session(1)));
    key(&mut app, Key::Enter);
    let rows = app.resource_rows();
    assert_eq!(rows[1].item, Item::Program(p[1]), "the heaviest first");
    key(&mut app, Key::Down);
    show(&mut app, groups(9 << 30));
    assert_eq!(app.resources.selected, Some(Item::Program(p[1])));
    assert_eq!(app.resources.list.index, 2, "build is above it now");
    key(&mut app, Key::Char('K'));
    let text = screen(&mut app, 120, 24).join("\n");
    let question = format!("End node ({})?", p[1].pid());
    assert!(
        text.contains(&question) && text.contains("in session lead"),
        "{text}"
    );
    key(&mut app, Key::Esc);
    assert!(p[1].alive() && !app.resources.ending());
    key(&mut app, Key::Char('K'));
    key(&mut app, Key::Enter);
    let end = Instant::now() + Duration::from_secs(60);
    while !app.poll_resources() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!p[1].alive() && p[0].alive() && p[2].alive());
    let text = screen(&mut app, 120, 24).join("\n");
    assert!(text.contains("Ended node"), "{text}");
    finish(children);
}

#[test]
fn what_cannot_be_ended_here_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path());
    let (children, p) = sleeps(4);
    let mut groups = vec![
        group(1, "host", false, vec![program(p[0], "sh", 0.0, 10)]),
        group(
            3,
            "slc-worker-R98765",
            true,
            vec![program(p[1], "worker", 1.0, 5)],
        ),
    ];
    for (owner, process) in [(Owner::Daemon, p[2]), (Owner::Window, p[3])] {
        let programs = vec![program(process, "x", 0.0, 1)];
        groups.push(Group { owner, programs });
    }
    show(&mut app, groups);
    for (item, reason) in [
        (Item::Session(1), "This window runs in that session"),
        (Item::Workers, "slc task stop"),
        (Item::Daemon, "holds every session"),
        (Item::Window, "Quit it"),
    ] {
        app.resources.selected = Some(item);
        let refused = app.ask_to_end().unwrap_err();
        assert!(refused.contains(reason), "{refused}");
        assert!(!app.overlay.is_open());
    }
    app.resources.selected = None;
    assert!(app.ask_to_end().is_err());
    // The first program of a worker is its session, and a shell between the
    // session and this window would take the window along.
    let own = Process::read(std::process::id()).unwrap();
    let above = Process::read(own.parent().unwrap()).unwrap();
    let shells = vec![program(p[0], "sh", 0.0, 1), program(above, "sh", 0.0, 1)];
    let worker = vec![program(p[1], "worker", 1.0, 5)];
    show(
        &mut app,
        vec![group(1, "host", false, shells), group(3, "w", true, worker)],
    );
    for (process, reason) in [(p[1], "slc task stop"), (above, "This window runs in sh")] {
        app.resources.selected = Some(Item::Program(process));
        let refused = app.ask_to_end().unwrap_err();
        assert!(refused.contains(reason), "{refused}");
        assert!(!app.overlay.is_open());
    }
    finish(children);
}

#[test]
fn worktrees_are_measured_when_asked_and_only_the_page_is_sampled() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("node_modules")).unwrap();
    std::fs::write(dir.path().join("node_modules/a"), vec![1; 300_000]).unwrap();
    let mut app = app(dir.path());
    draw(&mut app, 120, 24);
    assert!(SampleJob::visible(&app).is_some());
    assert!(app.resources.walk.is_none() && app.resources.trees.is_empty());
    show(&mut app, vec![]);
    draw(&mut app, 120, 24);
    click(&mut app, Action::Resources(ResourceAction::Measure));
    let end = Instant::now() + Duration::from_secs(60);
    while app.resources.walk.is_some() {
        app.poll_resources();
        assert!(Instant::now() < end);
    }
    // The row is selected already, so a click unfolds it.
    draw(&mut app, 120, 24);
    click(&mut app, Action::Resources(ResourceAction::Row(0)));
    let text = screen(&mut app, 120, 24).join("\n");
    assert!(text.contains("Worktrees on disk"), "{text}");
    assert!(
        text.contains("built") && text.contains("node_modules"),
        "{text}"
    );
    // A build folder is shown, not chosen.
    key(&mut app, Key::Down);
    assert_eq!(app.resources.list.index, 0);
    key(&mut app, Key::Esc);
    draw(&mut app, 120, 24);
    assert!(SampleJob::visible(&app).is_none());
}

#[test]
fn a_shortage_marks_the_status_bar_until_it_is_dismissed() {
    use crate::resources::alert::{MemoryJob, Short};
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![dir.path().into()]).unwrap();
    let low = |free| {
        let space = Space {
            free,
            total: 100 << 30,
        };
        vec![(Kind::Memory, Short { space, place: None })]
    };
    assert!(!MemoryJob::apply(low(50 << 30), &mut app));
    assert!(MemoryJob::apply(low(1 << 30), &mut app));
    for (width, height) in [(44, 10), (80, 12), (120, 24)] {
        let bar = screen(&mut app, width, height).pop().unwrap();
        // The smallest bar has room for the sign alone.
        let mark = if width < 80 { "!" } else { "! Memory 1.0 GB" };
        assert!(bar.contains(mark), "{bar}");
        assert!(bar.contains("Quit") && bar.contains("Settings"), "{bar}");
    }
    let at = rendered_point(&mut app, "! Memory", 120, 24);
    assert_eq!(
        app.layout.hit(at.into()),
        Some(Action::Resources(ResourceAction::Show))
    );
    click(&mut app, Action::Resources(ResourceAction::Show));
    let text = screen(&mut app, 120, 24).join("\n");
    assert!(
        text.contains("Memory is short: 1.0 GB of 100 GB left"),
        "{text}"
    );
    click(
        &mut app,
        Action::Resources(ResourceAction::Dismiss(Kind::Memory)),
    );
    assert!(!screen(&mut app, 120, 24).join("\n").contains("! Memory"));
    assert!(!MemoryJob::apply(low(1 << 30), &mut app));
    assert!(MemoryJob::apply(low(1 << 28), &mut app));
}
