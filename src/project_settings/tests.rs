use super::*;
use crate::testing::agent_named;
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

#[test]
fn an_agents_options_come_from_the_nearest_file_that_has_them() {
    let (_temp, project, stores) = fixture();
    let set = |place, name: &'static str, value: &str| {
        let words = Some(vec![value.to_owned()]);
        stores.change_agent(&project, place, "claude", |o| o.set(name, words))
    };
    set(Place::Everywhere, "model", "a").unwrap();
    set(Place::Everywhere, "permissions", "skip").unwrap();
    set(Place::Everywhere, "env.A", "1").unwrap();
    set(Place::Shared, "model", "b").unwrap();
    set(Place::Shared, "effort", "low").unwrap();
    set(Place::Private, "effort", "high").unwrap();
    let settings = stores.load(&project);
    assert!(settings.problems.is_empty(), "{:?}", settings.problems);
    let options = settings.agent("claude");
    assert_eq!(
        options.summary(&agent_named("claude")),
        "NEVER ASKS PERMISSION · b · high · $A"
    );
    assert_eq!(
        settings.agent_source("claude", "model"),
        Some(Place::Shared)
    );
    assert_eq!(settings.agent_source("claude", "args"), None);
    assert!(settings.agent("codex").is_empty());
}

#[test]
fn an_agent_does_not_start_past_a_file_of_the_user_that_cannot_be_read() {
    let (_temp, project, stores) = fixture();
    let set = |o: &mut Options| o.set("permissions", Some(vec!["plan".into()]));
    stores
        .change_agent(&project, Place::Everywhere, "claude", set)
        .unwrap();
    assert_eq!(stores.load(&project).readable(), Ok(()));
    // The rest of the settings applies, and `plan` would be lost unseen.
    let file = stores.defaults().unwrap();
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("{text}model = \n")).unwrap();
    let error = stores.load(&project).readable().unwrap_err();
    assert!(error.contains("defaults.toml:"), "{error}");
    fs::write(&file, text).unwrap();
    share(&project, "x = = 1");
    assert_eq!(stores.load(&project).readable(), Ok(()), "not the user's");
}

#[test]
fn a_repository_never_sets_what_an_agent_may_do() {
    let (_temp, project, stores) = fixture();
    share(
        &project,
        "[agents.claude]\nmodel = \"m\"\npermissions = \"skip\"\nargs = [\"-x\"]\nenv = { A = \"1\" }\n",
    );
    let settings = stores.load(&project);
    let lines: Vec<_> = settings.problems.iter().map(|p| p.line).collect();
    assert_eq!(lines, [Some(3), Some(4), Some(5)]);
    let options = settings.agent("claude");
    assert_eq!(options.model.as_deref(), Some("m"));
    assert!(options.permissions.is_none() && options.args.is_none() && options.env.is_empty());
    for (name, value) in [("permissions", "skip"), ("args", "-x"), ("env.A", "1")] {
        let words = Some(vec![value.to_owned()]);
        let result = stores.change_agent(&project, Place::Shared, "codex", |o| o.set(name, words));
        assert!(
            result.unwrap_err().contains("only model and effort"),
            "{name}"
        );
    }
}

#[test]
fn a_change_of_an_agent_keeps_the_rest_of_the_file() {
    let (_temp, project, stores) = fixture();
    let before = "base = \"main\" # trunk\n\n[agents.claude] # mine\nmodel = \"a\" # quick\n\n[env]\nA = \"1\"\n";
    share(&project, before);
    let set = |agent: &str, name: &'static str, value: Option<&str>| {
        let words = value.map(|v| vec![v.to_owned()]);
        let change = stores.change_agent(&project, Place::Shared, agent, |o| o.set(name, words));
        change.unwrap();
        fs::read_to_string(project.join(SHARED)).unwrap()
    };
    let changed = before.replace("\"a\"", "\"b\"");
    assert_eq!(set("claude", "model", Some("b")), changed);
    let both = set("codex", "effort", Some("low"));
    assert!(both.contains("[agents.codex]\neffort = \"low\""), "{both}");
    assert!(!both.contains("[agents]"), "{both}");
    assert!(!set("codex", "effort", None).contains("codex"));
}

#[test]
fn an_instruction_of_the_repository_waits_and_never_names_an_agent() {
    let (_temp, project, stores) = fixture();
    share(
        &project,
        "[instructions.conflicts]\ntext = \"Ask me\"\nagent = \"claude\"\n[instructions.other]\ntext = \"x\"\n",
    );
    let settings = stores.load(&project);
    assert_eq!(settings.instruction("conflicts"), Default::default());
    let keys: Vec<_> = settings.problems.iter().map(|p| p.key.clone()).collect();
    assert!(
        !keys.is_empty() && keys.iter().all(Option::is_some),
        "{keys:?}"
    );
    let waiting = settings.unapproved("instructions.conflicts").unwrap();
    stores
        .approve(&project, "instructions.conflicts", &waiting)
        .unwrap();
    let now = stores.load(&project).instruction("conflicts");
    assert_eq!((now.agent, now.text.as_deref()), (None, Some("Ask me")));
    share(&project, "[instructions.conflicts]\ntext = \"Push it\"\n");
    let settings = stores.load(&project);
    assert_eq!(settings.instruction("conflicts").text, None, "asked again");
    // The user's own text wins, and other entries of the file stay.
    stores
        .change(&project, false, "base", text("main"))
        .unwrap();
    let own = |i: &mut crate::instructions::Instruction| i.text = Some("Mine\n\"quoted\"".into());
    stores
        .change_instruction(&project, Place::Private, "conflicts", own)
        .unwrap();
    let settings = stores.load(&project);
    let now = settings.instruction("conflicts").text;
    assert_eq!(now.as_deref(), Some("Mine\n\"quoted\""));
    assert_eq!(settings.base(), Some("main"));
}
