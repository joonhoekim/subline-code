//! Messages to the user when no window is open. The terminal's daemon sends
//! them with the command the user configured (`push.command`).
use crate::{projects, sessions, sessions::clean, tasks::short};
use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use subline_terminal_proto::{self as wire, Notice, Pushed, Request, Stream};

/// The daemon gives the command 20 seconds.
const PATIENCE: Duration = Duration::from_secs(25);
/// In characters. A phone shows less, and a service may refuse more.
pub const LIMIT: usize = 2000;

/// The project a folder belongs to, and its branch where that is not the main
/// checkout.
pub fn place(root: &Path) -> String {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    let trees = projects::direct(std::slice::from_ref(&root));
    let tree = trees
        .iter()
        .filter(|t| root.starts_with(&t.root))
        .max_by_key(|t| t.root.components().count());
    let name = |path: &Path| {
        let name = path.file_name().unwrap_or(path.as_os_str());
        clean(&name.to_string_lossy())
    };
    match tree {
        Some(tree) if tree.root != tree.project && !tree.branch.is_empty() => {
            format!("{} · {}", name(&tree.project), clean(&tree.branch))
        }
        Some(tree) => name(&tree.project),
        None => name(&root),
    }
}

/// The project, the task and what the sender calls it.
pub fn title(root: &Path, task: Option<(i64, &str)>, own: Option<&str>) -> String {
    let mut title = place(root);
    if let Some((id, goal)) = task {
        title += &format!(" · T{id} {}", short(goal, 60));
    }
    if let Some(own) = own.filter(|t| !t.trim().is_empty()) {
        title += &format!(" · {}", short(own, 80));
    }
    title
}

/// Lines stay lines. Nothing else of a control character reaches the service.
pub fn text(text: &str) -> Result<String> {
    let lines: Vec<_> = text.trim().lines().map(clean).collect();
    let text = lines.join("\n");
    if text.trim().is_empty() {
        bail!("nothing to send")
    }
    let length = text.chars().count();
    if length > LIMIT {
        bail!(
            "the message has {length} characters. Send up to {LIMIT}, and leave the rest in the conversation"
        )
    }
    Ok(text)
}

/// Send through the daemon at `daemon`, or this session's.
pub fn push(daemon: Option<PathBuf>, title: String, text: String) -> Result<Pushed> {
    let mut socket = match daemon {
        Some(path) => sessions::hello(Stream::connect(path)?),
        None => sessions::connect_for_creation(),
    }
    .context("the session daemon does not answer")?;
    socket.set_read_timeout(Some(PATIENCE))?;
    let from = wire::env::own_session();
    wire::write(&mut socket, &Request::Push { title, text, from })?;
    loop {
        match wire::read(&mut socket).context("no word whether the message was sent")? {
            Some(Notice::Pushed(how)) => return Ok(how),
            Some(Notice::Error(reason)) => bail!("{}", clean(&reason)),
            None => {
                bail!("the session daemon went away before it said whether it sent the message")
            }
            _ => {}
        }
    }
}

/// Say what became of a message, or fail with the way to fix it.
pub fn report(how: Pushed) -> Result<()> {
    match how {
        Pushed::Sent => println!("sent"),
        Pushed::Later => println!("waiting, it goes out with others within a minute"),
        Pushed::Failed(why) => bail!(
            "not sent: {}. The user sets up push.command in the settings of subline-terminal and checks it with subline-terminal push --test",
            clean(&why)
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_names_its_project_and_task_and_keeps_only_text() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("shop");
        std::fs::create_dir(&root).unwrap();
        crate::testing::git(&root, &["init", "-q", "-b", "main"]);
        crate::testing::git(&root, &["commit", "-q", "--allow-empty", "-m", "x"]);
        let side = temp.path().join("side");
        let path = side.to_str().unwrap();
        crate::testing::git(&root, &["worktree", "add", "-q", "-b", "fix/cart", path]);
        assert_eq!(title(&root, None, None), "shop");
        assert_eq!(title(&side, None, Some(" ")), "shop · fix/cart");
        assert_eq!(
            title(&side, Some((3, "Keep\nfocus")), Some("done")),
            "shop · fix/cart · T3 Keep focus · done"
        );
        assert_eq!(text(" a\x1b[2J\u{202e}\nb\r\n").unwrap(), "a[2J\nb");
        assert!(text(" \x1b\n").is_err());
        assert!(text(&"한".repeat(LIMIT)).is_ok());
        assert!(text(&"한".repeat(LIMIT + 1)).is_err());
    }
}
