//! Which service and which repository a remote's address names.
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    GitHub,
    GitLab,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
        }
    }

    pub fn tool(self) -> &'static str {
        match self {
            Self::GitHub => "gh",
            Self::GitLab => "glab",
        }
    }

    /// What a request for review is called, without a capital.
    pub fn pull(self) -> &'static str {
        match self {
            Self::GitHub => "pull request",
            Self::GitLab => "merge request",
        }
    }

    /// The mark before a number: `#12`, or `!12` on GitLab.
    pub fn sign(self) -> char {
        match self {
            Self::GitHub => '#',
            Self::GitLab => '!',
        }
    }

    /// The public services, and hosts that carry the name of theirs. Any
    /// other host is asked for with `gh` and `glab`.
    pub fn of_host(host: &str) -> Option<Self> {
        let name = host.split(':').next().unwrap_or(host);
        if name.ends_with(".ghe.com") {
            return Some(Self::GitHub);
        }
        name.split('.').find_map(|label| {
            let mut words = label.split('-');
            words.find_map(|word| match word {
                "github" => Some(Self::GitHub),
                "gitlab" => Some(Self::GitLab),
                _ => None,
            })
        })
    }
}

/// Services that neither program can read.
pub fn unsupported(host: &str) -> bool {
    let known = [
        "bitbucket.org",
        "codeberg.org",
        "dev.azure.com",
        "ssh.dev.azure.com",
        "git.sr.ht",
        "gitea.com",
    ];
    known.contains(&host) || host.ends_with(".visualstudio.com")
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Repo {
    pub kind: Kind,
    /// With the port when the service answers on an unusual one.
    pub host: String,
    /// `owner/name`, or `group/subgroup/name` on GitLab.
    pub path: String,
}

impl fmt::Display for Repo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}/{}", self.host, self.path)
    }
}

/// The parts of a remote's address.
#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub ssh: bool,
    pub host: String,
    pub path: String,
}

impl Address {
    /// None for a local path and for anything without a host and a path.
    pub fn parse(url: &str) -> Option<Self> {
        let (ssh, host, path) = if url.contains("://") {
            let parsed = url::Url::parse(url).ok()?;
            let ssh = match parsed.scheme() {
                "ssh" | "git+ssh" | "ssh+git" => true,
                "http" | "https" | "git" => false,
                _ => return None,
            };
            let mut host = parsed.host_str()?.to_owned();
            if !ssh && let Some(port) = parsed.port() {
                host = format!("{host}:{port}");
            }
            (ssh, host, parsed.path().to_owned())
        } else {
            // user@host:path, where a slash before the colon means a file.
            let (host, path) = url.split_once(':')?;
            if host.contains('/') {
                return None;
            }
            let host = host.rsplit('@').next()?;
            (true, host.to_owned(), path.to_owned())
        };
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let plain = |c: char| !c.is_control() && !c.is_whitespace();
        let valid = !host.is_empty()
            && !host.starts_with('-')
            && path.contains('/')
            && path.chars().all(plain)
            && path.split('/').all(|part| !part.is_empty() && part != "..");
        valid.then(|| Self {
            ssh,
            host: public_name(&host.to_ascii_lowercase()),
            path: path.to_owned(),
        })
    }

    pub fn repo(&self, kind: Kind) -> Option<Repo> {
        let parts = self.path.split('/').count();
        let valid = match kind {
            Kind::GitHub => parts == 2,
            Kind::GitLab => parts >= 2,
        };
        valid.then(|| Repo {
            kind,
            host: self.host.clone(),
            path: self.path.clone(),
        })
    }
}

/// The hosts that serve SSH on the HTTPS port have names of their own.
pub fn public_name(host: &str) -> String {
    match host {
        "ssh.github.com" | "www.github.com" => "github.com".into(),
        "altssh.gitlab.com" | "www.gitlab.com" => "gitlab.com".into(),
        _ => host.to_owned(),
    }
}

/// The address of another repository on the same server, reached the same way.
pub fn sibling(url: &str, old: &str, new: &str) -> Option<String> {
    let start = url.rfind(old)?;
    let end = start + old.len();
    let mut sibling = url.to_owned();
    sibling.replace_range(start..end, new);
    (Address::parse(&sibling)?.path == new).then_some(sibling)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_of_address_names_the_same_repository() {
        for url in [
            "git@github.com:owner/repo.git",
            "github.com:owner/repo",
            "ssh://git@github.com/owner/repo.git",
            "ssh://git@ssh.github.com:443/owner/repo.git",
            "https://github.com/owner/repo.git",
            "https://user:secret@GitHub.com/owner/repo/",
            "git://github.com/owner/repo.git",
        ] {
            let address = Address::parse(url).expect(url);
            assert_eq!(address.host, "github.com", "{url}");
            assert_eq!(address.path, "owner/repo", "{url}");
        }
        let deep = Address::parse("https://git.example.org:8443/group/sub/repo.git").unwrap();
        assert_eq!(deep.host, "git.example.org:8443");
        assert_eq!(deep.repo(Kind::GitLab).unwrap().path, "group/sub/repo");
        assert_eq!(deep.repo(Kind::GitHub), None);
        for url in [
            "/srv/git/repo.git",
            "../repo",
            "./a:b/c",
            "file:///srv/git/repo.git",
            "git@github.com:repo",
            "-oProxyCommand=x:owner/repo",
            "https://github.com/a/../b",
            "git@github.com:a/b c",
        ] {
            assert_eq!(Address::parse(url), None, "{url}");
        }
    }

    #[test]
    fn hosts_reveal_their_service_only_by_a_whole_word() {
        for (host, kind) in [
            ("github.com", Some(Kind::GitHub)),
            ("acme.ghe.com", Some(Kind::GitHub)),
            ("github.acme.org", Some(Kind::GitHub)),
            ("gitlab.com", Some(Kind::GitLab)),
            ("acme-gitlab.example.org:8443", Some(Kind::GitLab)),
            ("git.example.org", None),
            ("notgithub.org", None),
        ] {
            assert_eq!(Kind::of_host(host), kind, "{host}");
        }
    }

    #[test]
    fn a_fork_is_reached_like_the_repository_beside_it() {
        for (url, expected) in [
            ("git@work:owner/repo.git", "git@work:fork/other.git"),
            (
                "https://github.com/owner/repo",
                "https://github.com/fork/other",
            ),
        ] {
            let found = sibling(url, "owner/repo", "fork/other");
            assert_eq!(found.as_deref(), Some(expected));
        }
        assert_eq!(sibling("git@work:a/b", "x/y", "c/d"), None);
    }
}
