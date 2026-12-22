//! Git commands that talk to a remote or move a branch. None of them can ask
//! on a terminal, and none opens an editor.
use super::config::Config;
use crate::changes::repo;
use std::{path::Path, process::Command};

/// Settings that would do more than the user was told.
const PLAIN: [&str; 4] = [
    "rebase.autoStash=false",
    "merge.autoStash=false",
    "rebase.updateRefs=false",
    "advice.detachedHead=false",
];

/// `timed` is for a fetch nobody waits for. It opens no window either.
pub fn git(root: &Path, config: &Config, timed: bool) -> Command {
    let mut command = repo::command(root);
    for setting in PLAIN {
        command.args(["-c", setting]);
    }
    // The messages are read below, so they must not be translated.
    command
        .env("LANGUAGE", "en")
        .env("GIT_EDITOR", ":")
        .env("GIT_SEQUENCE_EDITOR", ":")
        .env("SSH_ASKPASS_REQUIRE", "never");
    let own = std::env::var("GIT_SSH_COMMAND").ok();
    let own = own.or_else(|| config.get("core.sshcommand").map(Into::into));
    if let Some(ssh) = batch(own.as_deref(), std::env::var_os("GIT_SSH").is_some()) {
        command.env("GIT_SSH_COMMAND", ssh);
    }
    if timed {
        command
            .args(["-c", "credential.interactive=false"])
            .env("GIT_ASKPASS", "")
            .env("GCM_INTERACTIVE", "never");
    }
    command
}

/// The user's ssh command, told not to ask. Another program than ssh may not
/// know the option, so it stays as it is.
fn batch(own: Option<&str>, program: bool) -> Option<String> {
    let Some(own) = own else {
        return (!program).then(|| "ssh -o BatchMode=yes".into());
    };
    let first = own.split_whitespace().next().unwrap_or_default();
    let first = first.trim_matches(['"', '\'']);
    let name = first.rsplit('/').next();
    (name == Some("ssh")).then(|| format!("{own} -o BatchMode=yes"))
}

#[cfg(test)]
#[test]
fn ssh_keeps_the_options_of_the_user_and_never_asks() {
    let ssh = |own, program| batch(own, program);
    assert_eq!(ssh(None, false).unwrap(), "ssh -o BatchMode=yes");
    let own = ssh(Some("/usr/bin/ssh -i key"), false).unwrap();
    assert_eq!(own, "/usr/bin/ssh -i key -o BatchMode=yes");
    assert_eq!(ssh(Some("plink -x"), false), None);
    assert_eq!(ssh(None, true), None);
}
