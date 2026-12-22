//! What to do about a failure of Git whose own words do not help here.
use crate::changes::repo;
use std::path::Path;

/// The first line that says what went wrong, without the advice below it.
fn reason(output: &[String]) -> Option<String> {
    let starts = ["fatal: ", "error: ", "! ", "CONFLICT "];
    let line = starts.iter().find_map(|start| {
        let line = output.iter().find(|l| l.trim_start().starts_with(start))?;
        Some(line.trim().trim_start_matches(start))
    });
    line.map(Into::into)
}

pub fn explain(root: &Path, output: &[String]) -> Option<String> {
    let find = |words: &[&str]| {
        let mut lines = output.iter();
        lines.find(|l| words.iter().any(|w| l.contains(w)))
    };
    let text = if let Some(line) = find(&["Permission denied (", "Too many authentication"]) {
        let host = line.split(": ").next().unwrap_or_default().trim();
        format!(
            "ssh could not sign in to {host}. No passphrase can be typed here. If the key has one, run ssh-add in a shell, then try again."
        )
    } else if find(&["REMOTE HOST IDENTIFICATION HAS CHANGED"]).is_some() {
        "The host key of the remote is not the one ssh knows. Find out why before you go on. Nothing was sent.".into()
    } else if find(&[
        "Host key verification failed",
        "No ECDSA host key",
        "host key is known",
    ])
    .is_some()
    {
        "ssh does not know the host key of the remote. Connect once with ssh in a shell and check the key, then try again.".into()
    } else if find(&[
        "could not read Username",
        "could not read Password",
        "Authentication failed",
        "terminal prompts disabled",
    ])
    .is_some()
    {
        "The remote wants a sign-in, and none can be typed here. Set up a credential helper in a shell, for example gh auth setup-git.".into()
    } else if let Some(line) = find(&[
        "Could not resolve host",
        "Connection timed out",
        "Connection refused",
        "Network is unreachable",
        "Couldn't connect to server",
        "Failed to connect",
        "Operation timed out",
    ]) {
        let line = line
            .trim_start_matches("fatal: ")
            .trim_start_matches("ssh: ");
        format!("The remote cannot be reached. {line}")
    } else if find(&["(stale info)", "(remote ref updated since checkout)"]).is_some() {
        "The remote branch is not at the commit that was shown any more. Nothing was replaced. Fetch and look at its commits again.".into()
    } else if find(&["(fetch first)", "(non-fast-forward)"]).is_some() {
        "The remote branch has commits that are not here. Nothing was pushed. Fetch to see them."
            .into()
    } else if let Some(line) = find(&["[remote rejected]"]) {
        let why = line
            .rsplit_once('(')
            .map_or("", |(_, why)| why.trim_end_matches(')'));
        format!("The server refused the push: {why}")
    } else if find(&["would be overwritten by"]).is_some() {
        // The files follow that line, each on a line of its own.
        let after = output
            .iter()
            .skip_while(|l| !l.contains("would be overwritten by"));
        let files = after.skip(1).take_while(|l| l.starts_with([' ', '\t']));
        let files: Vec<_> = files.map(|l| l.trim()).collect();
        let more = files.len().saturating_sub(3);
        let mut names = files[..files.len().min(3)].join(", ");
        if more > 0 {
            names += &format!(" and {more} more");
        }
        format!(
            "It would overwrite files that are changed or new here: {names}. Commit, move or discard them first."
        )
    } else if let Some(line) = find(&["not uptodate. Cannot merge"]) {
        let file = line.split('\'').nth(1).unwrap_or("A file");
        format!(
            "{file} was edited after it was staged, and Git does not throw that away. Stage or discard it, then try again."
        )
    } else if find(&["is now empty, possibly due to conflict resolution"]).is_some() {
        "Nothing is left of this commit. Skip it to go on.".into()
    } else if find(&["you have staged changes in your working tree"]).is_some() {
        "Files are staged that belong to no commit yet. Commit them, then continue.".into()
    } else if find(&["index.lock"]).is_some() {
        repo::busy(root)
    } else if find(&["cannot lock ref", "HEAD.lock"]).is_some() {
        "Another Git command is using this repository. Try again when it is done.".into()
    } else if find(&[
        "failed to sign",
        "failed to write commit object",
        "Couldn't sign",
    ])
    .is_some()
    {
        "Signing failed. No passphrase can be typed here. Unlock the key in a shell, then try again.".into()
    } else if find(&[
        "Please tell me who you are",
        "empty ident name",
        "unable to auto-detect email",
    ])
    .is_some()
    {
        "Git does not know your name yet. Set user.name and user.email in a shell.".into()
    } else {
        return reason(output);
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_that_wait_for_a_terminal_say_what_to_do_in_one() {
        for (line, says) in [
            ("git@host: Permission denied (publickey).", "git@host"),
            ("Host key verification failed.", "check the key"),
            (
                "fatal: could not read Username for 'https://x': terminal prompts disabled",
                "credential helper",
            ),
            ("ssh: Could not resolve hostname nowhere: x", "nowhere"),
            (" ! [rejected] a -> b (stale info)", "Nothing was replaced"),
            (
                " ! [remote rejected] a -> b (pre-receive hook declined)",
                "pre-receive hook declined",
            ),
            ("fatal: something else", "something else"),
        ] {
            let lines = ["noise".to_owned(), line.to_owned()];
            let text = explain(Path::new("/"), &lines).unwrap();
            assert!(text.contains(says), "{text}");
        }
        assert_eq!(explain(Path::new("/"), &["noise".into()]), None);
    }
}
