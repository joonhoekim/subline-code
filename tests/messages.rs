//! What agents say to the user, and what the user and a lead answer.
mod support;
use std::{fs, path::Path};
use subline_core::Store;
use support::*;

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

/// Settings of the terminal whose messages end up in the file `pushed`.
fn takes_messages(root: &Path) {
    let dir = root.join("config/subline-terminal");
    fs::create_dir_all(&dir).unwrap();
    let out = root.join("pushed");
    let command = format!(
        "[push]\ncommand = [\"sh\", \"-c\", 'printf \"%s|%s\\n\" \"$1\" \"$2\" >> {}', \"-\", \"{{title}}\", \"{{text}}\"]\n",
        out.display()
    );
    fs::write(dir.join("config.toml"), command).unwrap();
}

fn pushed(root: &Path) -> String {
    fs::read_to_string(root.join("pushed")).unwrap_or_default()
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_message_reaches_the_user_with_the_project_or_says_why_not() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let refused = cli(root, &["notify", "built"]);
    assert!(!refused.status.success());
    assert!(
        text(&refused.stderr).contains("push.command"),
        "{refused:?}"
    );
    takes_messages(root);
    assert_eq!(ok(root, &["notify", "built", "--title", "Release"]), "sent");
    let project = root.file_name().unwrap().to_str().unwrap();
    assert_eq!(pushed(root), format!("{project} · Release|built\n"));
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_worker_reaches_the_user_only_when_its_lead_lets_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    takes_messages(root);
    let slc = env!("CARGO_BIN_EXE_subline-code");
    // The last one lost the variables that say it is a worker.
    let script = format!(
        "\"$SUBLINE_CODE_BIN\" notify 'half done'; touch told
         until [ -e go ]; do sleep 0.05; done
         \"$SUBLINE_CODE_BIN\" notify 'all done' > said
         env -u SUBLINE_CODE_RUN -u SUBLINE_CODE_TOKEN -u SUBLINE_CODE_TASK -u SUBLINE_CODE_BIN \
             sh -c \"{slc} notify 'on my own'; {slc} ask 'on my own'\" 2> cut; touch cut-done"
    );
    ok(root, &["task", "new", "Paint the shed"]);
    ok(root, &["task", "start", "T1", "--", "sh", "-c", &script]);
    until(|| root.join("told").exists());
    let waited = ok(root, &["task", "watch", "--attention"]);
    assert!(waited.contains("notice  T1  R1  N1"), "{waited}");
    for _ in 0..2 {
        // Outside a session there is no lead that could have read it.
        assert!(ok(root, &["task", "inbox"]).contains("half done"));
    }
    assert_eq!(pushed(root), "");
    ok(root, &["task", "notify", "R1", "on"]);
    fs::write(root.join("go"), "").unwrap();
    until(|| root.join("cut-done").exists());
    assert!(pushed(root).ends_with(" · T1 Paint the shed|all done\n"));
    assert_eq!(pushed(root).lines().count(), 1);
    let cut = fs::read_to_string(root.join("cut")).unwrap();
    assert_eq!(cut.matches("belongs to a worker").count(), 2, "{cut}");
    assert_eq!(ok(root, &["ask", "list"]), "");
}

#[test]
#[ignore = "requires a matching subline-terminald on PATH"]
fn a_lead_sees_a_message_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let _daemon = daemon(root);
    let slc = env!("CARGO_BIN_EXE_subline-code");
    fs::write(
        root.join("lead.sh"),
        format!(
            "set -eu\nt=$({slc} task new inside)
             {slc} task start $t -- sh -c '\"$SUBLINE_CODE_BIN\" notify hello; touch told; until [ -e done ]; do sleep 0.05; done'
             until [ -e told ]; do sleep 0.05; done
             {slc} task inbox > first; {slc} task inbox > second; touch read"
        ),
    )
    .unwrap();
    shell(root, "lead", &["sh", "lead.sh"]);
    until(|| root.join("read").exists());
    let read = |name| fs::read_to_string(root.join(name)).unwrap();
    assert!(read("first").contains("hello"), "{}", read("first"));
    assert!(!read("second").contains("hello"), "{}", read("second"));
    let db = Store::open(&root.join("state")).unwrap();
    assert!(!db.may_notify(1).unwrap());
    fs::write(root.join("done"), "").unwrap();
}

#[test]
fn a_question_waits_in_its_file_until_it_is_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ask = ["ask", "Which tab?", "--option", "Left", "--option", "Right"];
    let later = [&ask[..], &["--recommend", "2", "--later", "--request", "k"]].concat();
    assert!(ok(root, &later).starts_with("D1  asked"));
    assert!(ok(root, &later).starts_with("D1  asked"));
    let list: serde_json::Value =
        serde_json::from_str(&ok(root, &["ask", "list", "--json"])).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["recommended"], 2);
    let wait = ok(root, &["ask", "wait", "D1", "--timeout", "0"]);
    assert!(wait.contains("no answer yet"), "{wait}");
    let mut long = isolated(root, env!("CARGO_BIN_EXE_subline-code"));
    let long = long.args(["ask", "wait", "D1", "--timeout", &u64::MAX.to_string()]);
    let long = long.stdout(std::process::Stdio::piped()).spawn().unwrap();
    until(|| {
        let file = fs::read_to_string(root.join("state/questions.json")).unwrap();
        file.contains("\"waiter\":\"")
    });
    ok(root, &["ask", "withdraw", "D1"]);
    let long = long.wait_with_output().unwrap();
    assert_eq!(text(&long.stdout), "D1  withdrawn\n");
    assert_eq!(ok(root, &["ask", "wait", "1"]), "D1  withdrawn");
    assert_eq!(ok(root, &["ask", "list"]), "");
    fs::write(root.join("state/questions.json"), "{").unwrap();
    let damaged = cli(root, &["ask", "q", "--later"]);
    assert!(text(&damaged.stderr).contains("questions.json is damaged"));
    fs::remove_file(root.join("state/questions.json")).unwrap();
    for wrong in [
        &["ask", "q", "--recommend", "1"][..],
        &["ask", "wait", "D9"],
        &["ask", "a", "b"],
    ] {
        assert!(!cli(root, wrong).status.success(), "{wrong:?}");
    }
}
