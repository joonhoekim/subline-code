//! The programs a shared browser works for. It ends with the last of them.
use crate::{ports::Process, sessions};
use serde::{Deserialize, Serialize};
use subline_terminal_proto as wire;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct User {
    pid: u32,
    identity: String,
    pub(super) name: String,
}

impl User {
    pub(super) fn process(pid: u32, name: String) -> Option<Self> {
        Some(Self {
            pid,
            identity: Process::read(pid)?.identity()?,
            name,
        })
    }

    /// The program of the terminal session this command runs in. A command
    /// shell comes and goes, so outside a session there is nobody to watch.
    pub(crate) fn current() -> Option<Self> {
        if wire::remote::host().is_some() {
            return None;
        }
        let id = wire::env::own_session()?;
        let mut socket = sessions::connect().ok()?;
        let session = sessions::list(&mut socket)
            .ok()?
            .into_iter()
            .find(|s| s.id == id && s.ended.is_none())?;
        let name = format!("{} {}", session.id, sessions::clean(&session.name));
        Self::process(session.pid?, name)
    }

    pub(super) fn is(&self, other: &Self) -> bool {
        self.identity == other.identity
    }

    pub(super) fn alive(&self) -> bool {
        Process::read(self.pid).and_then(Process::identity).as_ref() == Some(&self.identity)
    }
}

#[derive(Default)]
pub(super) struct Users {
    known: Vec<User>,
    /// Someone outside a session used it. Only time tells when they are done.
    unknown: bool,
}

impl Users {
    pub(super) fn add(&mut self, user: Option<User>) {
        match user {
            Some(user) if self.known.iter().any(|u| u.identity == user.identity) => {}
            Some(user) => self.known.push(user),
            None => self.unknown = true,
        }
    }

    pub(super) fn remove(&mut self, user: Option<&User>) {
        match user {
            Some(user) => self.known.retain(|u| u.identity != user.identity),
            None => self.unknown = false,
        }
    }

    /// Whether anyone is left, after forgetting those that ended.
    pub(super) fn any(&mut self) -> bool {
        self.known.retain(User::alive);
        self.unknown || !self.known.is_empty()
    }

    pub(super) fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = self.known.iter().map(|u| u.name.clone()).collect();
        if self.unknown {
            names.push("a shell outside a session".into());
        }
        names
    }
}

/// Which document each user saw last. Sessions share the current tab, so one
/// can move it while another still means the page before.
#[derive(Default)]
pub(super) struct Turns {
    seen: Vec<(Option<User>, (String, String))>,
    last: Option<User>,
}

fn same(a: Option<&User>, b: Option<&User>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.is(b),
        (None, None) => true,
        _ => false,
    }
}

impl Turns {
    /// Who moved the page away from what this user saw last. Says so once.
    pub(super) fn moved(&mut self, user: Option<&User>, now: &(String, String)) -> Option<String> {
        let mine = self.seen.iter_mut().find(|(u, _)| same(u.as_ref(), user))?;
        if mine.1 == *now || same(self.last.as_ref(), user) {
            return None;
        }
        mine.1 = now.clone();
        Some(match std::mem::replace(&mut self.last, user.cloned()) {
            Some(other) => other.name,
            None => "a shell outside a session".into(),
        })
    }

    pub(super) fn took(&mut self, user: Option<User>, now: (String, String)) {
        self.seen.retain(|(u, _)| {
            !same(u.as_ref(), user.as_ref()) && u.as_ref().is_none_or(User::alive)
        });
        self.last = user.clone();
        self.seen.push((user, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_hears_once_that_another_moved_the_page() {
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let guest = User::process(child.id(), "#1 guest".into());
        let host = User::process(std::process::id(), "#2 host".into());
        let at = |s: &str| ("tab".to_owned(), s.to_owned());
        let mut turns = Turns::default();
        assert_eq!(turns.moved(host.as_ref(), &at("a")), None);
        turns.took(host.clone(), at("a"));
        // The page moved on by itself.
        assert_eq!(turns.moved(host.as_ref(), &at("b")), None);
        turns.took(host.clone(), at("b"));
        turns.took(guest.clone(), at("b"));
        assert_eq!(turns.moved(host.as_ref(), &at("b")), None);
        turns.took(guest.clone(), at("c"));
        assert_eq!(
            turns.moved(host.as_ref(), &at("c")).as_deref(),
            Some("#1 guest")
        );
        assert_eq!(turns.moved(host.as_ref(), &at("c")), None);
        assert_eq!(turns.moved(guest.as_ref(), &at("c")), None);
        drop(child.stdin.take());
        child.wait().unwrap();
    }
    use std::process::{Command, Stdio};

    #[test]
    fn a_browser_is_free_once_its_last_user_ends() {
        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let guest = User::process(child.id(), "#1 guest".into()).unwrap();
        let host = User::process(std::process::id(), "#2 host".into()).unwrap();
        let mut users = Users::default();
        assert!(!users.any());
        users.add(Some(guest.clone()));
        users.add(Some(guest));
        users.add(Some(host.clone()));
        assert_eq!(users.names(), ["#1 guest", "#2 host"]);
        users.remove(Some(&host));
        assert!(users.any());
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(!users.any());
        users.add(None);
        assert!(users.any());
        users.remove(None);
        assert!(!users.any());
    }
}
