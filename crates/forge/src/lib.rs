//! Issues and pull requests of the service that hosts a repository, read with
//! the user's own `gh` and `glab`. Those programs hold the credentials. This
//! crate never sees a token and changes nothing on the service.
//!
//! "Pull request" also stands for a GitLab merge request in names and types.
pub mod change;
pub mod clock;
mod github;
mod gitlab;
pub mod issue;
pub mod link;
pub mod local;
pub mod problem;
pub mod remote;
pub mod run;
pub mod status;
pub mod text;
pub mod watch;

pub use change::Change;
pub use issue::Issue;
pub use link::{Link, Reference};
pub use local::Local;
pub use problem::Problem;
pub use remote::{Kind, Repo};
pub use run::Programs;

use std::{
    collections::HashMap,
    path::Path,
    sync::{LazyLock, Mutex},
};

/// A repository on a service, and the programs that reach it.
#[derive(Clone, Debug)]
pub struct Client {
    pub repo: Repo,
    /// The user chose this repository with a remote named `upstream` or with
    /// `gh repo set-default`. Otherwise a fork stands for its parent.
    pub explicit: bool,
    pub programs: Programs,
}

/// What to look up in one request.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    /// Pull requests from a branch of this name.
    Branch(String),
    /// One pull request, possibly of another repository on the same host.
    Number { repo: String, number: u64 },
}

/// What a number stands for.
#[derive(Clone, Debug)]
pub enum Item {
    Issue(Box<Issue>),
    Pull(Box<Change>),
}

#[derive(Debug, Default)]
pub struct Answers {
    /// The candidates for each `Want`, the newest first.
    pub changes: Vec<Vec<Change>>,
    /// Requests left and when the count starts over, if the service says so.
    pub remaining: Option<(u64, u64)>,
    /// What the service calls the repository now. A remote can still have the
    /// name from before a change.
    pub name: Option<String>,
}

type Parents = Mutex<HashMap<(String, String), String>>;

/// A fork stays a fork, so each is looked up once.
static PARENTS: LazyLock<Parents> = LazyLock::new(Default::default);

impl Client {
    /// The repository a checkout belongs to. Works without the network for
    /// the public hosts and for hosts named after their service.
    pub fn open(root: &Path, programs: &Programs) -> Result<Self, Problem> {
        Local::read(root)?.client(programs)
    }

    /// Follow a fork to its parent, where issues and pull requests live, and a
    /// repository that was renamed to its new name.
    pub fn settle(mut self) -> Result<Self, Problem> {
        if self.explicit {
            return Ok(self);
        }
        let key = (self.repo.host.clone(), self.repo.path.clone());
        let known = PARENTS.lock().unwrap().get(&key).cloned();
        let path = match known {
            Some(path) => path,
            None => {
                let parent = match self.repo.kind {
                    Kind::GitHub => github::parent(&self)?,
                    Kind::GitLab => gitlab::parent(&self)?,
                };
                let path = parent.unwrap_or_else(|| self.repo.path.clone());
                PARENTS.lock().unwrap().insert(key, path.clone());
                path
            }
        };
        self.repo.path = path;
        self.explicit = true;
        Ok(self)
    }

    /// Look a fork up again, to learn what a request says now.
    fn forget(&self) {
        let key = (self.repo.host.clone(), self.repo.path.clone());
        PARENTS.lock().unwrap().remove(&key);
    }

    /// The same programs and host for another repository.
    pub fn at(&self, path: &str) -> Self {
        let mut client = self.clone();
        client.repo.path = path.to_owned();
        client.explicit = true;
        client
    }

    pub fn issues(&self, query: &issue::Query) -> Result<Vec<Issue>, Problem> {
        match self.repo.kind {
            Kind::GitHub => github::issues(self, query),
            Kind::GitLab => gitlab::issues(self, query),
        }
    }

    /// An issue with its comments.
    pub fn issue(&self, number: u64) -> Result<Issue, Problem> {
        match self.repo.kind {
            Kind::GitHub => github::issue(self, number),
            Kind::GitLab => gitlab::issue(self, number),
        }
    }

    /// Pull requests for many branches and numbers at once.
    pub fn changes(&self, wants: &[Want]) -> Result<Answers, Problem> {
        match self.repo.kind {
            Kind::GitHub => github::changes(self, wants),
            Kind::GitLab => gitlab::changes(self, wants),
        }
    }

    /// What `reference` names, without its comments.
    pub fn item(&self, reference: &Reference) -> Result<Item, Problem> {
        match self.repo.kind {
            Kind::GitHub => github::item(self, reference),
            Kind::GitLab => gitlab::item(self, reference),
        }
    }

    /// A pull request with its conversation, back to `since` in seconds.
    pub fn conversation(&self, number: u64, since: u64) -> Result<watch::Snapshot, Problem> {
        match self.repo.kind {
            Kind::GitHub => github::conversation(self, number, since),
            Kind::GitLab => gitlab::conversation(self, number, since),
        }
    }
}
