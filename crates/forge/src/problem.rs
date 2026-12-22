//! Why a request failed, in words, and the command that fixes it.
use crate::{
    clock,
    remote::{Kind, Repo},
    run::{Failure, Output},
    text,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Problem {
    NotGit,
    NoRemote,
    /// Remotes exist, but none has an address on a server.
    LocalRemotes,
    Unsupported {
        host: String,
    },
    UnknownHost {
        host: String,
    },
    NoTool {
        kind: Kind,
        host: String,
    },
    NotLoggedIn {
        kind: Kind,
        host: String,
    },
    /// The service refused the stored login, or the one in `variable`.
    BadLogin {
        kind: Kind,
        host: String,
        variable: Option<String>,
    },
    /// An organisation wants its own sign-on for the login.
    SignOn {
        kind: Kind,
        host: String,
    },
    Scope {
        kind: Kind,
        host: String,
    },
    /// The service hides whether the repository exists.
    NoAccess {
        repo: Repo,
        account: Option<String>,
        /// Another account that is logged in on this host.
        other: Option<String>,
    },
    IssuesOff {
        repo: Repo,
    },
    NotFound(String),
    RateLimit {
        host: String,
        /// When requests are possible again, if the service said so.
        until: Option<u64>,
    },
    Network {
        host: String,
    },
    /// The service answered a change with no. The text is its reason.
    Refused(String),
    Other(String),
}

/// Why a change to the service has no answer that says it worked.
#[derive(Debug, PartialEq)]
pub enum Broken {
    /// Nothing changed: the service said no, or nothing was sent.
    Refused(Problem),
    /// It may have happened all the same.
    Lost(Problem),
}

impl Problem {
    /// A word for scripts.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotGit => "not_git",
            Self::NoRemote | Self::LocalRemotes => "no_remote",
            Self::Unsupported { .. } => "unsupported_host",
            Self::UnknownHost { .. } => "unknown_host",
            Self::NoTool { .. } => "no_tool",
            Self::NotLoggedIn { .. } => "not_logged_in",
            Self::BadLogin { .. } => "bad_login",
            Self::SignOn { .. } => "sign_on_required",
            Self::Scope { .. } => "missing_scope",
            Self::NoAccess { .. } => "no_access",
            Self::IssuesOff { .. } => "issues_disabled",
            Self::NotFound(_) => "not_found",
            Self::RateLimit { .. } => "rate_limit",
            Self::Network { .. } => "network",
            Self::Refused(_) => "refused",
            Self::Other(_) => "failed",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::NotGit => "Not a Git checkout".into(),
            Self::NoRemote => "This repository has no remote".into(),
            Self::LocalRemotes => "No remote of this repository is on a server".into(),
            Self::Unsupported { host } => {
                format!("{host} is neither GitHub nor GitLab, the services this can read")
            }
            Self::UnknownHost { host } => format!(
                "Neither gh nor glab is logged in to {host}, so its service is unknown. \
                 For GitHub Enterprise use gh auth login --hostname {host}"
            ),
            Self::NoTool { kind, .. } => {
                format!("{} is not installed or not on PATH", kind.tool())
            }
            Self::NotLoggedIn { kind, host } => {
                format!("{} is not logged in to {host}", kind.tool())
            }
            Self::BadLogin {
                host,
                variable: Some(name),
                ..
            } => format!("{host} refused the token in the variable {name}"),
            Self::BadLogin { kind, host, .. } => {
                format!("{host} refused the login that {} stored", kind.tool())
            }
            Self::SignOn { .. } => {
                "The organisation wants the login authorised for its single sign-on".into()
            }
            Self::Scope { kind, .. } => {
                format!("The login of {} lacks a permission for this", kind.tool())
            }
            Self::NoAccess {
                repo,
                account,
                other,
            } => {
                let who = account.as_deref().unwrap_or("The account in use");
                let mut text = format!("{who} cannot see {repo}, or it does not exist");
                if let Some(other) = other {
                    text += &format!(". {other} is also logged in");
                }
                text
            }
            Self::IssuesOff { repo } => format!("{repo} has issues turned off"),
            Self::NotFound(what) => format!("{what} does not exist"),
            Self::RateLimit { host, until } => match until {
                Some(until) => {
                    let minutes = until.saturating_sub(clock::now()).div_ceil(60).max(1);
                    format!("The request limit of {host} is used up. It resets in {minutes} min")
                }
                None => format!("{host} asked for fewer requests. Wait a few minutes"),
            },
            Self::Network { host } => format!("Cannot reach {host}. Check the network"),
            Self::Refused(text) | Self::Other(text) => text.clone(),
        }
    }

    /// The exact command that fixes it, when a command does.
    pub fn fix(&self) -> Option<String> {
        Some(match self {
            Self::NoRemote | Self::LocalRemotes => "git remote add origin URL".into(),
            Self::UnknownHost { host } => format!("glab auth login --hostname {host}"),
            Self::NoTool { kind, .. } => match kind {
                Kind::GitHub => install("gh", "gh"),
                Kind::GitLab => install("glab", "glab"),
            },
            Self::BadLogin {
                variable: Some(name),
                ..
            } => format!("unset {name}"),
            Self::NotLoggedIn { kind, host } | Self::BadLogin { kind, host, .. } => {
                format!("{} auth login --hostname {host}", kind.tool())
            }
            Self::SignOn { kind, host } => match kind {
                Kind::GitHub => format!("gh auth refresh --hostname {host}"),
                Kind::GitLab => format!("glab auth login --hostname {host}"),
            },
            Self::Scope { kind, host } => match kind {
                Kind::GitHub => format!("gh auth refresh --hostname {host} --scopes repo,read:org"),
                Kind::GitLab => format!("glab auth login --hostname {host}"),
            },
            Self::NoAccess { repo, other, .. } => match (repo.kind, other) {
                (Kind::GitHub, Some(user)) => {
                    format!("gh auth switch --hostname {} --user {user}", repo.host)
                }
                _ => format!("{} auth login --hostname {}", repo.kind.tool(), repo.host),
            },
            _ => return None,
        })
    }

    /// Asking again soon cannot help. The user has to change something.
    pub fn lasts(&self) -> bool {
        !matches!(
            self,
            Self::Network { .. } | Self::Other(_) | Self::Refused(_) | Self::RateLimit { .. }
        )
    }

    pub(crate) fn of_run(failure: Failure, repo: &Repo) -> Self {
        match failure {
            Failure::Missing => Self::NoTool {
                kind: repo.kind,
                host: repo.host.clone(),
            },
            Failure::Timeout => Self::Network {
                host: repo.host.clone(),
            },
            Failure::TooLarge => Self::Other(format!("{} sent too much data", repo.host)),
            Failure::Other(e) => Self::Other(format!(
                "Cannot run {}: {}",
                repo.kind.tool(),
                text::line(&e)
            )),
        }
    }

    /// Read the failure of a change. Only an answer of the service, or a
    /// connection that never came about, proves that nothing happened.
    pub(crate) fn of_change(output: &Output, repo: &Repo, variable: Option<String>) -> Broken {
        let known = Self::of_output(output, repo, variable);
        let said = output.stderr.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
        let answer = serde_json::from_slice::<Value>(&output.stdout).ok();
        let reason = answer.as_ref().map(refusal).unwrap_or_default();
        // GraphQL answers with success and these words when it gave up on a
        // change that may go on.
        let gave_up = [
            "something went wrong while executing",
            "respond to your request in time",
        ];
        let server = has(&["http 5", "internal server error", "bad gateway"])
            || gave_up.iter().any(|w| reason.to_lowercase().contains(w));
        let refused = has(&["http 4"]) || !reason.is_empty() && !server;
        match known {
            Self::NotLoggedIn { .. }
            | Self::SignOn { .. }
            | Self::Scope { .. }
            | Self::BadLogin { .. }
            | Self::RateLimit { .. } => Broken::Refused(known),
            _ if refused => Broken::Refused(Self::Refused(if reason.is_empty() {
                text::line(&output.stderr)
            } else {
                format!("{} said: {reason}", repo.kind.name())
            })),
            Self::Network { .. }
                if has(&[
                    "dial tcp",
                    "no such host",
                    "error connecting to",
                    "connection refused",
                    "network is unreachable",
                ]) =>
            {
                Broken::Refused(known)
            }
            Self::Network { .. } => Broken::Lost(known),
            _ => Broken::Lost(Self::Network {
                host: repo.host.clone(),
            }),
        }
    }

    /// Read what `gh` or `glab` printed. The words below come from the two
    /// programs, their network library and the two services.
    pub(crate) fn of_output(output: &Output, repo: &Repo, variable: Option<String>) -> Self {
        let mut said = output.stderr.clone();
        // The body of a failed request can hold the reason.
        said.push_str(&String::from_utf8_lossy(
            &output.stdout[..output.stdout.len().min(4096)],
        ));
        // glab wraps its messages at the width of a terminal.
        let words: Vec<_> = said.split_whitespace().collect();
        let low = words.join(" ").to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        let (kind, host) = (repo.kind, repo.host.clone());
        if has(&["rate limit", "rate_limit", "http 429", "too many requests"]) {
            return Self::RateLimit { host, until: None };
        }
        if output.code == Some(4) && kind == Kind::GitHub
            || has(&[
                "gh auth login",
                "glab auth login",
                "not logged in",
                "no token found",
                "no token provided",
                "none of the git remotes configured for this repository point to a known",
            ])
        {
            return Self::NotLoggedIn { kind, host };
        }
        if has(&["saml enforcement", "sso authorization"]) {
            return Self::SignOn { kind, host };
        }
        if has(&[
            "required scopes",
            "insufficient_scope",
            "insufficient scope",
        ]) {
            return Self::Scope { kind, host };
        }
        if has(&[
            "bad credentials",
            "http 401",
            "401 unauthorized",
            "invalid_token",
        ]) {
            return Self::BadLogin {
                kind,
                host,
                variable,
            };
        }
        if has(&["has disabled issues", "issues are disabled"]) {
            return Self::IssuesOff { repo: repo.clone() };
        }
        if has(&[
            "could not resolve to an issue",
            "could not resolve to a pullrequest",
        ]) {
            return Self::NotFound("That number".into());
        }
        if has(&[
            "could not resolve to a repository",
            "http 404",
            "404 project not found",
            "404 not found",
            "http 403",
            "403 forbidden",
        ]) {
            return Self::NoAccess {
                repo: repo.clone(),
                account: None,
                other: None,
            };
        }
        if has(&[
            "error connecting to",
            "check your internet connection",
            "dial tcp",
            "no such host",
            "i/o timeout",
            "connection refused",
            "connection reset",
            "network is unreachable",
            "tls handshake timeout",
            "context deadline exceeded",
            "http 502",
            "http 503",
            "http 504",
        ]) {
            return Self::Network { host };
        }
        let mut detail = text::line(&reason(&output.stderr));
        if let Some((cut, _)) = detail.char_indices().nth(300) {
            detail.truncate(cut);
        }
        Self::Other(format!("{} failed: {detail}", kind.tool()))
    }
}

/// The reasons in the body of a refusal. Both services nest them in several
/// ways: a text, a list, or lists by field.
fn refusal(answer: &Value) -> String {
    fn gather(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::String(text) => {
                let text = text::line(text);
                if !text.is_empty() && !found.contains(&text) {
                    found.push(text);
                }
            }
            Value::Array(all) => all.iter().for_each(|v| gather(v, found)),
            Value::Object(map) => match map.get("message") {
                Some(message) => gather(message, found),
                None => map.values().for_each(|v| gather(v, found)),
            },
            _ => {}
        }
    }
    let mut found = vec![];
    let mut list = |path: &str| {
        if let Some(value) = answer.pointer(path) {
            gather(value, &mut found);
        }
    };
    ["/message", "/errors", "/error", "/error_description"]
        .iter()
        .for_each(|p| list(p));
    let mut text = found.join(". ");
    if let Some((cut, _)) = text.char_indices().nth(400) {
        text.truncate(cut);
    }
    text
}

/// The line that says what went wrong. glab puts warnings about its own
/// settings and a heading before it, and wraps it.
fn reason(stderr: &str) -> String {
    let mut lines = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("DEPRECATION WARNING"))
        .skip_while(|l| l.is_empty());
    match lines.next() {
        None => "no message".into(),
        Some("ERROR") => {
            let message = lines.skip_while(|l| l.is_empty());
            let message: Vec<_> = message.take_while(|l| !l.is_empty()).collect();
            message.join(" ")
        }
        Some(line) => line.to_owned(),
    }
}

fn install(brew: &str, nix: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("brew install {brew}")
    } else if std::path::Path::new("/etc/NIXOS").exists() {
        format!("nix shell nixpkgs#{nix}")
    } else {
        match brew {
            "gh" => "xdg-open https://cli.github.com".into(),
            _ => "xdg-open https://docs.gitlab.com/cli".into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.message())?;
        match self.fix() {
            Some(fix) => write!(f, ". Run {fix}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for Problem {}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: Kind, code: i32, stderr: &str) -> Problem {
        let output = Output {
            success: false,
            code: Some(code),
            stdout: vec![],
            stderr: stderr.into(),
            cut: false,
        };
        let repo = Repo {
            kind,
            host: "example.org".into(),
            path: "o/r".into(),
        };
        Problem::of_output(&output, &repo, None)
    }

    #[test]
    fn what_the_programs_print_becomes_a_cause_and_a_command() {
        use Kind::*;
        for (kind, code, stderr, expected, fix) in [
            (
                GitHub,
                4,
                "To get started with GitHub CLI, please run:  gh auth login",
                "not_logged_in",
                Some("gh auth login --hostname example.org"),
            ),
            (
                GitHub,
                1,
                "gh: Bad credentials (HTTP 401)",
                "bad_login",
                Some("gh auth login --hostname example.org"),
            ),
            (
                GitHub,
                1,
                "gh: Could not resolve to a Repository with the name 'o/r'.",
                "no_access",
                Some("gh auth login --hostname example.org"),
            ),
            (
                GitHub,
                1,
                "gh: API rate limit exceeded for user ID 1. (HTTP 403)",
                "rate_limit",
                None,
            ),
            (
                GitHub,
                1,
                "You have exceeded a secondary rate limit",
                "rate_limit",
                None,
            ),
            (
                GitHub,
                1,
                "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com",
                "network",
                None,
            ),
            (
                GitHub,
                1,
                "Resource protected by organization SAML enforcement. You must grant your OAuth token access",
                "sign_on_required",
                Some("gh auth refresh --hostname example.org"),
            ),
            (
                GitHub,
                1,
                "the 'o/r' repository has disabled issues",
                "issues_disabled",
                None,
            ),
            (
                GitLab,
                1,
                "glab: 404 Project Not Found (HTTP 404)",
                "no_access",
                Some("glab auth login --hostname example.org"),
            ),
            (
                GitLab,
                1,
                "glab: 401 Unauthorized (HTTP 401)",
                "bad_login",
                Some("glab auth login --hostname example.org"),
            ),
            (
                GitLab,
                1,
                "dial tcp: lookup example.org: no such host",
                "network",
                None,
            ),
            (GitLab, 1, "glab: 429 Too Many Requests", "rate_limit", None),
        ] {
            let problem = read(kind, code, stderr);
            assert_eq!(problem.code(), expected, "{stderr}");
            assert_eq!(problem.fix().as_deref(), fix, "{stderr}");
        }
        let other = read(GitHub, 1, "\n\x1b[31mstrange\x1b[0m\nmore");
        assert_eq!(other.to_string(), "gh failed: [31mstrange[0m");
        // As glab 1.138 prints it.
        let said = |message: &str| {
            format!(
                "DEPRECATION WARNING: The environment variable NO_PROMPT has been \
                 deprecated\n          \n   ERROR  \n          \n  {message}  \n\n"
            )
        };
        let wrapped = said(
            "Get \"https://example.org/api/v4\": dial tcp: lookup example.org: no \n  such host.",
        );
        assert_eq!(read(GitLab, 1, &wrapped).code(), "network");
        let unknown = said(
            "example.org has not been authenticated with glab; run `glab auth \n  login --hostname example.org`",
        );
        assert_eq!(read(GitLab, 1, &unknown).code(), "not_logged_in");
        let other = read(GitLab, 1, &said("the server is on \n  fire."));
        assert_eq!(other.to_string(), "glab failed: the server is on fire.");
    }

    #[test]
    fn another_account_and_a_variable_are_named_in_the_fix() {
        let repo = Repo {
            kind: Kind::GitHub,
            host: "github.com".into(),
            path: "o/r".into(),
        };
        let problem = Problem::NoAccess {
            repo,
            account: Some("home".into()),
            other: Some("work".into()),
        };
        let fix = problem.fix().unwrap();
        assert_eq!(fix, "gh auth switch --hostname github.com --user work");
        assert!(problem.message().starts_with("home cannot see"));
        let problem = Problem::BadLogin {
            kind: Kind::GitHub,
            host: "github.com".into(),
            variable: Some("GH_TOKEN".into()),
        };
        assert_eq!(problem.fix().unwrap(), "unset GH_TOKEN");
    }
}
