//! Which service a checkout uses and whether its issues can be read.
use crate::{
    Client, Kind, Local, Problem, Programs, Repo,
    remote::Address,
    run::{self, Failure},
    text,
};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub name: String,
    pub active: bool,
    pub valid: bool,
}

#[derive(Debug, Default)]
pub struct Status {
    /// Name, address without credentials, and whether it is the one in use.
    pub remotes: Vec<(String, String, bool)>,
    pub repo: Option<Repo>,
    /// The name in the remote, when `repo` is the parent of that fork or its
    /// newer name.
    pub found: Option<String>,
    pub accounts: Vec<Account>,
    pub problem: Option<Problem>,
}

/// Read `auth status`. Both programs print one line for each account and mark
/// failures with other words. The lines about tokens are never kept.
fn accounts(said: &str) -> Vec<Account> {
    let mut found: Vec<Account> = vec![];
    for line in said.lines() {
        let words: Vec<_> = line.split_whitespace().collect();
        let after = |word: &str| {
            let at = words.iter().position(|w| *w == word)?;
            words.get(at + 1).map(|w| text::line(w))
        };
        let valid = line.contains("Logged in to ");
        // "Failed to log in to" or "Timeout trying to log in to".
        if valid || line.contains(" log in to ") {
            if let Some(name) = after("account").or_else(|| after("as")) {
                found.push(Account {
                    name,
                    active: true,
                    valid,
                });
            }
        } else if line.contains("Active account: false")
            && let Some(last) = found.last_mut()
        {
            last.active = false;
        }
    }
    found
}

pub fn check(root: &Path, programs: &Programs) -> Status {
    let mut status = Status::default();
    if let Err(problem) = examine(root, programs, &mut status) {
        status.problem = Some(problem);
    }
    status
}

fn examine(root: &Path, programs: &Programs, status: &mut Status) -> Result<(), Problem> {
    let local = Local::read(root)?;
    let base = local.base().map(|(r, _)| r.name.clone());
    for remote in &local.remotes {
        let address = match &remote.address {
            Some(Address { host, path, .. }) => format!("{host}/{path}"),
            None => "not on a server".into(),
        };
        let used = base.as_ref() == Some(&remote.name);
        let name = text::line(&remote.name);
        status.remotes.push((name, text::line(&address), used));
    }
    let client = local.client(programs)?;
    let (kind, host) = (client.repo.kind, client.repo.host.clone());
    status.repo = Some(client.repo.clone());
    let mut command = programs.command(kind);
    command.args(["auth", "status", "--hostname", &host]);
    let auth = match run::run(&mut command, run::REQUEST) {
        Ok(output) => output,
        // The request below tells whether the network is at fault.
        Err(Failure::Timeout) => return Err(Problem::Network { host }),
        Err(other) => return Err(Problem::of_run(other, &client.repo)),
    };
    let said = format!("{}\n{}", String::from_utf8_lossy(&auth.stdout), auth.stderr);
    status.accounts = accounts(&said);
    let found = client.repo.path.clone();
    match client.settle_and_read() {
        Ok(repo) => {
            if repo.path != found {
                status.found = Some(found);
            }
            status.repo = Some(repo);
            Ok(())
        }
        Err(problem) => Err(explain(problem, kind, &status.accounts)),
    }
}

/// Add who is logged in, which only `auth status` knows.
fn explain(problem: Problem, kind: Kind, accounts: &[Account]) -> Problem {
    let active = accounts.iter().find(|a| a.active);
    let other = accounts.iter().find(|a| !a.active && a.valid);
    match problem {
        Problem::NoAccess { repo, .. } => Problem::NoAccess {
            repo,
            account: active.map(|a| a.name.clone()),
            other: other
                .filter(|_| kind == Kind::GitHub)
                .map(|a| a.name.clone()),
        },
        other => other,
    }
}

impl Client {
    /// A request that needs the login and the repository.
    fn settle_and_read(self) -> Result<Repo, Problem> {
        // An explicit choice skips the question about a parent, so ask here.
        let probe = Self {
            explicit: false,
            ..self.clone()
        };
        probe.forget();
        let settled = probe.settle()?;
        Ok(if self.explicit {
            self.repo
        } else {
            settled.repo
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_are_read_from_both_programs_and_older_forms() {
        let gh = "github.com\n  ✓ Logged in to github.com account home (keyring)\n  \
                  - Active account: true\n  - Token: gho_****\n\n  \
                  ✓ Logged in to github.com account work (/home/x/hosts.yml)\n  \
                  - Active account: false\n";
        let found = accounts(gh);
        let account = |name: &str, active, valid| Account {
            name: name.into(),
            active,
            valid,
        };
        assert_eq!(
            found,
            [account("home", true, true), account("work", false, true)]
        );
        let failed = "github.com\n  X Failed to log in to github.com account home (keyring)\n  \
                      - Active account: true\n  - The token in keyring is invalid.";
        assert_eq!(accounts(failed), [account("home", true, false)]);
        let late = "github.com\n  X Timeout trying to log in to github.com account home (keyring)";
        assert_eq!(accounts(late), [account("home", true, false)]);
        let glab = "gitlab.com\n  ✓ Logged in to gitlab.com as ann (/home/x/config.yml)\n  \
                    ✓ Token found: ****";
        assert_eq!(accounts(glab), [account("ann", true, true)]);
        assert!(accounts("You are not logged into any GitHub hosts.").is_empty());
    }
}
