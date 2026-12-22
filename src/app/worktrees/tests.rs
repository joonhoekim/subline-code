use crate::testing::*;

#[test]
fn switching_trees_restores_tabs_and_inspectors_by_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let main = base.join("atlas");
    let topic = base.join("topic");
    git(&base, &["init", "-b", "main", "atlas"]);
    fs::write(main.join("file"), "initial\n").unwrap();
    git(&main, &["add", "file"]);
    git(&main, &["commit", "--no-gpg-sign", "-m", "initial"]);
    git(&main, &["worktree", "add", "-b", "feature", "../topic"]);
    fs::write(main.join("file"), "main only\n").unwrap();
    fs::write(topic.join("file"), "topic only\n").unwrap();
    let mut app = App::new(vec![topic.clone(), main.clone()]).unwrap();
    assert_eq!(app.trees.len(), 2);
    assert_eq!(app.selected, 1);
    draw(&mut app, 120, 24);
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::View(ViewAction::Select(Panel::Changes)));
    click(&mut app, Action::View(ViewAction::Open(0)));
    assert_eq!(app.current().tabs.len(), 2);
    assert!(app.patch().iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert!(app.current().tabs.is_empty());
    assert_eq!(app.current().panel, Panel::Files);
    assert!(app.patch().is_empty());
    click(&mut app, Action::View(ViewAction::Open(0)));
    click(&mut app, Action::View(ViewAction::Select(Panel::Agents)));
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(1)));
    assert_eq!(app.current().panel, Panel::Changes);
    assert_eq!(app.current().active, Some(1));
    assert!(app.patch().iter().any(|s| s == "+topic only"));
    click(&mut app, Action::Tabs(TabAction::Select(0)));
    assert_eq!(
        app.current().files.path(),
        Some(topic.join("file").as_path())
    );
    click(&mut app, Action::Tabs(TabAction::Select(1)));
    click(&mut app, Action::Tabs(TabAction::CloseActive));
    assert_eq!(app.current().tabs.len(), 1);
    git(&main, &["worktree", "add", "-b", "extra", "../extra"]);
    key(&mut app, Key::Char('r'));
    assert_eq!(app.trees.len(), 3);
    assert_eq!(app.current().tree.root, topic);
    assert_eq!(app.current().tabs.len(), 1);
    click(&mut app, Action::Worktrees(WorktreeAction::Switch(0)));
    assert_eq!(app.current().panel, Panel::Agents);
    assert_eq!(
        app.current().files.path(),
        Some(main.join("file").as_path())
    );
    key(&mut app, Key::Char('3'));
    key(&mut app, Key::Enter);
    assert!(app.patch().iter().any(|s| s == "+main only"));
}
