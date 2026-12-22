use super::*;
use crate::changes::load::Set;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, os::unix::fs::PermissionsExt};

struct Folders {
    _dir: tempfile::TempDir,
    state: PathBuf,
    root: PathBuf,
}

fn place() -> Folders {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let (state, root) = (base.join("state"), base.join("root"));
    fs::create_dir(&root).unwrap();
    Folders {
        _dir: dir,
        state,
        root,
    }
}

fn add(p: &Folders, name: &OsStr, line: usize, count: usize) -> u64 {
    let text = source(&p.root, name.as_ref()).unwrap();
    let text: Vec<_> = text.iter().map(String::as_str).collect();
    let range = line - 1..line - 1 + count;
    let place = Place::new(name.into(), Side::New, line as u32, &text, range);
    let op = Op::Add(place, format!("about {line}"));
    apply(&p.state, &p.root, op).unwrap().1.unwrap()
}

#[test]
fn a_note_follows_its_code_and_is_kept_when_the_code_is_gone() {
    let p = place();
    // Also a name that is not UTF-8.
    let name = OsStr::from_bytes(b"a\xff.rs");
    let file = p.root.join(name);
    let write = |text: &str| fs::write(&file, text).unwrap();
    write("one\ntwo\n}\nthree\n\tfour\n}\n");
    let brace = add(&p, name, 6, 1);
    let two = add(&p, name, 4, 2);
    let now = |id| {
        let book = current(&p.state, &p.root).unwrap();
        let note = book.note(id).unwrap().clone();
        (note.line, note.outdated)
    };
    write("new\n}\none\ntwo\n}\nthree\n\tfour\n}\n");
    assert_eq!((now(brace), now(two)), ((8, false), (6, false)));
    write("new\n}\none\ntwo\n}\nthree\nother\n}\n");
    assert_eq!(now(two), (6, true));
    write("three\n\tfour\n");
    assert_eq!(now(two), (1, false), "it comes back with its code");
    fs::remove_file(&file).unwrap();
    assert_eq!(now(two), (1, true));
    assert_eq!(current(&p.state, &p.root).unwrap().notes.len(), 2);
}

#[test]
fn the_file_is_private_and_every_change_starts_from_what_is_saved() {
    let p = place();
    fs::write(p.root.join("a"), "x\ny\n").unwrap();
    let ids: Vec<_> = std::thread::scope(|scope| {
        let work = |line| {
            scope.spawn({
                let p = &p;
                move || add(p, "a".as_ref(), line, 1)
            })
        };
        let work: Vec<_> = [1, 2, 1, 2].map(work).into();
        work.into_iter().map(|w| w.join().unwrap()).collect()
    });
    let book = read(&p.state, &p.root).unwrap();
    assert_eq!(book.notes.len(), 4);
    assert!(ids.iter().all(|id| book.note(*id).is_some()));
    let file = folder(&p.state, &p.root).join(FILE.name);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let run = |op| apply(&p.state, &p.root, op);
    let as_sent = |line| (line, format!("about {}", book.note(line).unwrap().line));
    let mut both = vec![as_sent(1), as_sent(2)];
    let book = run(Op::Sent(both.clone(), "lead".into())).unwrap().0;
    assert_eq!(book.note(2).unwrap().state(), "sent to lead");
    // The agent has not seen the new text.
    let book = run(Op::Edit(2, "changed".into())).unwrap().0;
    assert_eq!(book.note(2).unwrap().sent, None);
    // Also when it was edited while the old text was on its way.
    both.remove(0);
    let book = run(Op::Sent(both, "lead".into())).unwrap().0;
    assert_eq!(book.note(2).unwrap().sent, None);
    assert!(
        run(Op::Edit(9, "x".into()))
            .unwrap_err()
            .contains("deleted")
    );
    assert!(run(Op::Edit(1, " \n".into())).is_err());
    let book = run(Op::Remove(vec![1, 2, 3])).unwrap().0;
    assert_eq!(book.notes.len(), 1);
    assert_eq!(add(&p, "a".as_ref(), 1, 1), 5, "an ID is not used again");
    let scope = Scope {
        dir: PathBuf::new(),
        set: Set::Staged,
    };
    let viewed = |hash| run(Op::Viewed(scope.clone(), "a".into(), hash)).unwrap().0;
    assert_eq!(viewed(Some(3)).viewed(&scope, "a".as_ref()), Some(3));
    assert_eq!(viewed(None).viewed.len(), 0);
    let scope = Scope {
        dir: OsStr::from_bytes(b"sub\xff").into(),
        set: Set::Changes,
    };
    run(Op::Viewed(scope.clone(), "a".into(), Some(4))).unwrap();
    let book = read(&p.state, &p.root).unwrap();
    assert_eq!(book.viewed(&scope, "a".as_ref()), Some(4));
    fs::write(&file, "{").unwrap();
    assert!(run(Op::Remove(vec![5])).is_err());
    assert_eq!(
        fs::read(&file).unwrap(),
        b"{",
        "a damaged file is left alone"
    );
}

#[test]
fn a_poll_reads_again_only_after_the_notes_or_their_files_changed() {
    let p = place();
    let seen = Seen::default();
    let (book, seen) = poll(&p.state, &p.root, &seen).unwrap().unwrap();
    assert!(book.notes.is_empty());
    assert!(poll(&p.state, &p.root, &seen).is_none());
    fs::write(p.root.join("a"), "let x;\n").unwrap();
    add(&p, "a".as_ref(), 1, 1);
    let (book, seen) = poll(&p.state, &p.root, &seen).unwrap().unwrap();
    assert_eq!(book.notes[0].line, 1);
    assert!(poll(&p.state, &p.root, &seen).is_none());
    fs::write(p.root.join("a"), "let y;\nlet x;\n").unwrap();
    let (book, _) = poll(&p.state, &p.root, &seen).unwrap().unwrap();
    assert_eq!(book.notes[0].line, 2);
}

#[test]
fn a_file_that_changes_while_it_is_read_is_read_again() {
    let p = place();
    let write = |text: &str| fs::write(p.root.join("a"), text).unwrap();
    write("let x;\n");
    add(&p, "a".as_ref(), 1, 1);
    let (_, seen) = look(&p.state, &p.root, || write("new\nlet x;\n")).unwrap();
    let (book, seen) = poll(&p.state, &p.root, &seen).unwrap().unwrap();
    assert_eq!(book.notes[0].line, 2);
    // Reading may itself write the new line down. That settles.
    let seen = match poll(&p.state, &p.root, &seen) {
        Some(next) => next.unwrap().1,
        None => seen,
    };
    assert!(poll(&p.state, &p.root, &seen).is_none());
}

#[test]
fn a_note_stays_with_its_code_when_a_copy_of_it_exists() {
    let p = place();
    let write = |text: &str| fs::write(p.root.join("a"), text).unwrap();
    let whole = "fn a() {\n    return None;\n}\n\nfn b() {\n    return None;\n}\n";
    write(whole);
    let id = add(&p, "a".as_ref(), 2, 1);
    let now = || {
        let note = current(&p.state, &p.root)
            .unwrap()
            .note(id)
            .unwrap()
            .clone();
        (note.line, note.outdated)
    };
    assert_eq!(now(), (2, false));
    write("fn a() {\n}\n\nfn b() {\n    return None;\n}\n");
    assert_eq!(now(), (2, true));
    write(&format!("use x;\n{whole}"));
    assert_eq!(now(), (3, false));
}
