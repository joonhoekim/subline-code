//! What the pages of past conversations show and ask for. The index grows
//! while one of them is on screen and rests otherwise.
use super::{
    WORDS, dir,
    files::Roots,
    price::Prices,
    query::{self, Filter, Found, Group, Sum},
    store::{self, Store},
    update::{self, Outcome, Progress, TEXT},
};
use crate::{
    App, Page,
    background::{Job, Pace},
    settings::Preferences,
    sync::panes,
    transcript::Kind,
    viewport::Viewport,
    widgets::TextField,
};
use std::{
    cmp::Ordering as Order,
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Matches in the list. More words narrow it down better than a longer list.
pub const LIMIT: usize = 200;
const PAUSE: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    #[default]
    Any,
    Today,
    Week,
    Month,
    Quarter,
    Year,
}

impl Span {
    const ALL: [Self; 6] = [
        Self::Any,
        Self::Today,
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::Year,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Any => "Any time",
            Self::Today => "Today",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "90 days",
            Self::Year => "365 days",
        }
    }

    fn since(self) -> Option<u64> {
        let days = match self {
            Self::Any => return None,
            Self::Today => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
            Self::Year => 365,
        };
        Some(days_ago(days))
    }
}

/// The start of the first of so many days, with today as the last one.
pub fn days_ago(days: i64) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().as_millis() as i64;
    let zone = jiff::tz::TimeZone::system();
    let stamp = jiff::Timestamp::from_millisecond(now).unwrap_or_default();
    let today = zone.to_datetime(stamp).date();
    let first = today.checked_sub(jiff::Span::new().days(days.clamp(1, 100_000) - 1));
    first
        .and_then(|day| zone.to_timestamp(day.at(0, 0, 0, 0)))
        .map_or(0, |t| t.as_millisecond().max(0) as u64)
}

/// The choice after this one, or before it.
fn turn<T: Copy + PartialEq>(all: &[T], now: T, delta: i32) -> T {
    let at = all.iter().position(|x| *x == now).unwrap_or(0) as i32;
    all[(at + delta).rem_euclid(all.len() as i32) as usize]
}

/// What both pages leave out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Narrow {
    /// Only the project of the worktree, wherever that is now.
    pub here: bool,
    pub agent: Option<Kind>,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Project,
    Agent,
    Time,
}

impl Narrow {
    pub fn change(&mut self, part: Part) {
        match part {
            Part::Project => self.here = !self.here,
            Part::Agent => {
                let mut all = vec![None];
                all.extend(Kind::ALL.map(Some));
                self.agent = turn(&all, self.agent, 1);
            }
            Part::Time => self.span = turn(&Span::ALL, self.span, 1),
        }
    }

    fn question(&self, app: &App) -> Asked {
        let project = &app.current().tree.project;
        Asked {
            project: self.here.then(|| project.clone()),
            agent: self.agent,
            span: self.span,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    project: Option<PathBuf>,
    agent: Option<Kind>,
    span: Span,
}

impl Asked {
    fn filter(self) -> Filter {
        Filter {
            agent: self.agent,
            project: self.project,
            since: self.span.since(),
            until: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum By {
    #[default]
    Day,
    Project,
    Agent,
    Model,
}

impl By {
    pub const ALL: [Self; 4] = [Self::Day, Self::Project, Self::Agent, Self::Model];

    pub fn name(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::Project => "Project",
            Self::Agent => "Agent",
            Self::Model => "Model",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|by| by.name().eq_ignore_ascii_case(name))
    }

    fn of(self, group: &Group) -> &str {
        match self {
            Self::Day => &group.day,
            Self::Project => &group.project,
            Self::Agent => &group.agent,
            Self::Model => &group.model,
        }
    }
}

/// One row for each day, newest first, or for each of the others with the
/// largest first.
pub fn arrange(groups: &BTreeMap<Group, Sum>, by: By) -> Vec<(String, Sum)> {
    let mut all: BTreeMap<&str, Sum> = BTreeMap::new();
    for (group, sum) in groups {
        all.entry(by.of(group)).or_default().add(sum);
    }
    let mut rows: Vec<_> = all.into_iter().map(|(n, s)| (n.to_owned(), s)).collect();
    if by == By::Day {
        rows.reverse();
    } else {
        let size = |s: &Sum| s.tokens.read() + s.tokens.output;
        rows.sort_by(|(_, a), (_, b)| {
            let cost = b.cost.partial_cmp(&a.cost).unwrap_or(Order::Equal);
            cost.then_with(|| size(b).cmp(&size(a)))
        });
    }
    rows
}

pub fn total(groups: &BTreeMap<Group, Sum>) -> Sum {
    let mut sum = Sum::default();
    groups.values().for_each(|s| sum.add(s));
    sum
}

/// The models without a price, the most used first.
pub fn unpriced(groups: &BTreeMap<Group, Sum>) -> Vec<String> {
    let mut all: BTreeMap<&str, u64> = BTreeMap::new();
    for (group, sum) in groups.iter().filter(|(_, s)| s.unpriced > 0) {
        *all.entry(&group.model).or_default() += sum.unpriced;
    }
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let name = |(n, _): (&str, u64)| if n.is_empty() { "unnamed" } else { n }.to_owned();
    all.into_iter().map(name).collect()
}

#[derive(Debug)]
pub struct Counted {
    pub groups: BTreeMap<Group, Sum>,
    /// Whose prices they are, with the date.
    pub prices: String,
}

/// An answer, what it answers and how much of the index there was then.
struct Answer<Q, A> {
    question: Q,
    parts: u64,
    result: Result<A, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    words: String,
    asked: Asked,
}

#[derive(Default)]
pub struct Past {
    pub query: TextField,
    /// The list has the keyboard instead of the words.
    pub in_list: bool,
    pub narrow: Narrow,
    pub index: usize,
    pub view: Viewport,
    changed: Option<Instant>,
    found: Option<Answer<Words, Found>>,
    pub by: By,
    pub tokens_top: usize,
    counted: Option<Answer<Asked, Counted>>,
    pub progress: Arc<Progress>,
    /// Why the index could not be brought up to date.
    pub trouble: Option<String>,
    /// The last update came to its end.
    pub complete: bool,
    /// Whether the index that was not wanted any more is deleted.
    cleaned: bool,
    /// The user did something on a page here. One that is only open again
    /// after a start, or after the index was deleted, reads no records.
    asked: bool,
    /// There was an index after the last update.
    built: bool,
}

impl Past {
    pub fn found(&self) -> Option<Result<&Found, &String>> {
        self.found.as_ref().map(|a| a.result.as_ref())
    }

    pub fn counted(&self) -> Option<Result<&Counted, &String>> {
        self.counted.as_ref().map(|a| a.result.as_ref())
    }

    /// Whether the list answers what the field says now.
    pub fn answers(&self) -> bool {
        self.found
            .as_ref()
            .is_some_and(|a| a.question.words == *self.query)
    }

    pub fn ask(&mut self) {
        self.asked = true;
    }

    /// Whether the pages wait for the user before they read records.
    pub fn rests(&self) -> bool {
        !self.asked
    }

    pub fn change(&mut self) {
        self.ask();
        self.changed = Some(Instant::now());
        self.index = 0;
        self.view.follow();
    }

    /// Rows of the list: matches, or conversations without words to find.
    pub fn count(&self) -> usize {
        match self.found() {
            Some(Ok(found)) if found.hits.is_empty() => found.conversations.len(),
            Some(Ok(found)) => found.hits.len(),
            _ => 0,
        }
    }
}

fn shows(app: &App, wanted: &Page) -> bool {
    app.trees.get(app.selected).is_some() && panes(app).any(|(_, page)| page == wanted)
}

fn searches(app: &App) -> bool {
    app.preferences.on(&WORDS) && shows(app, &Page::Past)
}

impl App {
    /// Whether a page needs the index now.
    fn needs_index(&self) -> bool {
        self.past.asked && (searches(self) || shows(self, &Page::Tokens))
    }

    /// An update ends as soon as nobody looks at it.
    pub fn poll_past(&self) {
        let wrong = self.past.progress.words.load(Ordering::Relaxed) != self.preferences.on(&WORDS);
        if self.past.progress.runs() && (wrong || !self.needs_index()) {
            self.past.progress.stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Brings the index up to date, or deletes it when it is not wanted.
pub struct UpdateJob {
    words: bool,
    needed: bool,
    shared: bool,
    built: bool,
    progress: Arc<Progress>,
}

impl Job for UpdateJob {
    type Reply = (bool, Result<Outcome, String>);
    const PACE: Pace = Pace {
        least: Duration::from_secs(2),
        most: Duration::from_secs(16),
    };

    fn visible(app: &App) -> Option<Self> {
        let (words, needed) = (app.preferences.on(&WORDS), app.needs_index());
        if !needed && (words || app.past.cleaned) {
            return None;
        }
        app.past.progress.start(words);
        Some(Self {
            words,
            needed,
            shared: app.shared,
            built: app.past.built,
            progress: app.past.progress.clone(),
        })
    }

    fn urgent(app: &App) -> bool {
        // The first look at a page should not wait for the pace of the last.
        let past = &app.past;
        let first = past.complete || !past.built && past.trouble.is_none();
        past.asked && first && past.found.is_none() && searches(app)
    }

    fn read(self) -> Self::Reply {
        let words =
            self.words && (!self.shared || Preferences::load().is_ok_and(|saved| saved.on(&WORDS)));
        let work = || {
            let dir = dir()?;
            if self.built && !store::exists(&dir) {
                // The user deleted it elsewhere and does not want it back yet.
                return Ok(Outcome::Deleted);
            }
            if !words && store::has_words(&dir) {
                store::clear(&dir)?;
            }
            if !self.needed {
                return Ok(Outcome::Deleted);
            }
            update::update(&dir, words, &Roots::here(), TEXT, &self.progress)
        };
        let result = work();
        self.progress.end();
        (words, result.map_err(|e: anyhow::Error| format!("{e:#}")))
    }

    fn apply((words, result): Self::Reply, app: &mut App) -> bool {
        let past = &mut app.past;
        past.cleaned = !words && result.is_ok();
        let deleted = matches!(result, Ok(Outcome::Deleted));
        if deleted {
            (past.asked, past.counted) = (false, None);
        }
        if !words || deleted {
            past.found = None;
        }
        past.built =
            !deleted && (past.built || matches!(result, Ok(Outcome::Done(_) | Outcome::Stopped)));
        let trouble = result.as_ref().err().cloned();
        let complete = matches!(result, Ok(Outcome::Done(_)));
        let changed = deleted
            || trouble != past.trouble
            || complete != past.complete
            || matches!(result, Ok(Outcome::Done(true)));
        (past.trouble, past.complete) = (trouble, complete);
        changed
    }
}

const ASK: Pace = Pace::fixed(Duration::from_millis(700));

pub struct SearchJob(Words, u64);

fn wanted(app: &App) -> Words {
    Words {
        words: app.past.query.to_string(),
        asked: app.past.narrow.question(app),
    }
}

impl Job for SearchJob {
    type Reply = (Words, u64, Result<Found, String>);
    const PACE: Pace = ASK;

    fn visible(app: &App) -> Option<Self> {
        if !searches(app) || app.past.changed.is_some_and(|t| t.elapsed() < PAUSE) {
            return None;
        }
        let (question, parts) = (wanted(app), app.past.progress.parts());
        let old = app.past.found.as_ref();
        let known = old.is_some_and(|a| a.question == question && a.parts == parts);
        (!known).then_some(Self(question, parts))
    }

    fn urgent(app: &App) -> bool {
        let old = app.past.found.as_ref();
        searches(app) && old.is_none_or(|a| a.question != wanted(app))
    }

    fn read(self) -> Self::Reply {
        let Self(question, parts) = self;
        let search = || {
            let dir = dir()?;
            if !store::exists(&dir) {
                return Ok(Found::default());
            }
            let filter = question.asked.clone().filter();
            Store::with(&dir, true, |store| {
                query::search(store, &question.words, &filter, LIMIT)
            })
        };
        let result = search().map_err(|e: anyhow::Error| format!("{e:#}"));
        (question, parts, result)
    }

    fn apply((question, parts, result): Self::Reply, app: &mut App) -> bool {
        let past = &mut app.past;
        let selected = |past: &Past| {
            let Some(Ok(found)) = past.found() else {
                return None;
            };
            let hit = found.hits.get(past.index);
            let at = hit.map_or(past.index, |h| h.conversation);
            Some((found.conversations.get(at)?.path.clone(), hit.map(|h| h.at)))
        };
        let same = past.found.as_ref().is_some_and(|a| a.question == question);
        let old = selected(past).filter(|_| same && past.index > 0);
        let answer = Answer {
            question,
            parts,
            result,
        };
        past.found = Some(answer);
        // New matches come in above the selected one.
        let count = past.count();
        if old.is_some() {
            let before = past.index;
            let found = (0..count).find(|&i| {
                past.index = i;
                selected(past) == old
            });
            past.index = found.unwrap_or(before);
        }
        past.index = past.index.min(count.saturating_sub(1));
        true
    }
}

pub struct TokensJob(Asked, u64);

impl Job for TokensJob {
    type Reply = (Asked, u64, Result<Counted, String>);
    const PACE: Pace = ASK;

    fn visible(app: &App) -> Option<Self> {
        if !shows(app, &Page::Tokens) {
            return None;
        }
        let (question, parts) = (app.past.narrow.question(app), app.past.progress.parts());
        let old = app.past.counted.as_ref();
        let known = old.is_some_and(|a| a.question == question && a.parts == parts);
        (!known).then_some(Self(question, parts))
    }

    fn urgent(app: &App) -> bool {
        let old = app.past.counted.as_ref();
        shows(app, &Page::Tokens) && old.is_none_or(|a| a.question != app.past.narrow.question(app))
    }

    fn read(self) -> Self::Reply {
        let Self(question, parts) = self;
        let count = || {
            let prices = Prices::load().map_err(anyhow::Error::msg)?;
            let dir = dir()?;
            let groups = if store::exists(&dir) {
                // Whichever index there is has the tokens.
                let words = store::has_words(&dir);
                let filter = question.clone().filter();
                Store::with(&dir, words, |store| query::tokens(store, &filter, &prices))?
            } else {
                BTreeMap::new()
            };
            Ok(Counted {
                groups,
                prices: prices.about(),
            })
        };
        let result = count().map_err(|e: anyhow::Error| format!("{e:#}"));
        (question, parts, result)
    }

    fn apply((question, parts, result): Self::Reply, app: &mut App) -> bool {
        app.past.counted = Some(Answer {
            question,
            parts,
            result,
        });
        true
    }
}

#[cfg(test)]
mod tests;
