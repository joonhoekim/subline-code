//! Lists of issues by project and the issues that are open in tabs.
use crate::{
    App, Page,
    background::{Job, Pace},
    ui::document::Document,
    widgets::List,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use subline_forge::{Client, Issue, Problem, Repo, clock, issue::Query};

/// Seconds between requests while a page is on screen.
const LEAST: u64 = 120;
const MOST: u64 = 1800;

/// When to ask again.
#[derive(Clone, Copy, Debug, Default)]
pub struct Schedule {
    due: u64,
    idle: u64,
}

impl Schedule {
    fn answered(&mut self, changed: bool, problem: Option<&Problem>, now: u64) {
        self.answered_from(None, changed, problem, now);
    }

    /// `soon` is a shorter time to begin with, while news is on its way.
    pub fn answered_from(
        &mut self,
        soon: Option<u64>,
        changed: bool,
        problem: Option<&Problem>,
        now: u64,
    ) {
        let (least, most) = soon.map_or((LEAST, MOST), |soon| (soon, LEAST));
        self.idle = if changed {
            least
        } else {
            (self.idle * 2).clamp(least, most)
        };
        self.due = now + self.idle;
        if let Some(Problem::RateLimit { until, .. }) = problem {
            self.due = until.unwrap_or(now + MOST).max(self.due);
        }
    }

    pub fn is_due(&self, now: u64) -> bool {
        self.due <= now
    }

    /// Something else is wanted, so the old answer says nothing.
    pub fn restart(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
pub struct Listing {
    pub query: Query,
    /// The search as it was typed.
    pub typed: String,
    pub rows: Vec<Issue>,
    pub list: List,
    pub repo: Option<Repo>,
    pub checked: Option<u64>,
    pub problem: Option<Problem>,
    pub schedule: Schedule,
}

impl Listing {
    /// Show something else. The rows stay until the answer arrives.
    pub fn ask(&mut self, change: impl FnOnce(&mut Query)) {
        let old = self.query.clone();
        change(&mut self.query);
        if self.query != old {
            self.checked = None;
            self.problem = None;
            self.list.reset(0);
            self.schedule.restart();
        }
    }
}

#[derive(Default)]
pub struct Detail {
    pub issue: Option<Issue>,
    pub repo: Option<Repo>,
    pub checked: Option<u64>,
    pub problem: Option<Problem>,
    pub schedule: Schedule,
    /// The text wrapped for a width, because a long discussion takes a while.
    pub wrapped: RefCell<Option<(u16, Document)>>,
}

type Key = (PathBuf, u64);

#[derive(Default)]
pub struct Issues {
    pub lists: HashMap<PathBuf, Listing>,
    pub details: HashMap<Key, Detail>,
}

impl Issues {
    pub fn refresh(&mut self) {
        let lists = self.lists.values_mut().map(|l| &mut l.schedule);
        let details = self.details.values_mut().map(|d| &mut d.schedule);
        lists.chain(details).for_each(Schedule::restart);
    }

    pub fn list(&mut self, project: &Path) -> &mut Listing {
        self.lists.entry(project.to_owned()).or_default()
    }
}

enum What {
    List(Box<Query>),
    One(u64),
}

pub struct IssueJob {
    project: PathBuf,
    root: PathBuf,
    what: What,
}

type Answered<T> = Result<(Repo, T), Problem>;

pub enum IssueUpdate {
    List(PathBuf, Box<Query>, Answered<Vec<Issue>>),
    One(Key, Box<Answered<Issue>>),
}

impl Job for IssueJob {
    type Reply = IssueUpdate;
    const PACE: Pace = Pace::fixed(Duration::from_millis(200));

    fn visible(app: &App) -> Option<Self> {
        let w = app.trees.get(app.selected)?;
        let now = clock::now();
        let project = &w.tree.project;
        let state = &app.forge.issues;
        let mut panes = app.layout.geometry.panes.iter();
        let what = panes.find_map(|pane| match w.tabs.get(pane.tab)?.page {
            Page::Issues => {
                let list = state.lists.get(project);
                let due = list.is_none_or(|l| l.schedule.due <= now);
                let query = list.map(|l| l.query.clone()).unwrap_or_default();
                due.then(|| What::List(Box::new(query)))
            }
            Page::Issue(number) => {
                let detail = state.details.get(&(project.clone(), number));
                let due = detail.is_none_or(|d| d.schedule.due <= now);
                due.then_some(What::One(number))
            }
            _ => None,
        })?;
        Some(Self {
            project: project.clone(),
            root: w.tree.root.clone(),
            what,
        })
    }

    fn read(self) -> IssueUpdate {
        let client = super::client(&self.root).and_then(Client::settle);
        match self.what {
            What::List(query) => {
                let answer = client.and_then(|c| Ok((c.repo.clone(), c.issues(&query)?)));
                IssueUpdate::List(self.project, query, answer)
            }
            What::One(number) => {
                let answer = client.and_then(|c| Ok((c.repo.clone(), c.issue(number)?)));
                IssueUpdate::One((self.project, number), Box::new(answer))
            }
        }
    }

    fn apply(reply: IssueUpdate, app: &mut App) -> bool {
        app.forge.issues.apply(reply, clock::now())
    }
}

impl Issues {
    fn apply(&mut self, reply: IssueUpdate, now: u64) -> bool {
        match reply {
            IssueUpdate::List(project, query, answer) => {
                let list = self.list(&project);
                if list.query != *query {
                    return false;
                }
                let first = list.checked.is_none();
                let changed = match answer {
                    Ok((repo, rows)) => {
                        let changed = first || list.rows != rows || list.problem.is_some();
                        // Keep the selected issue when others appear above it.
                        let selected = list.rows.get(list.list.index).map(|i| i.number);
                        let at = rows.iter().position(|i| Some(i.number) == selected);
                        list.list.index = at.unwrap_or(list.list.index);
                        list.list.index = list.list.index.min(rows.len().saturating_sub(1));
                        list.rows = rows;
                        list.repo = Some(repo);
                        list.checked = Some(now);
                        list.problem = None;
                        changed
                    }
                    Err(problem) => {
                        let changed = list.problem.as_ref() != Some(&problem);
                        list.problem = Some(problem);
                        changed
                    }
                };
                list.schedule.answered(changed, list.problem.as_ref(), now);
                changed
            }
            IssueUpdate::One(key, answer) => {
                let detail = self.details.entry(key).or_default();
                let changed = match *answer {
                    Ok((repo, issue)) => {
                        let changed =
                            detail.issue.as_ref() != Some(&issue) || detail.problem.is_some();
                        if changed {
                            detail.wrapped.take();
                        }
                        detail.issue = Some(issue);
                        detail.repo = Some(repo);
                        detail.checked = Some(now);
                        detail.problem = None;
                        changed
                    }
                    Err(problem) => {
                        let changed = detail.problem.as_ref() != Some(&problem);
                        detail.problem = Some(problem);
                        detail.wrapped.take();
                        changed
                    }
                };
                detail
                    .schedule
                    .answered(changed, detail.problem.as_ref(), now);
                changed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(number: u64) -> Issue {
        Issue {
            number,
            title: format!("Issue {number}"),
            url: format!("https://github.com/o/r/issues/{number}"),
            open: true,
            author: "ann".into(),
            labels: vec![],
            assignees: vec![],
            updated: 0,
            body: String::new(),
            comments: vec![],
            more_comments: false,
        }
    }

    fn answer(query: &Query, numbers: &[u64]) -> IssueUpdate {
        let repo = Repo {
            kind: subline_forge::Kind::GitHub,
            host: "github.com".into(),
            path: "o/r".into(),
        };
        let rows = numbers.iter().map(|n| issue(*n)).collect();
        IssueUpdate::List("/p".into(), Box::new(query.clone()), Ok((repo, rows)))
    }

    #[test]
    fn a_refresh_keeps_the_selection_and_late_answers_are_dropped() {
        let mut issues = Issues::default();
        let open = Query::default();
        let project = Path::new("/p");
        assert!(issues.apply(answer(&open, &[3, 2, 1]), 100));
        issues.list(project).list.select(1);
        assert!(!issues.apply(answer(&open, &[3, 2, 1]), 200));
        assert_eq!(issues.list(project).schedule.due, 200 + 2 * LEAST);
        assert!(issues.apply(answer(&open, &[4, 3, 2, 1]), 500));
        assert_eq!(issues.list(project).list.index, 2);
        assert_eq!(issues.list(project).schedule.due, 500 + LEAST);
        let list = issues.list(project);
        list.ask(|q| q.words = "crash".into());
        assert_eq!((list.schedule.due, list.list.index), (0, 0));
        assert_eq!(list.rows.len(), 4, "the old rows stay until the answer");
        assert!(!issues.apply(answer(&open, &[9]), 600));
        let limit = Problem::RateLimit {
            host: "github.com".into(),
            until: Some(9000),
        };
        let query = issues.list(project).query.clone();
        let failed = IssueUpdate::List(project.into(), Box::new(query), Err(limit));
        assert!(issues.apply(failed, 700));
        let list = issues.list(project);
        assert_eq!((list.schedule.due, list.rows.len()), (9000, 4));
    }
}
