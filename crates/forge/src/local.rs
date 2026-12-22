//! What the checkout itself says about its remotes and branches.
use crate::{
    Client, Problem, Programs,
    remote::{self, Address, Kind},
    run::{self, Failure, Limits},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    process::Command,
    sync::{LazyLock, Mutex},
    time::Duration,
};

const QUICK: Limits = Limits {
    time: Duration::from_secs(10),
    bytes: 4 * 1024 * 1024,
};

const TRANSFER: Limits = Limits {
    time: Duration::from_secs(600),
    bytes: 4 * 1024 * 1024,
};

/// Git in `root`, whatever repository the caller's variables point to.
fn git(root: &Path) -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars_os() {
        let key_bytes = key.as_encoded_bytes();
        // Keep how the user reaches servers.
        if key_bytes.starts_with(b"GIT_") && !key_bytes.starts_with(b"GIT_SSH") {
            command.env_remove(key);
        }
    }
    command
        .current_dir(root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", "core.fsmonitor=false"]);
    command
}

fn finish(command: &mut Command, limits: Limits) -> Result<Vec<u8>, String> {
    match run::run(command, limits) {
        Ok(output) if output.success => Ok(output.stdout),
        Ok(output) => {
            let last = output.stderr.lines().rev().find(|l| !l.trim().is_empty());
            Err(crate::text::line(last.unwrap_or("git failed")))
        }
        Err(Failure::Missing) => Err("git is not installed, or the folder is gone".into()),
        Err(Failure::Timeout) => Err("git took too long".into()),
        Err(Failure::TooLarge) => Err("git printed too much".into()),
        Err(Failure::Other(e)) => Err(e),
    }
}

pub fn read(root: &Path, args: &[&str]) -> Result<String, String> {
    let bytes = finish(git(root).args(args), QUICK)?;
    Ok(String::from_utf8_lossy(&bytes).trim_end().to_owned())
}

/// Fetch, which can take long and uses the user's own Git login.
pub fn fetch(root: &Path, from: &str, refs: &[&str]) -> Result<(), String> {
    let mut command = git(root);
    command.args(["fetch", "--quiet", "--no-tags", "--", from]);
    finish(command.args(refs), TRANSFER).map(|_| ())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Remote {
    pub name: String,
    pub url: String,
    pub address: Option<Address>,
    /// From `gh repo set-default`: `base` or `owner/name`.
    resolved: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Tracking {
    remote: Option<String>,
    merge: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Local {
    pub remotes: Vec<Remote>,
    tracking: HashMap<String, Tracking>,
    pushes_upstream: bool,
}

/// What a branch may be called in a pull request.
#[derive(Clone, Debug, PartialEq)]
pub enum Head {
    Branch(String),
    Number(u64),
}

/// Hosts that answered to one of the programs.
static SERVICES: LazyLock<Mutex<HashMap<String, Kind>>> = LazyLock::new(Default::default);

/// Whether `auth status` lists an account. It fails without a network and when
/// one of several logins is no longer valid, which says nothing about the host.
fn knows(output: &run::Output) -> bool {
    let said = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        output.stderr
    );
    let said = said.to_lowercase();
    let listed = ["logged in to ", " log in to ", "api call failed"];
    output.success || listed.iter().any(|words| said.contains(words))
}

/// Which service runs on `host`. A program that is logged in there knows.
pub fn identify(host: &str, programs: &Programs) -> Result<Kind, Problem> {
    if let Some(kind) = Kind::of_host(host) {
        return Ok(kind);
    }
    let host = host.to_owned();
    if remote::unsupported(&host) {
        return Err(Problem::Unsupported { host });
    }
    if let Some(kind) = SERVICES.lock().unwrap().get(&host) {
        return Ok(*kind);
    }
    for kind in [Kind::GitHub, Kind::GitLab] {
        let mut command = programs.command(kind);
        command.args(["auth", "status", "--hostname", &host]);
        if run::run(&mut command, run::REQUEST).is_ok_and(|o| knows(&o)) {
            SERVICES.lock().unwrap().insert(host, kind);
            return Ok(kind);
        }
    }
    Err(Problem::UnknownHost { host })
}

/// The server behind a name from the user's SSH configuration.
fn real_host(alias: &str) -> String {
    let mut command = Command::new("ssh");
    command.args(["-G", "--", alias]);
    let Ok(output) = run::run(&mut command, QUICK) else {
        return alias.to_owned();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let name = text.lines().find_map(|line| line.strip_prefix("hostname "));
    let name = name.map(|n| n.trim().to_ascii_lowercase());
    remote::public_name(&name.filter(|n| !n.is_empty()).unwrap_or(alias.to_owned()))
}

impl Local {
    pub fn read(root: &Path) -> Result<Self, Problem> {
        // With insteadOf applied, unlike the values in the configuration.
        let listing = read(root, &["remote", "-v"]).map_err(|_| Problem::NotGit)?;
        let mut remotes: Vec<Remote> = vec![];
        for line in listing.lines() {
            let Some((name, rest)) = line.split_once('\t') else {
                continue;
            };
            let Some((url, _)) = rest.rsplit_once(" (fetch)") else {
                continue;
            };
            if remotes.iter().any(|r| r.name == name) {
                continue;
            }
            let mut address = Address::parse(url);
            if let Some(address) = &mut address
                && address.ssh
                && !matches!(address.host.as_str(), "github.com" | "gitlab.com")
            {
                address.host = real_host(&address.host);
            }
            remotes.push(Remote {
                name: name.into(),
                url: url.into(),
                address,
                resolved: None,
            });
        }
        let mut local = Self {
            remotes,
            ..Self::default()
        };
        // Git exits with an error when nothing matches.
        let pattern = r"^(branch\..*\.(remote|merge)|remote\..*\.gh-resolved|push\.default)$";
        let config = finish(
            git(root).args(["config", "--null", "--get-regexp", pattern]),
            QUICK,
        );
        for entry in config.unwrap_or_default().split(|b| *b == 0) {
            let entry = String::from_utf8_lossy(entry);
            if let Some((key, value)) = entry.split_once('\n') {
                local.configure(key, value);
            }
        }
        Ok(local)
    }

    fn configure(&mut self, key: &str, value: &str) {
        if key == "push.default" {
            self.pushes_upstream = matches!(value, "upstream" | "tracking");
        } else if let Some(rest) = key.strip_prefix("branch.") {
            let Some((name, field)) = rest.rsplit_once('.') else {
                return;
            };
            let tracking = self.tracking.entry(name.to_owned()).or_default();
            match field {
                "remote" => tracking.remote = Some(value.to_owned()),
                _ => tracking.merge = Some(value.to_owned()),
            }
        } else if let Some(rest) = key.strip_prefix("remote.")
            && let Some((name, _)) = rest.rsplit_once('.')
            && let Some(remote) = self.remotes.iter_mut().find(|r| r.name == name)
        {
            remote.resolved = Some(value.to_owned());
        }
    }

    /// The remote whose repository holds the issues, and whether the user
    /// said so. The order is the one `gh` uses.
    pub fn base(&self) -> Option<(&Remote, bool)> {
        let served = |r: &&Remote| r.address.is_some();
        let named = |name| self.remotes.iter().filter(served).find(|r| r.name == name);
        let chosen = self
            .remotes
            .iter()
            .filter(served)
            .find(|r| r.resolved.is_some());
        if let Some(remote) = chosen.or_else(|| named("upstream")) {
            return Some((remote, true));
        }
        let first = || self.remotes.iter().find(served);
        named("github")
            .or_else(|| named("origin"))
            .or_else(first)
            .map(|r| (r, false))
    }

    pub fn client(&self, programs: &Programs) -> Result<Client, Problem> {
        let Some((remote, explicit)) = self.base() else {
            return Err(if self.remotes.is_empty() {
                Problem::NoRemote
            } else {
                Problem::LocalRemotes
            });
        };
        let mut address = remote.address.clone().expect("a base has an address");
        if let Some(resolved) = remote.resolved.as_deref().filter(|r| *r != "base") {
            // owner/name, or host/owner/name.
            let parts: Vec<_> = resolved.rsplitn(3, '/').collect();
            if let [name, owner, ..] = parts[..] {
                address.path = format!("{owner}/{name}");
            }
        }
        let kind = identify(&address.host, programs)?;
        let repo = address.repo(kind).ok_or_else(|| {
            Problem::Other(format!(
                "{} is not a repository on {}",
                address.path, address.host
            ))
        })?;
        Ok(Client {
            repo,
            explicit,
            programs: programs.clone(),
        })
    }

    /// The repositories of the remotes on `host`. A pull request from any
    /// other one is somebody else's, even with the same branch name.
    pub fn repositories(&self, host: &str) -> HashSet<String> {
        let addresses = self.remotes.iter().filter_map(|r| r.address.as_ref());
        let here = addresses.filter(|a| a.host == host);
        here.map(|a| a.path.to_lowercase()).collect()
    }

    /// The repository that `branch` alone follows by its address. That is how
    /// a branch from a fork without a remote of its own is set up.
    pub fn follows(&self, host: &str, branch: &str) -> Option<String> {
        let remote = self.tracking.get(branch)?.remote.as_deref()?;
        let address = Address::parse(remote)?;
        // A name from the SSH configuration is known from the other remotes.
        let known = self.remotes.iter().find_map(|r| {
            let written = Address::parse(&r.url)?.host == address.host;
            written.then_some(&r.address.as_ref()?.host)
        });
        let real = known.unwrap_or(&address.host);
        (real == host).then(|| address.path.to_lowercase())
    }

    /// Use the name that the service gives a repository now.
    pub fn rename(&mut self, host: &str, old: &str, new: &str) {
        for address in self.remotes.iter_mut().filter_map(|r| r.address.as_mut()) {
            if address.host == host && address.path.eq_ignore_ascii_case(old) {
                new.clone_into(&mut address.path);
            }
        }
    }

    /// The remote that fetches `path`.
    pub fn remote_of(&self, host: &str, path: &str) -> Option<&Remote> {
        self.remotes.iter().find(|r| {
            let address = r.address.as_ref();
            address.is_some_and(|a| a.host == host && a.path.eq_ignore_ascii_case(path))
        })
    }

    /// The name a branch has on the server. A branch that merely starts from
    /// another one also tracks it, so a different name counts only when a
    /// push would go there.
    pub fn head(&self, branch: &str) -> Head {
        let own = Head::Branch(branch.to_owned());
        let Some(tracking) = self.tracking.get(branch) else {
            return own;
        };
        let Some(merge) = tracking.merge.as_deref() else {
            return own;
        };
        for prefix in ["refs/pull/", "refs/merge-requests/"] {
            let number = merge
                .strip_prefix(prefix)
                .and_then(|r| r.strip_suffix("/head"));
            if let Some(number) = number.and_then(|n| n.parse().ok()) {
                return Head::Number(number);
            }
        }
        let direct = tracking
            .remote
            .as_deref()
            .is_some_and(|r| Address::parse(r).is_some());
        match merge.strip_prefix("refs/heads/") {
            Some(name) if direct || self.pushes_upstream => Head::Branch(name.to_owned()),
            _ => own,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo(config: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_owned();
        read(&root, &["init", "-q"]).unwrap();
        for (key, value) in config {
            read(&root, &["config", "--add", key, value]).unwrap();
        }
        (temp, root)
    }

    fn client(config: &[(&str, &str)]) -> Result<Client, Problem> {
        let (_temp, root) = repo(config);
        let nothing = Programs {
            gh: "/nonexistent/gh".into(),
            glab: "/nonexistent/glab".into(),
            env: vec![],
        };
        Client::open(&root, &nothing)
    }

    #[test]
    fn the_repository_comes_from_the_choice_then_upstream_then_origin() {
        let origin = ("remote.origin.url", "git@github.com:me/fork.git");
        let upstream = ("remote.upstream.url", "https://github.com/them/repo");
        let other = ("remote.a-mirror.url", "https://gitlab.com/m/repo");
        let found = |config: &[(&str, &str)]| {
            let client = client(config).unwrap();
            (client.repo.to_string(), client.explicit)
        };
        assert_eq!(
            found(&[other, origin]),
            ("github.com/me/fork".into(), false)
        );
        assert_eq!(
            found(&[other, origin, upstream]),
            ("github.com/them/repo".into(), true)
        );
        let chosen = ("remote.origin.gh-resolved", "base");
        assert_eq!(
            found(&[origin, upstream, chosen]),
            ("github.com/me/fork".into(), true)
        );
        let chosen = ("remote.origin.gh-resolved", "third/repo");
        assert_eq!(
            found(&[origin, chosen]),
            ("github.com/third/repo".into(), true)
        );
        let instead = ("url.git@github.com:.insteadOf", "gh:");
        assert_eq!(
            found(&[("remote.origin.url", "gh:o/r"), instead]).0,
            "github.com/o/r"
        );
    }

    #[test]
    fn a_checkout_without_a_server_says_what_is_missing() {
        assert_eq!(client(&[]).unwrap_err(), Problem::NoRemote);
        let local = ("remote.origin.url", "/srv/repo.git");
        assert_eq!(client(&[local]).unwrap_err(), Problem::LocalRemotes);
        let host = |url| client(&[("remote.origin.url", url)]).unwrap_err();
        assert_eq!(host("https://codeberg.org/o/r").code(), "unsupported_host");
        assert_eq!(host("https://code.example.org/o/r").code(), "unknown_host");
        let temp = tempfile::tempdir().unwrap();
        let outside = Client::open(temp.path(), &Programs::default());
        assert_eq!(outside.unwrap_err(), Problem::NotGit);
    }

    #[test]
    fn a_branch_that_starts_from_another_does_not_take_its_pull_request() {
        let track = |remote, merge| [("branch.a.remote", remote), ("branch.a.merge", merge)];
        let head = |config: &[(&str, &str)]| {
            let (_temp, root) = repo(config);
            Local::read(&root).unwrap().head("a")
        };
        let own = Head::Branch("a".into());
        assert_eq!(head(&[]), own);
        let started = track("origin", "refs/heads/develop");
        assert_eq!(head(&started), own);
        let mut pushes = started.to_vec();
        pushes.push(("push.default", "upstream"));
        assert_eq!(head(&pushes), Head::Branch("develop".into()));
        let fork = track("git@github.com:them/fork.git", "refs/heads/patch-1");
        assert_eq!(head(&fork), Head::Branch("patch-1".into()));
        let number = track("origin", "refs/pull/12/head");
        assert_eq!(head(&number), Head::Number(12));
        let (_temp, root) = repo(&fork);
        let local = Local::read(&root).unwrap();
        let followed = |branch| local.follows("github.com", branch);
        assert_eq!(followed("a").as_deref(), Some("them/fork"));
        let mut aliased = local.clone();
        aliased.remotes = vec![Remote {
            name: "origin".into(),
            url: "git@work:o/r".into(),
            address: Address::parse("git@github.com:o/r"),
            resolved: None,
        }];
        aliased.configure("branch.b.remote", "git@work:Them/fork");
        let followed_there = aliased.follows("github.com", "b");
        assert_eq!(followed_there.as_deref(), Some("them/fork"));
        // Other branches have nothing to do with that fork.
        assert_eq!(followed("main"), None);
        assert!(local.repositories("github.com").is_empty());
    }
}
