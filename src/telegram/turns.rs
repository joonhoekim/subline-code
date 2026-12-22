//! One message for what an agent was asked to do from the phone. It is changed
//! while the agent works, and takes a button that stops it.
use super::account::{Account, Accounts, Live};
use crate::{
    sessions::{self, clean},
    tasks::{
        age, now_ms,
        observe::{Doing, doing, hooked},
        place, stop_agent,
    },
    typing,
};
use anyhow::{Context, Result};
use subline_connectors::{
    Failure,
    telegram::{Bot, Button},
};
use subline_core::Place;
use subline_terminal_proto::SessionInfo;

/// Rest that lasts this long is the end. Between two messages of a queue an
/// agent rests for a moment.
const REST_MS: u64 = 3_000;
/// Two changes of a message are at least this far apart.
const APART_MS: u64 = 5_000;
/// An agent that did not begin by then will not, or it does not report it.
const BEGINS_MS: u64 = 3 * 60_000;
/// After this long the end is told in a new message, as a changed one makes no
/// sound.
const LONG_MS: u64 = 60_000;
const FOLLOW_MS: u64 = 24 * 60 * 60_000;
/// How long the session service may be away, as while it restarts.
const AWAY_MS: u64 = 60_000;

pub struct Turn {
    /// Another bot numbers its messages anew.
    bot: String,
    chat: i64,
    message: i64,
    place: Place,
    name: String,
    /// What the message said at first.
    head: String,
    since_ms: u64,
    /// When the agent took this line, as its hook told.
    taken: Option<u64>,
    shown: String,
    shown_ms: u64,
    /// The word in the data of the button that is there now.
    button: Option<String>,
}

/// What the message says of the agent.
#[derive(Debug, PartialEq)]
enum Look {
    /// Nothing yet.
    Quiet,
    Works {
        stops: bool,
    },
    Waits,
    /// Nothing more comes, for this reason.
    Over(&'static str),
}

/// The agent took something else, which this message does not speak of.
const OTHER: &str = "It was given something else since then.";
const UNKNOWN: &str = "";

impl Turn {
    fn another(&self, s: &SessionInfo) -> bool {
        self.taken.is_some() && s.taken_ms > self.taken
    }

    fn look(&mut self, s: Option<&SessionInfo>, now: u64) -> Look {
        let Some(s) = s.filter(|s| s.ended.is_none()) else {
            return Look::Over("Its session ended");
        };
        if self.taken.is_none() {
            self.taken = s.taken_ms.filter(|ms| *ms >= self.since_ms);
        }
        if self.another(s) {
            return Look::Over(OTHER);
        }
        let begins = now.saturating_sub(self.since_ms) < BEGINS_MS;
        if !hooked(s) {
            return if begins {
                Look::Quiet
            } else {
                Look::Over(UNKNOWN)
            };
        }
        let program = s.program.as_deref().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default();
        let (state, changed) = doing(s, program, now);
        let rests = now.saturating_sub(changed) >= REST_MS;
        match state {
            Doing::Busy => Look::Works {
                // Until it took the line, it may work on something else.
                stops: self.taken.is_some() && typing::stops(program),
            },
            Doing::Waiting => Look::Waits,
            // From before the line was typed.
            _ if changed < self.since_ms && begins => Look::Quiet,
            _ if changed < self.since_ms => Look::Over(UNKNOWN),
            _ if !rests => Look::Quiet,
            Doing::Error => Look::Over("It stopped on an error"),
            _ => Look::Over("Done"),
        }
    }

    fn after(&self, now: u64) -> u64 {
        now.saturating_sub(self.since_ms)
    }

    /// The message with this last line.
    fn text(&self, line: &str) -> String {
        match line {
            "" => self.head.clone(),
            line => format!("{}\n\n{line}", self.head),
        }
    }

    fn over(&self, why: &str, now: u64) -> String {
        match why {
            OTHER | UNKNOWN => self.text(why),
            why => self.text(&format!("{why}, after {}.", age(self.after(now)))),
        }
    }

    fn put(&mut self, api: &Bot, text: String, stop: bool, now: u64) -> Result<()> {
        let button = match stop {
            true => Some(match self.button.take() {
                Some(word) => word,
                None => subline_core::random_key()?.chars().take(32).collect(),
            }),
            false => None,
        };
        let buttons = button.iter().map(|word| Button {
            label: "Stop".into(),
            data: format!("{word}:stop"),
        });
        let buttons: Vec<_> = buttons.collect();
        let done = api.edit(self.chat, self.message, &text, &buttons);
        self.button = button;
        // Until it arrived nobody knows what the phone shows, so that the next
        // look tries again, also when only the button is new.
        self.shown.clear();
        done?;
        (self.shown, self.shown_ms) = (text, now);
        Ok(())
    }
}

/// How long it has worked, in steps that grow, so that a message about a long
/// turn does not change all the time.
fn so_far(ms: u64) -> Option<String> {
    let minutes = ms / 60_000;
    let step = match minutes {
        0 => return None,
        1..10 => 1,
        10..60 => 5,
        _ => 30,
    };
    Some(age(minutes / step * step * 60_000))
}

/// What is followed now.
#[derive(Default)]
pub struct Turns {
    all: Vec<Turn>,
    away_since: Option<u64>,
    /// Whether what an earlier server followed was let go.
    begun: bool,
}

/// The agent that was given something.
pub struct Given {
    pub place: Place,
    pub name: String,
    pub since_ms: u64,
}

impl Turns {
    /// Send `head` and keep it up to date from now on.
    pub fn follow(
        &mut self,
        accounts: &Accounts,
        account: &Account,
        chat: i64,
        head: String,
        given: Given,
    ) -> Result<()> {
        if let Err(e) = self.begin(accounts, account) {
            eprintln!("slc telegram: {}", clean(&e.to_string()));
        }
        let now = now_ms();
        // The older message about the same agent would tell of this work too.
        for turn in self.all.iter_mut().filter(|t| t.place == given.place) {
            let text = turn.over(OTHER, now);
            if let Err(e) = turn.put(&account.api(), text, false, now) {
                eprintln!("slc telegram: {}", clean(&e.to_string()));
            }
        }
        let message = account.api().send(chat, &head, &[])?;
        self.all.retain(|t| t.place != given.place);
        self.all.push(Turn {
            bot: account.bot.clone(),
            chat,
            message,
            place: given.place,
            name: given.name,
            shown: head.clone(),
            shown_ms: 0,
            head,
            since_ms: given.since_ms,
            taken: None,
            button: None,
        });
        self.save(accounts)
    }

    /// So that a server that starts again knows which messages to finish.
    fn save(&self, accounts: &Accounts) -> Result<()> {
        let live = self.all.iter().map(|t| Live {
            chat: t.chat,
            message: t.message,
            text: t.head.clone(),
        });
        let live = live.collect();
        accounts.edit(|a| {
            a.live = live;
            Ok(())
        })
    }

    /// Let go what an earlier server followed.
    fn begin(&mut self, accounts: &Accounts, account: &Account) -> Result<()> {
        if self.begun {
            return Ok(());
        }
        // Not one of this server's, which are kept in the same list.
        let own = |l: &&Live| self.follows(l.chat, l.message);
        for old in account.live.iter().filter(|l| !own(l)) {
            let text = format!("{}\n\nslc does not follow it any more.", old.text);
            told(account.api().edit(old.chat, old.message, &text, &[]))?;
        }
        self.begun = true;
        self.save(accounts)
    }

    /// Bring the messages up to date. An error is of the network.
    pub fn look(&mut self, accounts: &Accounts, account: &Account) -> Result<()> {
        self.begin(accounts, account)?;
        let count = self.all.len();
        self.all
            .retain(|t| t.bot == account.bot && account.paired(t.chat));
        if self.all.is_empty() && count == 0 {
            return Ok(());
        }
        let now = now_ms();
        let list = sessions::connect().and_then(|mut s| sessions::list(&mut s));
        let list = match list {
            Ok(list) => {
                self.away_since = None;
                list
            }
            Err(_) if now < *self.away_since.get_or_insert(now) + AWAY_MS => return Ok(()),
            Err(_) => vec![],
        };
        let api = account.api();
        let mut failed = None;
        let mut left = vec![];
        for mut turn in std::mem::take(&mut self.all) {
            let session = place::session(&list, &turn.place);
            match step(&mut turn, &api, session, now) {
                Ok(true) => {}
                Ok(false) => left.push(turn),
                Err(e) => {
                    failed = Some(e);
                    left.push(turn);
                }
            }
        }
        self.all = left;
        if self.all.len() != count {
            self.save(accounts)?;
        }
        failed.map_or(Ok(()), Err)
    }

    /// The turn whose button this is.
    pub fn pressed(&self, account: &Account, chat: i64, word: &str) -> Option<&str> {
        let turn = self.find(account, chat, word)?;
        Some(&self.all[turn].name)
    }

    pub fn follows(&self, chat: i64, message: i64) -> bool {
        let mut all = self.all.iter();
        all.any(|t| (t.chat, t.message) == (chat, message))
    }

    fn find(&self, account: &Account, chat: i64, word: &str) -> Option<usize> {
        let mut all = self.all.iter();
        all.position(|t| {
            (&t.bot, t.chat) == (&account.bot, chat) && t.button.as_deref() == Some(word)
        })
    }

    /// Stop that agent. The button is used up when it did, and when it did not
    /// a new one comes with the next look.
    pub fn stop(
        &mut self,
        accounts: &Accounts,
        account: &Account,
        chat: i64,
        word: &str,
    ) -> Result<()> {
        let i = self.find(account, chat, word);
        let i = i.context("this button is no longer valid")?;
        let turn = &mut self.all[i];
        turn.button = None;
        turn.shown.clear();
        turn.shown_ms = 0;
        stop_agent(&turn.place, |s| !turn.another(s))?;
        let mut turn = self.all.remove(i);
        let now = now_ms();
        let line = format!("You stopped it after {}.", age(turn.after(now)));
        let text = turn.text(&line);
        // It is stopped, whatever becomes of the message.
        if let Err(e) = turn.put(&account.api(), text, false, now) {
            eprintln!("slc telegram: {}", clean(&e.to_string()));
        }
        self.save(accounts)
    }
}

/// A message that is gone or cannot be changed is no reason to try again.
fn told(result: std::result::Result<(), Failure>) -> Result<()> {
    match result {
        Err(e) if !matches!(e, Failure::Refused(..)) => Err(e.into()),
        Err(e) => {
            eprintln!("slc telegram: {}", clean(&e.to_string()));
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// Whether nothing more is to be told of it.
fn step(turn: &mut Turn, api: &Bot, s: Option<&SessionInfo>, now: u64) -> Result<bool> {
    let long = turn.after(now) >= LONG_MS;
    let (text, stops, over) = match turn.look(s, now) {
        _ if turn.after(now) > FOLLOW_MS => (turn.text(UNKNOWN), false, Some(UNKNOWN)),
        Look::Quiet => return Ok(false),
        Look::Over(why) => (turn.over(why, now), false, Some(why)),
        Look::Works { stops } => {
            let line = match so_far(turn.after(now)) {
                Some(time) => format!("It works, for {time} so far."),
                None => "It works.".into(),
            };
            (turn.text(&line), stops, None)
        }
        Look::Waits => (turn.text("It waits for you."), false, None),
    };
    let same = turn.shown == text && turn.button.is_some() == stops;
    if over.is_none() && (same || now.saturating_sub(turn.shown_ms) < APART_MS) {
        return Ok(false);
    }
    if !same && let Err(e) = turn.put(api, text, stops, now) {
        return match e.downcast::<Failure>() {
            Ok(e) => told(Err(e)).map(|()| true),
            Err(e) => Err(e),
        };
    }
    if let Some(why) = over
        && long
        && !matches!(why, OTHER | UNKNOWN)
    {
        let time = age(turn.after(now));
        let text = format!("{}: {}, after {time}.", turn.name, why.to_lowercase());
        told(api.send(turn.chat, &text, &[]).map(drop))?;
    }
    Ok(over.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use subline_terminal_proto::{Activity, SessionId, Status, Teller, Telling};

    fn turn() -> Turn {
        Turn {
            bot: "b".into(),
            chat: 5,
            message: 1,
            place: Place {
                daemon: vec![],
                session: 1,
                process: String::new(),
            },
            name: "lead".into(),
            head: "Typed into lead.".into(),
            since_ms: 100_000,
            taken: None,
            shown: String::new(),
            shown_ms: 0,
            button: None,
        }
    }

    fn session(state: Activity, changed_ms: u64, taken_ms: u64) -> SessionInfo {
        SessionInfo {
            program: Some("claude".into()),
            status: Some(Status {
                state,
                note: String::new(),
                since_ms: changed_ms,
            }),
            told: Some(Telling {
                by: Teller::Hook,
                group: 1,
                changed_ms,
            }),
            taken_ms: Some(taken_ms),
            ..SessionInfo::named(SessionId(1), "lead")
        }
    }

    #[test]
    fn a_turn_ends_with_its_own_rest_and_not_with_an_earlier_one() {
        let mut t = turn();
        let mut look = |s: SessionInfo, now| t.look(Some(&s), now);
        let works = Look::Works { stops: true };
        assert_eq!(
            look(session(Activity::Idle, 50_000, 5), 101_000),
            Look::Quiet
        );
        assert_eq!(
            look(session(Activity::Busy, 101_000, 101_000), 102_000),
            works
        );
        assert_eq!(
            look(session(Activity::Waiting, 103_000, 101_000), 104_000),
            Look::Waits
        );
        // Rest of a moment, as between two messages.
        assert_eq!(
            look(session(Activity::Idle, 105_000, 101_000), 106_000),
            Look::Quiet
        );
        let rest = session(Activity::Idle, 105_000, 101_000);
        assert_eq!(look(rest, 109_000), Look::Over("Done"));
        // The user typed something at the computer.
        let other = session(Activity::Busy, 110_000, 110_000);
        assert_eq!(look(other, 111_000), Look::Over(OTHER));
        assert_eq!(turn().look(None, 0), Look::Over("Its session ended"));
        // It works on what it was given before, and a new one took nothing yet.
        for before in [0, 5] {
            let mut t = turn();
            let busy = session(Activity::Busy, 90_000, before);
            assert_eq!(t.look(Some(&busy), 101_000), Look::Works { stops: false });
            let own = session(Activity::Busy, 90_000, 102_000);
            assert_eq!(t.look(Some(&own), 103_000), Look::Works { stops: true });
        }
        let never = session(Activity::Idle, 50_000, 5);
        assert_eq!(
            turn().look(Some(&never), 100_000 + BEGINS_MS),
            Look::Over(UNKNOWN)
        );
    }

    #[test]
    fn a_button_that_did_not_arrive_is_sent_again() {
        // Nobody listens on the port of a listener that is gone.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", gone.local_addr().unwrap());
        drop(gone);
        let api = Bot::new("42:x", Some(&address));
        let mut t = turn();
        (t.shown, t.shown_ms) = (t.text("It works."), 101_000);
        let own = session(Activity::Busy, 90_000, 102_000);
        for now in [107_000, 108_000] {
            assert!(step(&mut t, &api, Some(&own), now).is_err());
        }
    }

    #[test]
    fn a_long_turn_changes_its_message_seldom() {
        let mut texts: Vec<_> = (0..180).map(|m| so_far(m * 60_000)).collect();
        texts.dedup();
        assert!(texts.len() < 26, "{texts:?}");
        assert_eq!(
            (so_far(59_000), so_far(17 * 60_000)),
            (None, Some(age(15 * 60_000)))
        );
    }
}
