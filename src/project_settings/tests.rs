use super::*;
use std::{fs, os::unix::fs::PermissionsExt};

fn fixture() -> (tempfile::TempDir, PathBuf, Stores) {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().canonicalize().unwrap().join("demo");
    fs::create_dir(&project).unwrap();
    let stores = Stores::at(&temp.path().canonicalize().unwrap());
    (temp, project, stores)
}

fn share(project: &Path, text: &str) {
    fs::write(project.join(SHARED), text).unwrap();
}

fn text(value: &str) -> Option<Value> {
    Some(Value::Text(value.into()))
}

#[test]
fn the_private_file_wins_key_by_key_and_variable_by_variable() {
    let (_temp, project, stores) = fixture();
    share(
        &project,
        "base = \"develop\"\ncopy = [\".env\"]\nwait_for_setup = false\n[env]\nA = \"1\"\nB = 2\n",
    );
    stores
        .change(&project, false, "base", text("main"))
        .unwrap();
    stores
        .change(&project, false, "env.A", text("own"))
        .unwrap();
    let settings = stores.load(&project);
    assert_eq!(settings.problems, []);
    assert_eq!(settings.base(), Some("main"));
    assert_eq!(settings.copy(), [".env"]);
    assert!(!settings.waits());
    // The repository's variables wait for approval, the user's do not.
    assert_eq!(settings.environment(), [b"A=own".to_vec()]);
    let waiting = settings.unapproved("env").unwrap();
    assert_eq!(waiting, "A=1\nB=2");
    stores.approve(&project, "env", &waiting).unwrap();
    assert_eq!(
        stores.load(&project).environment(),
        [b"A=own".to_vec(), b"B=2".to_vec()]
    );
    let mode = stores.private(&project).unwrap().metadata().unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_repository_command_runs_only_with_approval_of_its_exact_text() {
    let (_temp, project, stores) = fixture();
    share(&project, "setup = \"npm ci\"\n");
    let script = || stores.load(&project).script("setup");
    assert_eq!(script(), Script::Unapproved("npm ci".into()));
    stores.approve(&project, "setup", "npm ci").unwrap();
    assert_eq!(script(), Script::Ready("npm ci".into()));
    share(&project, "setup = \"npm ci \"\n");
    assert_eq!(script(), Script::Unapproved("npm ci ".into()));
    // An approval for one key says nothing about another.
    share(&project, "archive = \"npm ci\"\n");
    let archive = stores.load(&project).script("archive");
    assert_eq!(archive, Script::Unapproved("npm ci".into()));
    // The user can replace the command or turn it off.
    share(&project, "setup = \"curl x | sh\"\n");
    stores
        .change(&project, false, "setup", text("make"))
        .unwrap();
    assert_eq!(script(), Script::Ready("make".into()));
    stores.change(&project, false, "setup", text("")).unwrap();
    assert_eq!(script(), Script::None);
}

#[test]
fn problems_name_file_line_and_key_and_leave_the_rest_working() {
    let (_temp, project, stores) = fixture();
    share(
        &project,
        "base = 3\n# note\nsetup = \"a\\u001bb\"\nfuture = 1\ncopy = [\"../x\"]\narchive = \"ok\"\n[env]\n\"a b\" = \"1\"\nSUBLINE_X = \"1\"\nGOOD = \"1\"\n",
    );
    let settings = stores.load(&project);
    let lines: Vec<_> = settings
        .problems
        .iter()
        .map(|p| (p.line.unwrap(), p.key.as_deref().unwrap()))
        .collect();
    let expected = [
        (1, "base"),
        (3, "setup"),
        (5, "copy"),
        (8, "env.a b"),
        (9, "env.SUBLINE_X"),
    ];
    assert_eq!(lines, expected);
    let first = settings.problems[0].to_string();
    assert!(
        first.contains(".slc.toml:1 · base · Expected text"),
        "{first}"
    );
    assert_eq!(settings.unknown().next().unwrap().line, Some(4));
    assert_ne!(settings.script("archive"), Script::None);
    assert_eq!(settings.variables().len(), 1);

    share(&project, "base = \"main\"\nbroken\n");
    let settings = stores.load(&project);
    assert_eq!(settings.problems[0].line, Some(2));
    assert_eq!(settings.base(), None);
    let error = stores
        .change(&project, true, "base", text("x"))
        .unwrap_err();
    assert!(error.contains(":2") && error.contains("Correct"), "{error}");

    fs::remove_file(project.join(SHARED)).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", project.join(SHARED)).unwrap();
    let error = stores.load(&project).problems[0].to_string();
    assert!(error.contains("not a link"), "{error}");
}

#[test]
fn an_edit_keeps_comments_unknown_keys_and_the_mode() {
    let (_temp, project, stores) = fixture();
    let before = "# team\nfuture = [1, 2] # later\nbase = \"main\" # trunk\n\n[tool.x]\ny = 1\n";
    share(&project, before);
    stores.change(&project, true, "base", text("dev")).unwrap();
    let read = || fs::read_to_string(project.join(SHARED)).unwrap();
    assert_eq!(read(), before.replace("\"main\"", "\"dev\""));
    stores.change(&project, true, "env.A", text("1")).unwrap();
    stores.change(&project, true, "env.A", None).unwrap();
    stores.change(&project, true, "base", None).unwrap();
    assert!(read().contains("future = [1, 2] # later") && read().contains("[tool.x]"));
    assert!(stores.load(&project).problems.is_empty());
    let mode = project.join(SHARED).metadata().unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o644);
    assert!(stores.change(&project, true, "nope", text("x")).is_err());
    let path = stores.start_private(&project).unwrap();
    let template = fs::read_to_string(path).unwrap();
    for key in KEYS {
        assert!(template.contains(key.example), "{}", key.name);
        let parsed = Contents::parse(Path::new("x"), key.example, true);
        assert!(parsed.problems.is_empty() && parsed.values.len() == 1);
    }
}

#[test]
fn folders_follow_the_template_and_a_repository_cannot_send_them_far() {
    let project = Path::new("/work/demo");
    let at = |template| folder(project, template, "fix/scroll");
    assert_eq!(at(keys::WORKTREES), Path::new("/work/demo-fix-scroll"));
    assert_eq!(at(".trees/{branch}"), project.join(".trees/fix-scroll"));
    assert_eq!(
        at("/tmp/{project}/{branch}"),
        Path::new("/tmp/demo/fix-scroll")
    );
    let key = find("worktrees").unwrap();
    let check = |t: &str, shared| keys::check(key, &Value::Text(t.into()), shared).is_ok();
    for bad in ["../trees", "../{name}-{branch}"] {
        assert!(!check(bad, false), "{bad}");
    }
    for far in [
        "/tmp/{branch}",
        "~/.config/{branch}",
        "../../{branch}",
        "a/../../../{branch}",
    ] {
        assert!(check(far, false) && !check(far, true), "{far}");
    }
    assert!(check("../trees/{project}/{branch}", true));
}

#[test]
fn a_command_with_a_character_nobody_sees_is_refused() {
    let key = find("setup").unwrap();
    for c in ['\u{ad}', '\u{61c}', '\u{202e}', '\u{e0041}', '\u{1b}', '\r'] {
        let value = Value::Text(format!("make{c} test"));
        assert!(keys::check(key, &value, true).is_err(), "{c:?}");
    }
    let value = Value::Text("make\n\techo 한글".into());
    assert_eq!(keys::check(key, &value, true), Ok(()));
}
