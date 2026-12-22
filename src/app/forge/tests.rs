use super::*;
use crate::{
    background::Job,
    forge::issues::{IssueJob, IssueUpdate},
    testing::*,
};
use ratatui::{Terminal, backend::TestBackend};
use subline_forge::{Issue, Kind, Repo};

fn repo() -> Repo {
    Repo {
        kind: Kind::GitHub,
        host: "github.com".into(),
        path: "o/r".into(),
    }
}

fn project(root: &Path) -> App {
    git(root, &["init", "-q", "-b", "topic"]);
    git(
        root,
        &["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "a"],
    );
    App::new(vec![root.to_owned()]).unwrap()
}

fn issue(number: u64) -> Issue {
    Issue {
        number,
        title: format!("Crash {number}"),
        url: format!("https://github.com/o/r/issues/{number}"),
        open: true,
        author: "ann".into(),
        labels: vec!["bug".into()],
        assignees: vec![],
        updated: 0,
        body: (1..60).map(|i| format!("line {i}\n")).collect(),
        comments: vec![],
        more_comments: false,
    }
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let frame = terminal
        .draw(|f| app.layout = crate::ui::draw(f, app))
        .unwrap();
    let rows = frame.buffer.content.chunks(usize::from(width));
    let rows = rows.map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n");
    rows.collect()
}

#[test]
fn issues_are_chosen_with_keys_and_long_ones_scroll() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = project(temp.path());
    screen(&mut app, 120, 24);
    key(&mut app, Key::Char('I'));
    let text = screen(&mut app, 120, 24);
    assert!(text.contains("Asking the service"), "{text}");
    assert!(IssueJob::visible(&app).is_some());
    let project = app.current().tree.project.clone();
    let query = app.forge.issues.list(&project).query.clone();
    let answer = Ok((repo(), vec![issue(3), issue(2), issue(1)]));
    let update = IssueUpdate::List(project.clone(), Box::new(query), answer);
    assert!(IssueJob::apply(update, &mut app));
    assert!(IssueJob::visible(&app).is_none(), "an answer rests");
    let text = screen(&mut app, 44, 10);
    assert!(text.contains("#3") && text.contains("Crash 1"), "{text}");
    key(&mut app, Key::Down);
    key(&mut app, Key::Enter);
    assert_eq!(app.current().page(), Some(&Page::Issue(2)));
    let key_of = (project, 2);
    let update = IssueUpdate::One(key_of, Box::new(Ok((repo(), issue(2)))));
    assert!(IssueJob::apply(update, &mut app));
    let text = screen(&mut app, 80, 20);
    assert!(
        text.contains("line 1 ") && !text.contains("line 59"),
        "{text}"
    );
    for _ in 0..40 {
        app.scroll(3);
    }
    let text = screen(&mut app, 80, 20);
    assert!(text.contains("line 59"), "{text}");
}

#[test]
fn a_search_replaces_the_query() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = project(temp.path());
    screen(&mut app, 120, 24);
    key(&mut app, Key::Char('I'));
    screen(&mut app, 120, 24);
    key(&mut app, Key::Char('/'));
    app.handle(Event::Paste("crash label:bug is:closed".into()))
        .unwrap();
    key(&mut app, Key::Enter);
    let project = app.current().tree.project.clone();
    let query = &app.forge.issues.list(&project).query;
    assert_eq!(
        (query.words.as_str(), query.which),
        ("crash", Which::Closed)
    );
    assert_eq!(query.labels, ["bug"]);
}
