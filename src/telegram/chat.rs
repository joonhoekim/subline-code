//! What a paired chat can ask for, and what comes of it.
use super::{
    account::{Account, Accounts},
    files::{self, Kept},
    journal::{self, Entry},
    turns::{Given, Turns},
};
use crate::{
    decisions::{
        Item, Question, Questions, Reply, Request, Verdict, body,
        requests::{self, Watch},
    },
    notify::place,
    phone::{self, NO_DAEMON, Project, no_command},
    sessions::{self, agent_program, clean, display_name, is_workbench},
    tasks::{Whose, local_daemon, now_ms, place_at, short, tell_agent, whose},
};
use anyhow::{Context, Result, ensure};
use std::{collections::HashMap, path::PathBuf, sync::Mutex};
use subline_connectors::{
    Failure,
    telegram::{Button, MESSAGE, Message, Press, pieces},
};
use subline_core::{Place, Store};
use subline_terminal_proto::{Activity, Pending, SessionInfo};

/// How long the buttons of a message work.
const OFFER_MS: u64 = 30 * 60 * 1000;
/// A line for a session, or the first instruction of an agent.
const TEXT: usize = 2000;
/// Messages for one request.
const PIECES: usize = 8;
/// An order that waited longer than this may not be wanted any more.
const LATE_S: u64 = 5 * 60;

const HELP: &str = "/waiting  what waits for you
/sessions  sessions and what they do
/send NUMBER TEXT  type a line into an agent's session
/projects  where you can start an agent
/new NUMBER TEXT  start an agent there
Reply to a question to answer it in your own words.
A picture or a file goes along when the line stands below it.";

/// A message with buttons that still counts.
struct Offer {
    /// Another bot numbers its messages anew.
    bot: String,
    chat: i64,
    message: i64,
    item: Item,
    /// When answering permissions was turned on, as of this message.
    permissions_ms: u64,
    until_ms: u64,
}

#[derive(Default)]
struct Seen {
    questions: Vec<Question>,
    requests: Vec<Request>,
    told: Vec<Pending>,
}

/// What a chat was shown last. Numbers can mean something else by the time
/// they come back.
#[derive(Default)]
struct Listed {
    sessions: HashMap<u64, Place>,
    projects: Vec<Project>,
}

pub struct Desk {
    pub accounts: Accounts,
    pub store: Questions,
    watch: Watch,
    seen: Mutex<Seen>,
    /// By the word in the data of the buttons.
    offers: Mutex<HashMap<String, Offer>>,
    /// By chat.
    listed: Mutex<HashMap<i64, Listed>>,
    turns: Mutex<Turns>,
    /// By chat, the files sent together that were spoken of last.
    albums: Mutex<HashMap<i64, String>>,
}

impl Desk {
    pub fn new(accounts: Accounts) -> Self {
        Self {
            store: Questions::at(&accounts.0),
            accounts,
            watch: Watch::start(),
            seen: Default::default(),
            offers: Default::default(),
            listed: Default::default(),
            turns: Default::default(),
            albums: Default::default(),
        }
    }

    /// Change the messages about work that goes on.
    pub fn follow(&self, account: &Account) -> Result<()> {
        self.turns.lock().unwrap().look(&self.accounts, account)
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
        let is = |r: &Request, told: &Pending| requests::same(&r.pending, told);
        seen.told.retain(|t| requests.iter().any(|r| is(r, t)));
        let new = requests.into_iter();
        new.filter(|r| !seen.told.iter().any(|t| is(r, t)))
            .collect()
    }

    pub fn told(&self, request: &Request) {
        let told = request.pending.clone();
        self.seen.lock().unwrap().told.push(told);
    }

    fn say(&self, account: &Account, chat: i64, text: &str) -> Result<()> {
        for piece in pieces(text) {
            account.api().send(chat, &piece, &[])?;
        }
        Ok(())
    }

    /// An error means that nobody got it, so that another try makes sense.
    pub fn announce(&self, account: &Account, item: &Item) -> Result<()> {
        let mut reached = false;
        for chat in &account.chats {
            let Err(e) = self.show(account, chat.id, item) else {
                reached = true;
                continue;
            };
            // A chat that blocked the bot must not keep it from the others,
            // and one that got it must not get it again for another's sake.
            let refused = matches!(e.downcast_ref(), Some(Failure::Refused(..)));
            if !refused && !reached {
                return Err(e);
            }
            eprintln!("slc telegram: chat {}: {}", chat.id, clean(&e.to_string()));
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
            let option = body::visible(option);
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
                let label = body::visible(label);
                let detail = body::visible(&detail.replace('\n', " "));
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
                // The number tells apart what is cut to the same words.
                label: format!("{}. {}", i + 1, short(&body::visible(label), 50)),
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
        // An answer can be here before the number of the message is. It waits.
        let mut offers = self.offers.lock().unwrap();
        let message = account.api().send(chat, &last, buttons)?;
        let now = now_ms();
        offers.retain(|_, o| o.until_ms > now);
        let offer = Offer {
            bot: account.bot.clone(),
            chat,
            message,
            item: item.clone(),
            permissions_ms: account.permissions_ms,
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
        if choice == "stop" {
            return self.stop(&account, press.chat, press.message, nonce);
        }
        let offer =
            self.take(|key, o| key == nonce && (&o.bot, o.chat) == (&account.bot, press.chat));
        let _ = account.api().strip(press.chat, press.message);
        let Some(offer) = offer else {
            let text = "These buttons are no longer valid. Send /waiting for what waits now.";
            return self.say(&account, press.chat, text);
        };
        let verdict = match choice.parse() {
            Ok(i) => Verdict::Answers(vec![Reply::Options(vec![i])]),
            Err(_) => Verdict::Refuse(String::new()),
        };
        self.settle(&account, offer, verdict, "")
    }

    fn stop(&self, account: &Account, chat: i64, message: i64, word: &str) -> Result<()> {
        // Held, so that the message is not given its button again meanwhile.
        let mut turns = self.turns.lock().unwrap();
        let Some(name) = turns.pressed(account, chat, word).map(str::to_owned) else {
            // One that is followed may have a new button by now.
            if !turns.follows(chat, message) {
                let _ = account.api().strip(chat, message);
            }
            return self.say(account, chat, "This button is no longer valid.");
        };
        let stopped = self.log(chat, "stop", &name, || {
            turns.stop(&self.accounts, account, chat, word)
        })?;
        drop(turns);
        match stopped {
            // The message itself says so.
            Ok(()) => Ok(()),
            Err(why) => self.say(account, chat, &why),
        }
    }

    /// `note` is about a file that goes with the answer.
    fn settle(&self, account: &Account, offer: Offer, verdict: Verdict, note: &str) -> Result<()> {
        let Offer {
            chat,
            item,
            permissions_ms,
            ..
        } = offer;
        // The user may have turned it off after the buttons were sent.
        let on = account.permissions && account.permissions_ms == permissions_ms;
        if matches!(item, Item::Request(_)) && !on {
            let text = "Answering permissions from here was turned off after this message. The computer has the request.";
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
            let sent = format!("Sent: {}", short(&said, 200));
            Ok(match note.trim() {
                "" => sent,
                note => format!("{sent}\n{note}"),
            })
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
        let text = self.log(chat, action, detail, run)?;
        self.say(account, chat, &text.unwrap_or_else(|why| why))
    }

    /// Give an agent something to do, and tell of it while it works.
    fn give(
        &self,
        account: &Account,
        m: &Message,
        action: &str,
        rest: &str,
        run: impl FnOnce() -> Result<(String, Option<Given>)>,
    ) -> Result<()> {
        let detail = match &m.file {
            Some(file) => format!("{rest} · {}", file.name),
            None => rest.into(),
        };
        match self.log(m.chat, action, &detail, run)? {
            Ok((text, Some(given))) => {
                let mut turns = self.turns.lock().unwrap();
                turns.follow(&self.accounts, account, m.chat, text, given)
            }
            Ok((text, None)) | Err(text) => self.say(account, m.chat, &text),
        }
    }

    /// Do something and write it down. The inner error is what to say of it.
    fn log<T>(
        &self,
        chat: i64,
        action: &str,
        detail: &str,
        run: impl FnOnce() -> Result<T>,
    ) -> Result<std::result::Result<T, String>> {
        let entry = |problem| Entry {
            at_ms: now_ms(),
            chat,
            action: action.into(),
            detail: short(detail, 400),
            problem,
        };
        // First, so that nothing happens that the log does not know of.
        journal::write(&self.accounts.0, &entry(None))?;
        Ok(match run() {
            Ok(done) => Ok(done),
            Err(e) => {
                let why = clean(&format!("{e:#}"));
                journal::write(&self.accounts.0, &entry(Some(why.clone())))?;
                Err(format!("Not done: {why}"))
            }
        })
    }

    /// The file that came with a message, once what it is for was checked.
    fn file(&self, account: &Account, m: &Message) -> Result<Option<Kept>> {
        let file = m.file.as_ref();
        file.map(|f| files::get(&self.accounts, account, m.chat, f))
            .transpose()
    }

    /// Only the first of several files has the words below them.
    fn alone(&self, account: &Account, m: &Message) -> Result<()> {
        if let Some(album) = &m.album {
            let mut albums = self.albums.lock().unwrap();
            if albums.insert(m.chat, album.clone()).as_ref() == Some(album) {
                return Ok(());
            }
        }
        let text = match m.album {
            Some(_) => {
                "Of files sent together only the one with the line is taken. Send the others one by one."
            }
            None => {
                "Nothing was done with the file. Send it with a line below it: /send NUMBER TEXT or /new NUMBER TEXT."
            }
        };
        self.say(account, m.chat, text)
    }

    pub fn message(&self, m: Message) -> Result<()> {
        let Some(account) = self.accounts.read()? else {
            return Ok(());
        };
        let (command, rest) = command(&m.text);
        if !account.paired(m.chat) {
            // Everything else from a stranger is ignored without an answer.
            // Telegram sends /start alone when somebody opens the bot.
            if matches!(command, "/pair" | "/start")
                && !rest.is_empty()
                && !m.forwarded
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
        if m.forwarded {
            let text = "Forwarded messages are not read, as somebody else may have written them.";
            return self.say(account, m.chat, text);
        }
        let late = now_ms() / 1000 > m.date.max(0) as u64 + LATE_S;
        match command {
            "/send" | "/new" if late => {
                let text =
                    "This came while slc did not listen. Send it again if you still want it.";
                self.say(account, m.chat, text)
            }
            "/waiting" => self.waiting(account, m.chat),
            "/sessions" => {
                let text = self.sessions(m.chat);
                let text = text.unwrap_or_else(|e| clean(&format!("{e:#}")));
                self.say(account, m.chat, &text)
            }
            "/projects" => {
                let projects = phone::projects(&self.accounts.0)?;
                let text = allowed(&projects);
                let mut listed = self.listed.lock().unwrap();
                listed.entry(m.chat).or_default().projects = projects;
                drop(listed);
                self.say(account, m.chat, &text)
            }
            "/send" => self.give(account, m, "send", rest, || self.send(account, m, rest)),
            "/new" => self.give(account, m, "start", rest, || self.start(account, m, rest)),
            "" if m.reply_to.is_none() && m.file.is_some() => self.alone(account, m),
            // An answer can be a path.
            _ if command.starts_with('/') && m.reply_to.is_none() => {
                self.say(account, m.chat, HELP)
            }
            _ => {
                let text = m.text.trim();
                let (first, why) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
                let deny = first.eq_ignore_ascii_case("deny");
                let meant = |o: &Offer| {
                    (&o.bot, o.chat) == (&account.bot, m.chat) && Some(o.message) == m.reply_to
                };
                // Any other word is no decision, and the buttons stay good.
                let offers = self.offers.lock().unwrap();
                let asked = offers.values().find(|o| meant(o));
                let asked = asked.map(|o| words(&o.item));
                drop(offers);
                if asked == Some(false) && (!deny || m.file.is_some()) {
                    let text = "Press a button, or reply with deny and a reason.";
                    return self.say(account, m.chat, text);
                }
                // The question can still be answered when the file fails.
                let file = match asked {
                    Some(true) => self.file(account, m),
                    _ => Ok(None),
                };
                let file = match file {
                    Ok(file) => file,
                    Err(e) => {
                        let text = format!("Not done: {}", clean(&format!("{e:#}")));
                        return self.say(account, m.chat, &text);
                    }
                };
                let offer = self.take(|_, o| meant(o));
                let Some(offer) = offer else {
                    let text = match m.reply_to {
                        Some(_) => {
                            "That message takes no answer any more. Send /waiting for what waits now."
                        }
                        None => "Reply to a question to answer it. /help lists what you can send.",
                    };
                    return self.say(account, m.chat, text);
                };
                let _ = account.api().strip(m.chat, offer.message);
                let verdict = match words(&offer.item) {
                    true => Verdict::Answers(vec![Reply::Words(with(text, file.as_ref()))]),
                    false => Verdict::Refuse(why.trim().into()),
                };
                // It may have been changed while the file came.
                let account = self.accounts.read()?.unwrap_or_default();
                self.settle(&account, offer, verdict, file.map_or("", |f| f.note))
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

    fn sessions(&self, chat: i64) -> Result<String> {
        let list = open_sessions()?;
        let daemon = local_daemon()?;
        let places = list
            .iter()
            .filter_map(|s| Some((s.id.0, place_at(&daemon, s)?)));
        let mut listed = self.listed.lock().unwrap();
        listed.entry(chat).or_default().sessions = places.collect();
        Ok(sessions_text(&list))
    }

    fn send(&self, account: &Account, m: &Message, rest: &str) -> Result<(String, Option<Given>)> {
        let (id, text) = numbered(rest, "/send NUMBER TEXT", m.file.is_some())?;
        let list = open_sessions()?;
        let found = list.iter().find(|s| s.id.0 == id);
        let session = found.with_context(|| format!("no session {id}, see /sessions"))?;
        let place = place_at(&local_daemon()?, session).context("its program cannot be told")?;
        // After a restart of the computer the numbers start over.
        let listed = self.listed.lock().unwrap();
        let shown = listed.get(&m.chat).and_then(|l| l.sessions.get(&id));
        ensure!(
            shown == Some(&place),
            "send /sessions first, to see which session {id} is now"
        );
        drop(listed);
        let file = self.file(account, m)?;
        let since_ms = now_ms();
        tell_agent(&place, &with(&text, file.as_ref()))?;
        let name = display_name(session);
        let note = file.map_or("", |f| f.note);
        Ok((
            format!("Typed into {name}.{note}"),
            Some(Given {
                place,
                name,
                since_ms,
            }),
        ))
    }

    fn start(&self, account: &Account, m: &Message, rest: &str) -> Result<(String, Option<Given>)> {
        let (number, text) = numbered(rest, "/new NUMBER TEXT", m.file.is_some())?;
        let at = |list: &[Project]| {
            let i = (number as usize).checked_sub(1)?;
            list.get(i).cloned()
        };
        let find = || {
            let project = at(&phone::projects(&self.accounts.0)?);
            project.context("no such project, see /projects")
        };
        let project = find()?;
        let listed = self.listed.lock().unwrap();
        ensure!(
            listed.get(&m.chat).and_then(|l| at(&l.projects)).as_ref() == Some(&project),
            "send /projects first, to see which project {number} is now"
        );
        drop(listed);
        let file = self.file(account, m)?;
        if file.is_some() {
            // It may have been taken off the list while the file came.
            ensure!(find()? == project, "the list of projects was changed");
        }
        let since_ms = now_ms();
        let session = project.start(&with(&text, file.as_ref()))?.session;
        let note = file.map_or("", |f| f.note);
        let at = place(&project.root);
        let text = format!(
            "{} started in {at} as session {session}.{note}",
            project.agent
        );
        // It runs, also when it cannot be followed.
        let given = started(session, since_ms).unwrap_or_default();
        Ok((text, given))
    }
}

/// What follows an agent that was started just now.
fn started(id: u64, since_ms: u64) -> Result<Option<Given>> {
    let list = sessions::list(&mut sessions::connect()?)?;
    let daemon = local_daemon()?;
    let session = list.iter().find(|s| s.id.0 == id);
    Ok(session.and_then(|s| {
        Some(Given {
            place: place_at(&daemon, s)?,
            name: display_name(s),
            since_ms,
        })
    }))
}

/// A text with the path of its file at the end. In front, an agent would read a
/// path as one of its commands.
fn with(text: &str, file: Option<&Kept>) -> String {
    match file {
        Some(file) if text.is_empty() => file.word.clone(),
        Some(file) => format!("{text} {}", file.word),
        None => text.into(),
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

fn sessions_text(list: &[SessionInfo]) -> String {
    if list.is_empty() {
        return "No sessions are open.".into();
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
        let agent = agent_program(s).unwrap_or_else(|| "shell".into());
        let dir = s.dir.as_ref().or(s.cwd.as_ref()).map(PathBuf::from);
        let at = dir.map(|dir| place(&dir)).unwrap_or_default();
        text += &format!(
            "{}  {}  {agent} {state}\n    {at}\n",
            s.id.0,
            display_name(s)
        );
    }
    text + "\n/send NUMBER TEXT types a line into an agent's session."
}

/// `file` says whether one goes along, which can stand without words.
fn numbered(rest: &str, usage: &str, file: bool) -> Result<(u64, String)> {
    let (number, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let number = number.trim_start_matches('#').parse();
    let number = number.ok().with_context(|| format!("use {usage}"))?;
    let text = clean(&text.replace(['\n', '\r', '\t'], " "));
    let text = text.trim_start_matches(|c: char| c.is_whitespace() || body::hidden(c));
    let text = text.trim_end();
    let text = match text {
        "" if file => "Look at this file:",
        text => text,
    };
    ensure!(!text.is_empty(), "use {usage}");
    no_command(text)?;
    ensure!(text.chars().count() <= TEXT, "use up to {TEXT} characters");
    Ok((number, text.into()))
}

fn allowed(projects: &[Project]) -> String {
    if projects.is_empty() {
        return "No project is allowed. On the computer: slc phone projects add FOLDER".into();
    }
    let mut text = String::new();
    for (i, p) in projects.iter().enumerate() {
        text += &format!("{}  {}  {}\n", i + 1, place(&p.root), p.agent);
    }
    text + "\n/new NUMBER TEXT starts the agent there."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_is_its_first_word_and_a_number_with_one_line() {
        assert_eq!(command(" /new@my_bot 1  fix\nit "), ("/new", "1  fix\nit"));
        assert_eq!(command("hello/x there"), ("hello/x", "there"));
        assert_eq!(command(""), ("", ""));
        let ok = |rest| numbered(rest, "/send NUMBER TEXT", false);
        assert_eq!(ok("#12 fix\n\x1b[2Jit").unwrap(), (12, "fix [2Jit".into()));
        for wrong in ["", "x y", "12", "12 \u{202e}", "-1 x"] {
            assert!(ok(wrong).unwrap_err().to_string().contains("/send"));
        }
        for command in ["1 !ls", "1  \n!ls", "1 \u{200b}\u{feff}!ls"] {
            assert!(ok(command).unwrap_err().to_string().contains("a command"));
        }
        assert!(ok(&format!("1 {}", "x".repeat(TEXT + 1))).is_err());
        let file = |rest| numbered(rest, "/send NUMBER TEXT", true).unwrap();
        assert_eq!(file("3"), (3, "Look at this file:".into()));
        assert_eq!(file("3 why?"), (3, "why?".into()));
    }
}
