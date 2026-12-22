//! `slc telegram`: set up a bot and run the server for it.
use super::{Command, cut_off, words};
use crate::{
    automation::supervise::BY_AGENT,
    phone,
    service::Service,
    sessions::{agent_program, clean},
    tasks::{age, here, is_worker, now_ms, own_place, state_dir},
    telegram::{
        SERVICE,
        account::{Account, Accounts, CODE_MS, NO_BOT},
        files, journal, serve,
    },
};
use anyhow::{Context, Error, Result, bail, ensure};
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal, Read, Write},
};
use subline_connectors::telegram;

pub(super) const COMMAND: Command = Command {
    about: "Reach slc from a phone",
    usage: "slc telegram setup | pair | status | serve | --help",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "telegram",
    run: |args| run(&args[1..]),
};

const HELP: &str = "Reach slc from your phone through a Telegram bot of your own.

slc telegram setup                 save the bot's token, typed or on stdin
slc telegram pair                  show a code that pairs your chat with the bot
slc telegram unpair CHAT           stop listening to a chat, by its number in status
slc telegram permissions on|off    answer permission requests from the phone, off at first
slc telegram send FILE... [--text TEXT]
                                   send files to the paired chats
slc telegram files on|off          let agents do that too, off at first
slc telegram serve                 listen until Ctrl+C
slc telegram service install       listen in the background, also after a login
slc telegram service uninstall | status
slc telegram status                what is set up
slc telegram log [COUNT]           what was done from the phone and sent to it
slc telegram remove                forget the bot, its chats and the token

Make a bot with @BotFather in Telegram and give its token to setup. Then start
serve or the service, run pair and send the code to the bot. Only paired chats
are heard. From there you can answer questions, see sessions, type a line into
an agent's session, send files and start an agent in a project allowed with slc
phone projects. Messages pass through Telegram's servers.";

fn run(args: &[OsString]) -> Result<()> {
    let mut options = words(args)?;
    if options.flag("--help") || options.flag("-h") || options.0.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    let accounts = Accounts::at(&state_dir()?);
    let text = match options.0[0].as_str() {
        "send" => options.take("--text")?,
        _ => None,
    };
    let rest = options.0.split_off(1);
    let rest: Vec<_> = rest.iter().map(String::as_str).collect();
    match (options.0[0].as_str(), rest.as_slice()) {
        ("setup", []) => {
            by_the_user()?;
            setup(&accounts)
        }
        ("pair", []) => {
            by_the_user()?;
            pair(&accounts)
        }
        ("unpair", [chat]) => {
            let chat: i64 = chat.parse().context("expected the number of a chat")?;
            accounts.edit(|a| {
                let count = a.chats.len();
                a.chats.retain(|c| c.id != chat);
                ensure!(
                    a.chats.len() < count,
                    "no such chat, see slc telegram status"
                );
                Ok(())
            })?;
            println!("{chat} is no longer heard.");
            Ok(())
        }
        ("permissions", [on @ ("on" | "off")]) => {
            let on = *on == "on";
            if on {
                by_the_user()?;
            }
            accounts.edit(|a| {
                a.permit(on, now_ms());
                Ok(())
            })?;
            println!(
                "{}",
                match on {
                    true =>
                        "Permission requests are sent whole to the paired chats, which can allow them.",
                    false => "Permissions are not answered from the phone.",
                }
            );
            Ok(())
        }
        ("files", [on @ ("on" | "off")]) => {
            let on = *on == "on";
            if on {
                by_the_user()?;
            }
            accounts.edit(|a| {
                a.files = on;
                Ok(())
            })?;
            println!(
                "{}",
                match on {
                    true => "Agents can send files they name to the paired chats.",
                    false => "Agents cannot send files to the phone.",
                }
            );
            Ok(())
        }
        ("send", files) => send(&accounts, files, &text.unwrap_or_default()),
        ("serve", []) => serve::run(&accounts.0),
        ("service", [what]) => service(&accounts, what),
        ("status", []) => status(&accounts),
        ("log", []) => log(&accounts, 20),
        ("log", [count]) => log(&accounts, count.parse().context("expected a number")?),
        ("remove", []) => remove(&accounts),
        _ => bail!("unexpected arguments, see slc telegram --help"),
    }
}

fn send(accounts: &Accounts, files: &[&str], text: &str) -> Result<()> {
    if is_worker() {
        return Err(cut_off("telegram send FILE"));
    }
    let allowed = accounts.read()?.context(NO_BOT)?.files;
    ensure!(
        allowed || by_the_user().is_ok(),
        "the user did not allow agents to send files. They can, in a shell of their own: slc telegram files on"
    );
    ensure!(
        !files.iter().any(|f| f.starts_with("--")),
        "unexpected arguments, see slc telegram --help"
    );
    let chats = files::send(accounts, files, text)?;
    println!("Sent to {chats} chat{}.", if chats == 1 { "" } else { "s" });
    Ok(())
}

/// What opens a way in from outside, or lets an agent act without a question, is
/// the user's to do. This guards against mistakes of an agent. It is no security
/// boundary.
pub(super) fn by_the_user() -> Result<()> {
    let agent = env::var_os(BY_AGENT).is_some()
        || own_place().is_some_and(|(_, info)| agent_program(&info).is_some());
    let db = subline_core::Store::reader(&state_dir()?)?;
    let user = matches!(
        here(db.as_ref()),
        Ok(None | Some(crate::tasks::Whose::User))
    );
    ensure!(
        !is_worker() && !agent && user,
        "only the user does this, in a shell of their own. Show them the command"
    );
    Ok(())
}

/// One line without showing it.
fn hidden_line() -> io::Result<String> {
    use nix::libc;
    let stdin = io::stdin();
    let mut before = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: tcgetattr fills the value when it returns 0.
    let before = unsafe {
        if libc::tcgetattr(0, before.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        before.assume_init()
    };
    let mut quiet = before;
    quiet.c_lflag &= !libc::ECHO;
    // Ctrl+C has to put the echo back, so here it ends the line instead.
    quiet.c_lflag &= !libc::ISIG;
    quiet.c_cc[libc::VEOL] = 3;
    // SAFETY: both values come from tcgetattr.
    if unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &quiet) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut line = [0; 1024];
    let read = stdin.lock().read(&mut line);
    // SAFETY: as above.
    unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &before) };
    eprintln!();
    let line = &line[..read?];
    if line.contains(&3) {
        return Err(io::Error::other("stopped"));
    }
    Ok(String::from_utf8_lossy(line).into_owned())
}

fn setup(accounts: &Accounts) -> Result<()> {
    let line = if io::stdin().is_terminal() {
        eprint!("Token of the bot, from @BotFather (it is not shown): ");
        io::stderr().flush()?;
        hidden_line()?
    } else {
        let mut line = String::new();
        io::stdin().take(1024).read_to_string(&mut line)?;
        line
    };
    let token = line.trim().to_owned();
    ensure!(
        telegram::token(&token),
        "that is not the token of a bot. It looks like 123456:ABC…"
    );
    let mut fresh = Account::fresh(token);
    fresh.bot = fresh
        .api()
        .name()
        .context("Telegram does not take the token")?;
    let bot = clean(&fresh.bot);
    let same = accounts.change(|a| {
        // Another bot has other chats, and its updates count anew.
        let same = a.bot == fresh.bot;
        if same {
            a.token = fresh.token;
        } else {
            fresh.told_ms = now_ms();
            *a = fresh;
        }
        Ok(same)
    })?;
    println!("Saved the token of @{bot}.");
    if !same {
        println!("Next: slc telegram service install (or serve), then slc telegram pair");
    }
    Ok(())
}

fn pair(accounts: &Accounts) -> Result<()> {
    let account = accounts.read()?.context(NO_BOT)?;
    let code = accounts.new_code()?;
    println!(
        "Send this to @{} in Telegram within {} minutes:\n\n  /pair {code}\n",
        clean(&account.bot),
        CODE_MS / 60_000
    );
    if accounts.serving()?.is_some() {
        println!("Nothing listens yet. Start slc telegram serve or the service first.");
    }
    Ok(())
}

fn status(accounts: &Accounts) -> Result<()> {
    let Some(account) = accounts.read()? else {
        println!("No bot is set up. Start with slc telegram setup");
        return Ok(());
    };
    println!("Bot  @{}", clean(&account.bot));
    let serving = accounts.serving()?.is_none();
    println!("Listening  {}", if serving { "yes" } else { "no" });
    for chat in &account.chats {
        let ago = age(now_ms().saturating_sub(chat.since_ms));
        println!("Chat  {}  {}  paired {ago} ago", chat.id, clean(&chat.name));
    }
    if account.chats.is_empty() {
        println!("Chat  none. Pair one with slc telegram pair");
    }
    println!("Projects  {}", phone::projects(&accounts.0)?.len());
    let permissions = if account.permissions { "on" } else { "off" };
    println!("Permissions  {permissions}");
    let files = if account.files { "on" } else { "off" };
    println!("Files from agents  {files}");
    Ok(())
}

fn log(accounts: &Accounts, count: usize) -> Result<()> {
    let mut out = io::stdout().lock();
    let entries = journal::last(&accounts.0, count)?;
    if entries.is_empty() {
        writeln!(out, "Nothing was done from the phone yet.")?;
    }
    for e in entries {
        let ago = age(now_ms().saturating_sub(e.at_ms));
        let detail = clean(&e.detail);
        write!(out, "{ago} ago  {}  {}  {detail}", e.chat, clean(&e.action))?;
        match e.problem {
            Some(why) => writeln!(out, "  not done: {}", clean(&why))?,
            None => writeln!(out)?,
        }
    }
    Ok(())
}

fn service(accounts: &Accounts, what: &str) -> Result<()> {
    let service = Service::user(&SERVICE).map_err(Error::msg)?;
    let call = |words: &[&str]| SERVICE.call(words);
    match what {
        "install" => {
            by_the_user()?;
            accounts.read()?.context(NO_BOT)?;
            let files = service.files().map_err(Error::msg)?;
            service.install(&files, &call).map_err(Error::msg)?;
            for (path, _) in files {
                println!("Installed {}", clean(&path.to_string_lossy()));
            }
        }
        "uninstall" => {
            let gone = service.uninstall(&call).map_err(Error::msg)?;
            if gone.is_empty() {
                println!("It was not installed.");
            }
            for path in gone {
                println!("Removed {}", clean(&path.to_string_lossy()));
            }
        }
        "status" => {
            let serving = accounts.serving()?.is_none();
            println!(
                "{}",
                match (service.installed(), serving) {
                    (true, true) => "Installed and listening.",
                    (true, false) =>
                        "Installed, but nothing listens. Run slc telegram service install again.",
                    (false, true) => "Not installed. slc telegram serve runs in a terminal.",
                    (false, false) => "Not installed.",
                }
            );
        }
        _ => bail!("use slc telegram service install, uninstall or status"),
    }
    Ok(())
}

fn remove(accounts: &Accounts) -> Result<()> {
    by_the_user()?;
    let service = Service::user(&SERVICE).map_err(Error::msg)?;
    ensure!(
        !service.installed(),
        "take the service away first with slc telegram service uninstall"
    );
    ensure!(
        accounts.serving()?.is_some(),
        "slc telegram serve still runs. End it first"
    );
    accounts.change(|a| {
        *a = Default::default();
        Ok(())
    })?;
    println!("The token and the paired chats are gone. Delete the bot itself with @BotFather.");
    Ok(())
}
