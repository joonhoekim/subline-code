use crate::testing::*;

#[test]
fn saved_items_search_review_follow_parent_and_return_to_the_worktree() {
    use saved::Choice;
    use subline_core::artifacts::{Library, New};
    for (width, height) in [(44, 10), (120, 24)] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let mut app = App::new(vec![path.clone()]).unwrap();
        let mut library = Library::open(&path.join(".history")).unwrap();
        let first = New {
            project: &path,
            worktree: &path,
            kind: "text",
            title: "First idea",
            note: "Request",
            session: None,
            revision: None,
            parent: None,
        };
        let request = library.save(first, b"Compare the options").unwrap();
        let answer = library
            .save(
                New {
                    parent: Some(request.id),
                    kind: "json",
                    title: "Decision",
                    note: "",
                    ..first
                },
                br#"{"size":2}"#,
            )
            .unwrap();
        let point = rendered_point(&mut app, "Saved", width, height);
        assert_eq!(app.layout.hit(point.into()), Some(Action::Saved));
        app.overlay
            .open(saved::Browser::new(library, &path).unwrap());
        key(&mut app, Key::Char('D'));
        let at = rendered_point(&mut app, "Decision", width, height);
        assert_eq!(
            app.layout.hit(at.into()),
            Some(Action::Browse(Choice::Row(0)))
        );
        click(&mut app, Action::Browse(Choice::Row(0)));
        assert_eq!(
            app.overlay
                .get::<crate::saved::Browser>()
                .unwrap()
                .detail
                .as_ref()
                .unwrap()
                .entry
                .id,
            answer.id
        );
        rendered_point(&mut app, "size", width, height);
        for _ in 0..4 {
            key(&mut app, Key::PageDown);
        }
        rendered_point(&mut app, "size", width, height);
        click(&mut app, Action::Browse(Choice::Parent));
        rendered_point(&mut app, "First idea", width, height);
        key(&mut app, Key::Esc);
        assert_eq!(
            app.overlay.get::<crate::saved::Browser>().unwrap().query,
            "D"
        );
        key(&mut app, Key::Enter);
        rendered_point(&mut app, "Decision", width, height);
        click(&mut app, Action::Browse(Choice::Close));
        assert!(!app.overlay.is::<crate::saved::Browser>());
        assert!(app.current().tabs.is_empty());
    }
}

#[test]
fn opening_saved_does_not_forward_input_to_an_attached_program() {
    use subline_core::artifacts::Library;
    let root = tempfile::tempdir().unwrap();
    let mut app = App::new(vec![root.path().into()]).unwrap();
    let store = Library::open(&root.path().join("saved")).unwrap();
    app.attached = true;
    app.overlay
        .open(saved::Browser::new(store, root.path()).unwrap());
    let paste = Event::Paste("design\n".to_owned());
    assert!(app.redraw_for_input(&paste));
    app.handle(paste).unwrap();
    assert_eq!(
        app.overlay.get::<crate::saved::Browser>().unwrap().query,
        "design"
    );
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::saved::Browser>() && app.attached);
    assert!(!app.redraw_for_input(&Event::Paste("text".into())));
    let browser = || {
        let store = Library::open(&root.path().join("saved")).unwrap();
        saved::Browser::new(store, root.path()).unwrap()
    };
    app.overlay.open(browser());
    app.interrupted = true;
    key(&mut app, Key::Esc);
    assert!(!app.overlay.is::<crate::saved::Browser>() && !app.interrupted);
    app.overlay.open(browser());
    app.replace_catalog(vec![], vec![]).unwrap();
    assert!(!app.overlay.is::<crate::saved::Browser>());
}
