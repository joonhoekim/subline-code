//! The server: read what paired chats send, and send them what waits.
use super::{
    account::{Accounts, NO_BOT},
    chat::Desk,
};
use crate::{
    decisions::{Item, nudge},
    sessions::clean,
    tasks::now_ms,
};
use anyhow::{Context, Result, bail};
use std::{path::Path, sync::Arc, thread, time::Duration};
use subline_connectors::{Failure, telegram::What};

/// How long one request waits for a message.
const POLL: Duration = Duration::from_secs(50);
const LOOK: Duration = Duration::from_secs(1);

pub fn run(dir: &Path) -> Result<()> {
    let accounts = Accounts::at(dir);
    let account = accounts.read()?.context(NO_BOT)?;
    let Some(_lock) = accounts.serving()? else {
        bail!("slc telegram serve runs already");
    };
    let name = loop {
        match account.api().name() {
            Ok(name) => break name,
            // Without a network after a start of the machine.
            Err(e @ (Failure::Network(_) | Failure::Busy(_))) => {
                eprintln!("slc telegram: {}", clean(&e.to_string()));
                thread::sleep(Duration::from_secs(20));
            }
            Err(e) => return Err(e).context("Telegram does not take the token"),
        }
    };
    eprintln!("slc telegram: listening as @{}", clean(&name));
    let desk = Arc::new(Desk::new(accounts.clone()));
    let watching = Arc::clone(&desk);
    thread::spawn(move || {
        loop {
            // Trouble with one look is told and the next one tries again.
            if let Err(e) = look(&watching) {
                eprintln!("slc telegram: {}", clean(&format!("{e:#}")));
                let asked = match e.downcast_ref::<Failure>() {
                    Some(Failure::Busy(seconds)) => *seconds,
                    _ => 0,
                };
                thread::sleep(Duration::from_secs(asked.clamp(20, 600)));
            }
            thread::sleep(LOOK);
        }
    });
    let mut pause = Duration::from_secs(1);
    loop {
        let account = accounts.read()?.context(NO_BOT)?;
        match account.api().updates(account.offset, POLL) {
            Ok(updates) => {
                pause = Duration::from_secs(1);
                for update in updates {
                    // Before it is handled, so that nothing is done twice.
                    if !accounts.took(&account, update.id + 1)? {
                        break;
                    }
                    let done = match update.what {
                        What::Message(message) => desk.message(message),
                        What::Press(press) => desk.press(press),
                        What::Other => Ok(()),
                    };
                    // An answer that cannot be sent must not end the server.
                    if let Err(e) = done {
                        eprintln!("slc telegram: {}", clean(&format!("{e:#}")));
                    }
                }
            }
            Err(Failure::Busy(seconds)) => thread::sleep(Duration::from_secs(seconds.min(600))),
            Err(Failure::Refused(401 | 404, _)) => {
                bail!("Telegram does not take the token any more. Set it with slc telegram setup")
            }
            Err(Failure::Missing) => bail!("{}", Failure::Missing),
            Err(e) => {
                // 409 is another program that reads the same bot.
                eprintln!("slc telegram: {}", clean(&e.to_string()));
                thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_secs(60));
            }
        }
    }
}

/// Send what came up since the last look.
fn look(desk: &Desk) -> Result<()> {
    desk.refresh()?;
    let questions = desk.questions();
    // An answer from the phone has to reach a lead without an open window.
    nudge(&desk.store, &questions);
    let Some(account) = desk.accounts.read()? else {
        return Ok(());
    };
    if account.chats.is_empty() {
        return Ok(());
    }
    let open = questions.into_iter().filter(|q| q.open());
    for q in open.filter(|q| q.asked_ms > account.told_ms) {
        let asked = q.asked_ms;
        desk.announce(&account, &Item::Question(q))?;
        desk.accounts.edit(|a| {
            a.told_ms = a.told_ms.max(asked.min(now_ms()));
            Ok(())
        })?;
    }
    for request in desk.new_requests() {
        desk.announce(&account, &Item::Request(request.clone()))?;
        desk.told(&request);
    }
    // Last, as what waits for the user matters more.
    desk.follow(&account)
}
