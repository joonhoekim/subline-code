//! What a paired chat can ask for, and what comes of it.
use super::{
    account::{Account, Accounts},
    journal::{self, Entry},
};
use crate::{
    agents::{catalog, launcher},
    decisions::{Item, Question, Questions, Reply, Request, Verdict, requests::Watch},
    notify::place,
    projects,
    sessions::{self, agent_program, clean, display_name, is_workbench},
    tasks::{Whose, local_daemon, now_ms, place_at, short, tell_agent, whose},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Mutex,
};
use subline_connectors::{
    Failure,
    telegram::{Button, MESSAGE, Message, Press, pieces},
};
use subline_core::Store;
use subline_terminal_proto::{Activity, SessionInfo};

/// How long the buttons of a message work.
const OFFER_MS: u64 = 30 * 60 * 1000;
/// A line for a session, or the first instruction of an agent.
const TEXT: usize = 2000;
/// Messages for one request.
const PIECES: usize = 8;
/// An order that waited longer than this may not be wanted any more.
const LATE_S: u64 = 5 * 60;

const NO_DAEMON: &str = "no session service runs on the computer";

const HELP: &str = "/waiting  what waits for you
/sessions  sessions and what they do
/send NUMBER TEXT  type a line into an agent's session
/projects  where you can start an agent
/new NUMBER TEXT  start an agent there
Reply to a question to answer it in your own words.";

/// A message with buttons that still counts.
struct Offer {
    chat: i64,
    message: i64,
    item: Item,
    until_ms: u64,
}

#[derive(Default)]
struct Seen {
    questions: Vec<Question>,
    requests: Vec<Request>,
    told: HashSet<(u64, u64)>,
}

fn key(request: &Request) -> (u64, u64) {
    (request.pending.id, request.pending.since_ms)
}

pub struct Desk {
    pub accounts: Accounts,
    pub store: Questions,
    watch: Watch,
    seen: Mutex<Seen>,
    /// By the word in the data of the buttons.
    offers: Mutex<HashMap<String, Offer>>,
}

impl Desk {
    pub fn new(accounts: Accounts) -> Self {
        Self {
            store: Questions::at(&accounts.0),
            accounts,
            watch: Watch::start(),
            seen: Default::default(),
            offers: Default::default(),
        }
    }

    pub fn refresh(&self) -> Result<()> {
        let questions = self.store.read()?.questions;
        let mut seen = self.seen.lock().unwrap();
        seen.questions = questions;
        if let Some(requests) = self.watch.latest() {
            seen.requests = requests;
        }
        Ok(())
    }

    pub fn questions(&self) -> Vec<Question> {
        self.seen.lock().unwrap().questions.clone()
    }

    pub fn new_requests(&self) -> Vec<Request> {
        let mut seen = self.seen.lock().unwrap();
        let requests = seen.requests.clone();
        seen.told.retain(|k| requests.iter().any(|r| key(r) == *k));
        let new = requests
            .into_iter()
            .filter(|r| !seen.told.contains(&key(r)));
        new.collect()
    }

    pub fn told(&self, request: &Request) {
        self.seen.lock().unwrap().told.insert(key(request));
    }

    fn say(&self, account: &Account, chat: i64, text: &str) -> Result<()> {
        for piece in pieces(text) {
            account.api().send(chat, &piece, &[])?;
        }
        Ok(())
    }

    pub fn announce(&self, account: &Account, item: &Item) -> Result<()> {
        for chat in &account.chats {
            let Err(e) = self.show(account, chat.id, item) else {
                continue;
            };
            // A chat that blocked the bot must not keep it from the others.
            match e.downcast_ref::<Failure>() {
                Some(Failure::Refused(..)) => {
                    eprintln!("slc telegram: chat {}: {}", chat.id, clean(&e.to_string()));
                }
                _ => return Err(e),
            }
        }
        Ok(())
    }

    /// Send something that waits, with buttons where it can be answered here.
    fn show(&self, account: &Account, chat: i64, item: &Item) -> Result<()> {
        let at = place(item.root());
        let question = match item {
            Item::Question(question) => question,
            Item::Request(request) if account.permissions => {
                return self.show_request(account, chat, item, request);
            }
            // What the agent wants to do stays on the computer.
            Item::Request(_) => {
                let text = format!("{} waits for a permission in {at}.", item.asker());
                return self.say(account, chat, &text);
            }
        };
        let parts = item.parts();
        let mut text = format!("{}\n{at}\n\n{}\n", item.title(), parts[0].text.join("\n"));
        let nonce: String = subline_core::random_key()?.chars().take(32).collect();
        let mut buttons = vec![];
        for (i, option) in question.options.iter().enumerate() {
            let option = crate::decisions::body::visible(option);
            let mark = match question.recommended == Some(i) {
                true => " (recommended)",
                false => "",
            };
            text += &format!("\n{}. {option}{mark}", i + 1);
            buttons.push(Button {
                label: format!("{}. {}", i + 1, short(&option, 50)),
                data: format!("{nonce}:{i}"),
            });
        }
        text += "\nReply to this message to answer in your own words.";
        buttons.push(Button {
            label: item.refusal().into(),
            data: format!("{nonce}:x"),
        });
        self.offer(account, chat, item, &text, nonce, &buttons, u64::MAX)
    }

    /// All of a request, and buttons below its end.
    fn show_request(
        &self,
        account: &Account,
        chat: i64,
        item: &Item,
        request: &Request,
    ) -> Result<()> {
        let parts = item.parts();
        let mut text = format!("{}\n{}\n", item.title(), place(item.root()));
        for part in &parts {
            text += &format!("\n{}\n", part.text.join("\n"));
            for (i, (label, detail)) in part.options.iter().enumerate() {
                let label = crate::decisions::body::visible(label);
                let detail = crate::decisions::body::visible(&detail.replace('\n', " "));
                text += &format!("\n{}. {label}  {detail}", i + 1);
            }
        }
        // Nobody reads that much on a phone before pressing a button.
        if pieces(&text).len() > PIECES {
            let text = format!(
                "{} waits for a permission in {}. The request is too long to judge here.",
                item.asker(),
                place(item.root())
            );
            return self.say(account, chat, &text);
        }
        let [part] = parts.as_slice() else {
            text += "\nAnswer these questions on the computer.";
            return self.say(account, chat, &text);
        };
        if part.several {
            text += "\nAnswer this on the computer, as it takes several options.";
            return self.say(account, chat, &text);
        }
        text += match part.other {
            true => "\n\nReply to this message to answer in your own words.",
            false => "\n\nReply with deny and a reason to refuse it with words.",
        };
        let nonce: String = subline_core::random_key()?.chars().take(32).collect();
        let options = part.options.iter().enumerate();
        let mut buttons: Vec<_> = options
            .map(|(i, (label, _))| Button {
                label: short(&crate::decisions::body::visible(label), 50),
                data: format!("{nonce}:{i}"),
            })
            .collect();
        buttons.push(Button {
            label: item.refusal().into(),
            data: format!("{nonce}:x"),
        });
        let until = request.pending.until_ms;
        self.offer(account, chat, item, &text, nonce, &buttons, until)
    }

    #[allow(clippy::too_many_arguments)]
    fn offer(
        &self,
        account: &Account,
        chat: i64,
        item: &Item,
        text: &str,
        nonce: String,
        buttons: &[Button],
        until_ms: u64,
    ) -> Result<()> {
        let mut messages = pieces(text);
        // The buttons stand below the end of the text.
        let last = messages.pop().unwrap_or_default();
        for piece in messages {
            account.api().send(chat, &piece, &[])?;
        }
        debug_assert!(last.encode_utf16().count() <= MESSAGE);
        let message = account.api().send(chat, &last, buttons)?;
        let now = now_ms();
        let mut offers = self.offers.lock().unwrap();
        offers.retain(|_, o| o.until_ms > now);
        let offer = Offer {
            chat,
            message,
            item: item.clone(),
            until_ms: until_ms.min(now + OFFER_MS),
        };
        offers.insert(nonce, offer);
        Ok(())
    }

    /// Take an offer, so that nothing else can use it.
    fn take(&self, find: impl Fn(&str, &Offer) -> bool) -> Option<Offer> {
        let mut offers = self.offers.lock().unwrap();
        let key = offers.iter().find(|(key, offer)| find(key, offer));
        let key = key.map(|(key, _)| key.clone())?;
        offers.remove(&key).filter(|o| now_ms() < o.until_ms)
    }

    pub fn press(&self, press: Press) -> Result<()> {
        let Some(account) = self.accounts.read()? else {
            return Ok(());
        };
        if !account.paired(press.chat) {
            return Ok(());
        }
        // The phone shows a wait until it hears back. That may fail alone.
        let _ = account.api().pressed(&press.id);
        let (nonce, choice) = press.data.split_once(':').unwrap_or_default();
        let offer = self.take(|key, o| key == nonce && o.chat == press.chat);
        let _ = account.api().strip(press.chat, press.message);
        let Some(offer) = offer else {
            let text = "These buttons are no longer valid. Send /waiting for what waits now.";
            return self.say(&account, press.chat, text);
        };
        let verdict = match choice.parse() {
            Ok(i) => Verdict::Answers(vec![Reply::Options(vec![i])]),
            Err(_) => Verdict::Refuse(String::new()),
        };
        self.settle(&account, offer, verdict)
    }

    fn settle(&self, account: &Account, offer: Offer, verdict: Verdict) -> Result<()> {
        let Offer { chat, item, .. } = offer;
        // The user may have turned it off after the buttons were sent.
        if matches!(item, Item::Request(_)) && !account.permissions {
            let text = "Permissions are not answered from here. The computer has the request.";
            return self.say(account, chat, text);
        }
        let said = match &verdict {
            Verdict::Refuse(why) => format!("{} {why}", item.refusal()),
            Verdict::Answers(replies) => match replies.as_slice() {
                [Reply::Options(picked)] => {
                    let options = &item.parts()[0].options;
                    let picked = picked.first().and_then(|i| options.get(*i));
                    picked.map(|o| o.0.clone()).unwrap_or_default()
                }
                [Reply::Words(text)] => text.clone(),
                _ => String::new(),
            },
        };
        let detail = format!("{} · {} · {said}", item.title(), item.summary());
        self.act(account, chat, "answer", &detail, || {
            item.settle(Some(&self.store), verdict)
                .map_err(anyhow::Error::msg)?;
            Ok(format!("Sent: {}", short(&said, 200)))
        })
    }

    /// Do something, write it down and say what came of it.
    fn act(
        &self,
        account: &Account,
        chat: i64,
        action: &str,
        detail: &str,
        run: impl FnOnce() -> Result<String>,
    ) -> Result<()> {
        let entry = |problem| Entry {
            at_ms: now_ms(),
            chat,
            action: action.into(),
            detail: short(detail, 400),
            problem,
        };
        // First, so that nothing happens that the log does not know of.
        journal::write(&self.accounts.0, &entry(None))?;
        let text = match run() {
            Ok(text) => text,
            Err(e) => {
                let why = clean(&format!("{e:#}"));
                journal::write(&self.accounts.0, &entry(Some(why.clone())))?;
                format!("Not done: {why}")
            }
        };
        self.say(account, chat, &text)
    }

    pub fn message(&self, m: Message) -> Result<()> {
        let Some(account) = self.accounts.read()? else {
            return Ok(());
        };
        let (command, rest) = command(&m.text);
        if !account.paired(m.chat) {
            // Everything else from a stranger is ignored without an answer.
            if matches!(command, "/pair" | "/start")
                && account.pairing(now_ms())
                && self.accounts.pair(m.chat, &m.name, rest)?
            {
                return self.act(&account, m.chat, "pair", &m.name, || {
                    Ok(format!("This chat is paired with slc.\n\n{HELP}"))
                });
            }
            return Ok(());
        }
        self.answer(&account, &m, command, rest)
    }

    fn answer(&self, account: &Account, m: &Message, command: &str, rest: &str) -> Result<()> {
        let late = now_ms() / 1000 > m.date.max(0) as u64 + LATE_S;
        match command {
            "/send" | "/new" if late => {
                let text =
                    "This came while slc did not listen. Send it again if you still want it.";
                self.say(account, m.chat, text)
            }
            "/waiting" => self.waiting(account, m.chat),
            "/sessions" => {
                let text = sessions_text().unwrap_or_else(|e| clean(&format!("{e:#}")));
                self.say(account, m.chat, &text)
            }
            "/projects" => self.say(account, m.chat, &allowed(account)),
            "/send" => self.act(account, m.chat, "send", rest, || send(rest)),
            "/new" => self.act(account, m.chat, "start", rest, || start(account, rest)),
            _ if command.starts_with('/') => self.say(account, m.chat, HELP),
            _ => {
                let text = m.text.trim();
                let (first, why) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
                let deny = first.eq_ignore_ascii_case("deny");
                let meant = |o: &Offer| o.chat == m.chat && Some(o.message) == m.reply_to;
                // Any other word is no decision, and the buttons stay good.
                let offers = self.offers.lock().unwrap();
                let unclear = offers
                    .values()
                    .any(|o| meant(o) && !deny && !words(&o.item));
                drop(offers);
                if unclear {
                    let text = "Press a button, or reply with deny and a reason.";
                    return self.say(account, m.chat, text);
                }
                let offer = self.take(|_, o| meant(o));
                let Some(offer) = offer else {
                    let text = "Reply to a question to answer it. /help lists what you can send.";
                    return self.say(account, m.chat, text);
                };
                let _ = account.api().strip(m.chat, offer.message);
                let verdict = match words(&offer.item) {
                    true => Verdict::Answers(vec![Reply::Words(text.into())]),
                    false => Verdict::Refuse(why.trim().into()),
                };
                self.settle(account, offer, verdict)
            }
        }
    }

    fn waiting(&self, account: &Account, chat: i64) -> Result<()> {
        self.refresh()?;
        let items: Vec<_> = {
            let seen = self.seen.lock().unwrap();
            let open = seen.questions.iter().filter(|q| q.open());
            let requests = seen.requests.iter().cloned().map(Item::Request);
            requests.chain(open.cloned().map(Item::Question)).collect()
        };
        if items.is_empty() {
            return self.say(account, chat, "Nothing waits for you.");
        }
        items.iter().try_for_each(|i| self.show(account, chat, i))
    }
}

/// Whether an answer in the user's own words means something.
fn words(item: &Item) -> bool {
    item.parts().first().is_some_and(|part| part.other)
}

/// The first word and the rest. A command may name the bot, as in `/new@bot`.
fn command(text: &str) -> (&str, &str) {
    let text = text.trim();
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let word = match word.starts_with('/') {
        true => word.split('@').next().unwrap_or(word),
        false => word,
    };
    (word, rest.trim())
}

/// The sessions the user opened, with what identifies them for a command.
fn open_sessions() -> Result<Vec<SessionInfo>> {
    let mut socket = sessions::connect().context(NO_DAEMON)?;
    let list = sessions::list(&mut socket)?;
    let db = Store::reader(&crate::tasks::state_dir()?)?;
    let daemon = local_daemon()?;
    let mut own = vec![];
    for s in list.iter().filter(|s| s.ended.is_none()) {
        if !is_workbench(&s.name, s.program.as_deref())
            && whose(db.as_ref(), &daemon, &list, s.id)? == Whose::User
        {
            own.push(s.clone());
        }
    }
    Ok(own)
}

fn sessions_text() -> Result<String> {
    let list = open_sessions()?;
    if list.is_empty() {
        return Ok("No sessions are open.".into());
    }
    let mut text = String::new();
    for s in list {
        let state = s.status.as_ref().map_or("", |status| match status.state {
            Activity::Busy => "works",
            Activity::Waiting => "waits for you",
            Activity::Error => "stopped on an error",
            Activity::Done => "is done",
            Activity::Idle => "rests",
        });
        let agent = agent_program(&s).unwrap_or_else(|| "shell".into());
        let dir = s.dir.as_ref().or(s.cwd.as_ref()).map(PathBuf::from);
        let at = dir.map(|dir| place(&dir)).unwrap_or_default();
        text += &format!(
            "{}  {}  {agent} {state}\n    {at}\n",
            s.id.0,
            display_name(&s)
        );
    }
    Ok(text + "\n/send NUMBER TEXT types a line into an agent's session.")
}

fn numbered(rest: &str, usage: &str) -> Result<(u64, String)> {
    let (number, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let number = number.trim_start_matches('#').parse();
    let number = number.ok().with_context(|| format!("use {usage}"))?;
    let text = clean(&text.replace(['\n', '\r', '\t'], " "));
    let text = text.trim();
    ensure!(!text.is_empty(), "use {usage}");
    ensure!(text.chars().count() <= TEXT, "use up to {TEXT} characters");
    Ok((number, text.into()))
}

fn send(rest: &str) -> Result<String> {
    let (id, text) = numbered(rest, "/send NUMBER TEXT")?;
    let list = open_sessions()?;
    let found = list.iter().find(|s| s.id.0 == id);
    let session = found.with_context(|| format!("no session {id}, see /sessions"))?;
    // A shell would run the line.
    let program = agent_program(session);
    let program = program.with_context(|| format!("no agent runs in session {id}"))?;
    let place = place_at(&local_daemon()?, session).context("its program cannot be told")?;
    tell_agent(&place, &program, &text)?;
    Ok(format!("Typed into {}.", display_name(session)))
}

fn allowed(account: &Account) -> String {
    if account.projects.is_empty() {
        return "No project is allowed. On the computer: slc telegram projects add FOLDER".into();
    }
    let mut text = String::new();
    for (i, p) in account.projects.iter().enumerate() {
        text += &format!("{}  {}  {}\n", i + 1, place(&p.root), p.agent);
    }
    text + "\n/new NUMBER TEXT starts the agent there."
}

fn start(account: &Account, rest: &str) -> Result<String> {
    let (number, text) = numbered(rest, "/new NUMBER TEXT")?;
    let project = (number as usize).checked_sub(1);
    let project = project.and_then(|i| account.projects.get(i));
    let project = project.context("no such project, see /projects")?;
    ensure!(project.root.is_dir(), "the folder is gone");
    // A daemon started from here would end with the service.
    sessions::connect().context(NO_DAEMON)?;
    let agent = catalog::find(&project.agent).map_err(anyhow::Error::msg)?;
    let command = agent.start(&text).map_err(anyhow::Error::msg)?;
    let trees = projects::direct(std::slice::from_ref(&project.root));
    let tree = trees.iter().find(|t| t.root == project.root);
    let main = tree.map_or(&project.root, |t| &t.project);
    let id = launcher::start(&agent, main, &project.root, command).map_err(anyhow::Error::msg)?;
    Ok(format!(
        "{} started in {} as session {id}.",
        project.agent,
        place(&project.root)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_its_first_word_and_a_number_with_one_line() {
        assert_eq!(command(" /new@my_bot 1  fix\nit "), ("/new", "1  fix\nit"));
        assert_eq!(command("hello/x there"), ("hello/x", "there"));
        assert_eq!(command(""), ("", ""));
        let ok = |rest| numbered(rest, "/send NUMBER TEXT");
        assert_eq!(ok("#12 fix\n\x1b[2Jit").unwrap(), (12, "fix [2Jit".into()));
        for wrong in ["", "x y", "12", "12 \u{202e}", "-1 x"] {
            assert!(ok(wrong).unwrap_err().to_string().contains("/send"));
        }
        assert!(ok(&format!("1 {}", "x".repeat(TEXT + 1))).is_err());
    }
}
