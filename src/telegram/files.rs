//! Files between the phone and this computer, in both directions.
use super::{
    account::{Account, Accounts, NO_BOT},
    journal::{self, Entry},
};
use crate::{
    decisions::body,
    sessions::clean,
    tasks::{now_ms, short},
};
use anyhow::{Context, Error, Result, bail, ensure};
use std::path::{Path, PathBuf};
use subline_connectors::{
    Failure,
    telegram::{CAPTION, File, GET, PICTURE, SEND},
};
use subline_terminal_proto::{
    photo::{Cleaned, without_place},
    remote::upload,
};

/// Files of one command.
const FILES: usize = 10;

/// A file from the phone that lies on this computer now.
pub struct Kept {
    /// Its path, to be typed.
    pub word: String,
    /// For the sender.
    pub note: &'static str,
}

/// Get a file and keep it where only this user can read it.
pub fn get(accounts: &Accounts, account: &Account, chat: i64, file: &File) -> Result<Kept> {
    let large = || format!("a bot can get files up to {} MB", GET / 1_000_000);
    ensure!(file.size.is_none_or(|size| size <= GET), large());
    let bytes = account.api().get(file)?;
    // It took a while, and the user may have ended it meanwhile.
    let still = accounts.read()?;
    let still = still.is_some_and(|a| a.bot == account.bot && a.paired(chat));
    ensure!(still, "the chat is no longer paired");
    let (bytes, note) = match without_place(bytes).map_err(Error::msg)? {
        Cleaned::Picture(bytes) => (bytes, " Where it was taken was removed from the file."),
        Cleaned::Other(bytes) if file.picture => (
            bytes,
            " This kind of file was kept as it came and may say where it was taken.",
        ),
        Cleaned::Other(bytes) => (bytes, ""),
    };
    let path = upload::keep(&file.name, &bytes)?;
    let path = path.to_str().context("the folder for files is not UTF-8")?;
    Ok(Kept {
        word: upload::quoted(path),
        note,
    })
}

struct Outgoing {
    path: PathBuf,
    name: String,
    picture: bool,
}

fn outgoing(path: &str) -> Result<Outgoing> {
    let path = Path::new(path)
        .canonicalize()
        .with_context(|| clean(path))?;
    let shown = clean(&path.to_string_lossy());
    let about = path.metadata()?;
    ensure!(about.is_file(), "{shown} is no regular file");
    ensure!(about.len() > 0, "{shown} is empty");
    ensure!(
        about.len() <= SEND,
        "{shown} is larger than the {} MB a bot can send",
        SEND / 1_000_000
    );
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let kind = path.extension().and_then(|e| e.to_str());
    let kind = kind.unwrap_or_default().to_lowercase();
    Ok(Outgoing {
        picture: matches!(kind.as_str(), "png" | "jpg" | "jpeg" | "webp") && about.len() <= PICTURE,
        name: body::visible(&name),
        path,
    })
}

/// Send files to every paired chat, `text` below the first.
pub fn send(accounts: &Accounts, paths: &[&str], text: &str) -> Result<usize> {
    let account = accounts.read()?.context(NO_BOT)?;
    ensure!(
        !account.chats.is_empty(),
        "no chat is paired. Pair one with slc telegram pair"
    );
    ensure!(!paths.is_empty(), "name the files to send");
    ensure!(paths.len() <= FILES, "send up to {FILES} files at a time");
    ensure!(
        text.encode_utf16().count() <= CAPTION,
        "a text below a file has up to {CAPTION} characters"
    );
    // Before the first goes out, so that a wrong name does not send half.
    let files = paths.iter().map(|p| outgoing(p));
    let files = files.collect::<Result<Vec<_>>>()?;
    let api = account.api();
    let mut reached = 0;
    let mut refused = None;
    for chat in &account.chats {
        let entry = |detail: &Path, problem| Entry {
            at_ms: now_ms(),
            chat: chat.id,
            action: "file".into(),
            detail: short(&clean(&detail.to_string_lossy()), 400),
            problem,
        };
        let mut all = true;
        for (i, file) in files.iter().enumerate() {
            journal::write(&accounts.0, &entry(&file.path, None))?;
            let text = if i == 0 { text } else { "" };
            let send = |picture| api.send_file(chat.id, &file.path, &file.name, text, picture);
            let sent = match send(file.picture) {
                // Some pictures it only takes as files, such as very long ones.
                Err(Failure::Refused(400, _)) if file.picture => send(false),
                other => other,
            };
            let Err(e) = sent else { continue };
            let why = clean(&e.to_string());
            journal::write(&accounts.0, &entry(&file.path, Some(why.clone())))?;
            // A chat that blocked the bot does not keep it from the others.
            if !matches!(e, Failure::Refused(..)) {
                bail!("{} was not sent: {why}", clean(&file.name));
            }
            refused = Some(why);
            all = false;
            break;
        }
        reached += usize::from(all);
    }
    match refused {
        Some(why) if reached == 0 => bail!("nothing was sent: {why}"),
        _ => Ok(reached),
    }
}
