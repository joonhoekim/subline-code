//! What a worker's agent asks permission for, and who decides.
mod support;
use serde_json::Value;
use std::{fs, path::Path};
use subline_terminal_proto::{Choice, Decision, Question};
use support::*;

const WAIT: &str = "while [ ! -e done ]; do sleep 0.05; done";

fn approvals(root: &Path) -> Vec<Value> {
    serde_json::from_str(&ok(root, &["task", "approvals", "--json"])).unwrap()
}

fn refused(root: &Path, args: &[&str]) -> String {
    let output = cli(root, args);
    assert!(!output.status.success(), "{args:?} {output:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_lead_decides_for_its_worker_after_reading_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let task = ok(root, &["task", "new", "build it"]);
    let run = ok(root, &["task", "start", &task, "--", "sh", "-c", WAIT]);
    let name = format!("slc-worker-{run}");
    until(|| sessions(root).iter().any(|s| s.name == name));

    let mut once = hold(root, &name, |_| {});
    until(|| approvals(root).len() == 1);
    members(
        &approvals(root)[0],
        "id run session agent tool untrusted_input always questions since_ms until_ms",
    );
    // The JSON above counts as read, so ask with another one.
    ok(root, &["task", "deny", "P1", "use the target folder"]);
    let reason = Decision::Deny("use the target folder".into());
    assert_eq!(decided(&mut once), reason);
    assert!(refused(root, &["task", "approve", "P1"]).contains("is over"));

    let mut always = hold(root, &name, |_| {});
    until(|| ok(root, &["task", "inbox"]).contains("P2"));
    let unread = refused(root, &["task", "approve", "P2"]);
    assert!(unread.contains("read all of the request first"), "{unread}");
    let text = ok(root, &["task", "approvals"]);
    assert!(text.contains("  | in /work/one\n"), "{text}");
    assert!(text.contains("make clean\n") && text.contains("Always allow make"));
    assert!(
        text.contains("u{202e}") && !text.contains('\u{202e}'),
        "{text}"
    );
    assert!(refused(root, &["task", "approve", "P2", "--always", "2"]).contains("1 lasting"));
    ok(root, &["task", "approve", "P2", "--always", "1"]);
    assert_eq!(decided(&mut always), Decision::Always(0));

    let mut asks = hold(root, &name, |asked| {
        let option = |label: &str| Choice {
            label: label.into(),
            description: String::new(),
        };
        asked.questions = vec![Question {
            text: "Which?".into(),
            header: String::new(),
            options: vec![option("Left"), option("Right")],
            several: false,
            other: true,
        }];
    });
    until(|| ok(root, &["task", "approvals"]).contains("Which?"));
    assert!(refused(root, &["task", "approve", "P3"]).contains("--answer"));
    ok(root, &["task", "approve", "P3", "--answer", "Right"]);
    assert_eq!(
        decided(&mut asks),
        Decision::Choose(vec![vec!["Right".into()]])
    );

    // The hook went away, as when the user answered on the worker's screen.
    let gone = hold(root, &name, |_| {});
    until(|| approvals(root).len() == 1);
    drop(gone);
    until(|| approvals(root).is_empty());
    assert!(refused(root, &["task", "approve", "P4"]).contains("is over"));
    fs::write(root.join("done"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_worker_cannot_make_itself_the_lead_and_decide() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let slc = env!("CARGO_BIN_EXE_subline-code");
    let clear =
        "env -u SUBLINE_CODE_RUN -u SUBLINE_CODE_TOKEN -u SUBLINE_CODE_TASK -u SUBLINE_CODE_BIN";
    // What a lead of its own does, without the variables of a worker.
    let script = format!(
        "until [ -e go ]; do sleep 0.05; done
         {clear} {slc} task approvals > own 2>&1; {clear} {slc} task approve P1 >> own 2>&1
         {clear} {slc} task deny P1 no >> own 2>&1; touch tried; {WAIT}"
    );
    let task = ok(root, &["task", "new", "build it"]);
    let run = ok(root, &["task", "start", &task, "--", "sh", "-c", &script]);
    let name = format!("slc-worker-{run}");
    until(|| sessions(root).iter().any(|s| s.name == name));
    let mut held = hold(root, &name, |_| {});
    until(|| approvals(root).len() == 1);
    // As after wake on --take in the worker's own session.
    let info = session(root, &name);
    let mut db = subline_core::Store::open(&root.join("state")).unwrap();
    let place = db.place_of(1).unwrap().unwrap();
    assert_eq!(place.session, info.id.0);
    let lead = db.lead(&place).unwrap();
    db.set_lead(1, lead).unwrap();
    fs::write(root.join("go"), "").unwrap();
    until(|| root.join("tried").exists());
    let own = fs::read_to_string(root.join("own")).unwrap();
    assert_eq!(own.matches("belongs to a worker").count(), 2, "{own}");
    assert_eq!(session(root, &name).permissions.len(), 1);
    fs::write(root.join("done"), "").unwrap();
    // It ends without a decision.
    let end = subline_terminal_proto::read::<subline_terminal_proto::Notice>(&mut held);
    assert!(end.unwrap().is_some());
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_request_stays_the_same_through_a_hot_restart_of_the_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let task = ok(root, &["task", "new", "build it"]);
    let run = ok(root, &["task", "start", &task, "--", "sh", "-c", WAIT]);
    let name = format!("slc-worker-{run}");
    until(|| sessions(root).iter().any(|s| s.name == name));
    let first = hold(root, &name, |_| {});
    until(|| approvals(root).len() == 1);
    let number = session(root, &name).permissions[0];
    hot_restart(root);
    drop(first);
    let mut held = hold_again(root, &name, Some(number), |_| {});
    until(|| approvals(root).len() == 1);
    assert_eq!(approvals(root)[0]["id"], 1);
    ok(root, &["task", "approve", "P1"]);
    assert_eq!(decided(&mut held), Decision::Allow);
    fs::write(root.join("done"), "").unwrap();
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn nobody_but_the_lead_of_the_run_decides_and_the_user_can_keep_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let task = ok(root, &["task", "new", "build it"]);
    let run = ok(root, &["task", "start", &task, "--", "sh", "-c", WAIT]);
    let name = format!("slc-worker-{run}");
    until(|| sessions(root).iter().any(|s| s.name == name));
    let mut held = hold(root, &name, |_| {});
    until(|| approvals(root).len() == 1);

    // A lead in a session of its own, which did not start the run.
    let slc = env!("CARGO_BIN_EXE_subline-code");
    let script = format!(
        "{slc} task approvals > other 2>&1; {slc} task approve P1 >> other 2>&1; touch asked; {WAIT}"
    );
    shell(root, "other", &["sh", "-c", &script]);
    until(|| root.join("asked").exists());
    let other = fs::read_to_string(root.join("other")).unwrap();
    assert!(other.contains("No worker of this session"), "{other}");
    assert!(other.contains("belongs to another lead"), "{other}");

    let settings = root.join("config/subline-terminal/config.toml");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, "[agents]\nanswers = \"user\"\n").unwrap();
    assert!(refused(root, &["task", "approve", "P1"]).contains("the user answers"));
    fs::write(&settings, "").unwrap();
    ok(root, &["task", "approve", "P1"]);
    assert_eq!(decided(&mut held), Decision::Allow);
    fs::write(root.join("done"), "").unwrap();
}
