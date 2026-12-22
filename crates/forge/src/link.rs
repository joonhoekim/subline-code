//! References to issues, pull requests and other pages, as a user writes
//! them. Reading one needs no network.
use crate::{
    remote::{Kind, Repo, public_name},
    text,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Issue,
    Pull,
    /// GitHub numbers both alike, so `#12` alone does not say which.
    Number,
    /// Any other page.
    Page,
}

/// A stored reference. The address is complete, so it still makes sense
/// after a remote is renamed or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub url: String,
    pub what: What,
    pub repo: Option<Repo>,
    pub number: Option<u64>,
}

/// `#12`, `!12`, `12` or an address.
#[derive(Clone, Debug, PartialEq)]
pub enum Reference {
    Number(u64),
    Pull(u64),
    Address(Link),
}

impl Reference {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let number = |digits: &str| -> Option<u64> {
            let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| digits.parse().ok())?.filter(|n| *n > 0)
        };
        if let Some(n) = number(text.strip_prefix('#').unwrap_or(text)) {
            return Ok(Self::Number(n));
        }
        if let Some(n) = text.strip_prefix('!').and_then(number) {
            return Ok(Self::Pull(n));
        }
        if text.contains("://") {
            return Link::parse(text).map(Self::Address);
        }
        Err(format!(
            "Expected #NUMBER, !NUMBER or an address, not {:?}",
            text::line(text)
        ))
    }
}

impl Link {
    pub fn parse(address: &str) -> Result<Self, String> {
        if address.len() > 2048 {
            return Err("The address is too long".into());
        }
        let mut url =
            url::Url::parse(address).map_err(|e| format!("Not a complete address: {e}"))?;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err("Use an http or https address".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("Leave the user name and password out of the address".into());
        }
        let mut host = public_name(url.host_str().unwrap_or_default());
        if let Some(port) = url.port() {
            host = format!("{host}:{port}");
        }
        let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
        let number = |text: &&str| text.parse::<u64>().ok().filter(|n| *n > 0);
        let found = match parts.iter().position(|p| *p == "-") {
            // group/name/-/issues/12
            Some(dash) if dash >= 2 => {
                let what = match parts.get(dash + 1) {
                    Some(&("issues" | "work_items")) => Some(What::Issue),
                    Some(&"merge_requests") => Some(What::Pull),
                    _ => None,
                };
                let n = parts.get(dash + 2).and_then(number);
                what.zip(n)
                    .map(|(what, n)| (Kind::GitLab, what, n, parts[..dash].join("/")))
            }
            // owner/name/issues/12
            None if parts.len() >= 4 => {
                let what = match parts[2] {
                    "issues" => Some(What::Issue),
                    "pull" => Some(What::Pull),
                    _ => None,
                };
                let n = number(&parts[3]);
                let gitlab = Kind::of_host(&host) == Some(Kind::GitLab);
                what.zip(n)
                    .filter(|_| !gitlab)
                    .map(|(what, n)| (Kind::GitHub, what, n, parts[..2].join("/")))
            }
            _ => None,
        };
        let Some((kind, what, number, path)) = found else {
            url.set_fragment(None);
            return Ok(Self {
                url: url.into(),
                what: What::Page,
                repo: None,
                number: None,
            });
        };
        let scheme = url.scheme().to_owned();
        let repo = Repo { kind, host, path };
        let mut link = Self::to(&repo, what, number);
        if scheme == "http" {
            link.url = link.url.replacen("https", "http", 1);
        }
        Ok(link)
    }

    pub fn to(repo: &Repo, what: What, number: u64) -> Self {
        let place = match (repo.kind, what) {
            (Kind::GitHub, What::Pull) => "pull",
            (Kind::GitHub, _) => "issues",
            (Kind::GitLab, What::Pull) => "-/merge_requests",
            (Kind::GitLab, _) => "-/issues",
        };
        Self {
            url: format!("https://{repo}/{place}/{number}"),
            what,
            repo: Some(repo.clone()),
            number: Some(number),
        }
    }

    /// The link for a reference written in a checkout of `repo`.
    pub fn resolve(
        reference: Reference,
        repo: impl FnOnce() -> Result<Repo, String>,
    ) -> Result<Self, String> {
        Ok(match reference {
            Reference::Address(link) => link,
            Reference::Pull(n) => Self::to(&repo()?, What::Pull, n),
            Reference::Number(n) => {
                let repo = repo()?;
                let what = match repo.kind {
                    Kind::GitHub => What::Number,
                    Kind::GitLab => What::Issue,
                };
                Self::to(&repo, what, n)
            }
        })
    }

    /// Whether both name one issue, whatever is known about its kind.
    pub fn same(&self, other: &Self) -> bool {
        match (&self.repo, &other.repo) {
            (Some(a), Some(b)) => {
                let kinds = (self.what == What::Pull) == (other.what == What::Pull);
                self.number == other.number
                    && a.host == b.host
                    && a.path.eq_ignore_ascii_case(&b.path)
                    && (a.kind == Kind::GitHub || kinds)
            }
            _ => self.url == other.url,
        }
    }

    /// `owner/name#12`, or the address of any other page.
    pub fn label(&self) -> String {
        let (Some(repo), Some(number)) = (&self.repo, self.number) else {
            return text::line(&self.url);
        };
        let sign = match self.what {
            What::Pull => repo.kind.sign(),
            _ => '#',
        };
        text::line(&format!("{}{sign}{number}", repo.path))
    }

    pub fn word(&self) -> &'static str {
        match (self.what, &self.repo) {
            (What::Issue, _) => "issue",
            (What::Pull, Some(repo)) => repo.kind.pull(),
            (What::Pull, None) => "pull request",
            (What::Number, _) => "issue or pull request",
            (What::Page, _) => "page",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_both_services_are_recognised_and_normalised() {
        for (address, url, label, what) in [
            (
                "https://github.com/o/r/pull/7/files?w=1#diff",
                "https://github.com/o/r/pull/7",
                "o/r#7",
                What::Pull,
            ),
            (
                "https://github.example.org/o/r/issues/12#issuecomment-1",
                "https://github.example.org/o/r/issues/12",
                "o/r#12",
                What::Issue,
            ),
            (
                "https://git.example.org:8443/a/b/c/-/merge_requests/3/diffs",
                "https://git.example.org:8443/a/b/c/-/merge_requests/3",
                "a/b/c!3",
                What::Pull,
            ),
            (
                "http://git.example.org/a/b/-/work_items/4",
                "http://git.example.org/a/b/-/issues/4",
                "a/b#4",
                What::Issue,
            ),
            (
                "https://tracker.example.org/browse/KEY-1?a=b#c",
                "https://tracker.example.org/browse/KEY-1?a=b",
                "https://tracker.example.org/browse/KEY-1?a=b",
                What::Page,
            ),
        ] {
            let link = Link::parse(address).unwrap();
            assert_eq!((link.url.as_str(), link.what), (url, what));
            assert_eq!(link.label(), label);
        }
        for bad in [
            "javascript:alert(1)",
            "https://user:pass@github.com/o/r/issues/1",
            "ftp://example.org/a",
            "https://",
        ] {
            assert!(Link::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn numbers_belong_to_the_checkout_and_match_what_they_turn_out_to_be() {
        let github = Repo {
            kind: Kind::GitHub,
            host: "github.com".into(),
            path: "o/r".into(),
        };
        let resolve = |text: &str, repo: &Repo| {
            Link::resolve(Reference::parse(text).unwrap(), || Ok(repo.clone())).unwrap()
        };
        let number = resolve("#7", &github);
        assert_eq!(number.url, "https://github.com/o/r/issues/7");
        assert!(number.same(&Link::parse("https://github.com/O/R/pull/7").unwrap()));
        assert!(!number.same(&Link::parse("https://github.com/o/r/pull/8").unwrap()));
        let gitlab = Repo {
            kind: Kind::GitLab,
            host: "gitlab.com".into(),
            path: "g/r".into(),
        };
        let (issue, merge) = (resolve("7", &gitlab), resolve("!7", &gitlab));
        assert_eq!(merge.url, "https://gitlab.com/g/r/-/merge_requests/7");
        assert!(!issue.same(&merge));
        for bad in ["", "#", "#0", "-1", "abc", "#1x", "o/r#1"] {
            assert!(Reference::parse(bad).is_err(), "{bad}");
        }
    }
}
