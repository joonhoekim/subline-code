//! What the user set up: the bot, the chats that are heard and what they may
//! do. One private file, which the command and the running server share.
use crate::state_file::{Directory, StateFile};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, TryLockError},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};
use subline_connectors::telegram::Bot;

const FILE: StateFile = StateFile {
    name: "telegram.json",
    label: "Telegram",
    limit: 256 * 1024,
};
const LOCK: &str = "telegram.lock";
pub const CODE_MS: u64 = 10 * 60 * 1000;
/// Wrong codes from anybody before the code is void.
const TRIES: u32 = 5;
/// For a server on this machine that stands in for Telegram.
const SERVER: &str = "SLC_TELEGRAM_SERVER";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub id: i64,
    pub name: String,
    pub since_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Code {
    /// The code itself is only shown.
    print: String,
    until_ms: u64,
    tries: u32,
}

/// A message that is changed while an agent works. A server that starts again
/// finds here which ones would go on saying so for ever.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub chat: i64,
    pub message: i64,
    pub text: String,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub token: String,
    pub bot: String,
    pub chats: Vec<Chat>,
    code: Option<Code>,
    /// The next update to read.
    pub offset: i64,
    /// Whether a permission can be answered from the phone.
    pub permissions: bool,
    /// When that was turned on last. Buttons from before are void.
    pub permissions_ms: u64,
    /// Questions asked until then were sent to the phone.
    pub told_ms: u64,
    /// Whether an agent may send files to the phone.
    pub files: bool,
    /// Messages that follow the work of an agent now.
    pub live: Vec<Live>,
}

impl Account {
    /// A bot nothing is set up for yet.
    pub fn fresh(token: String) -> Self {
        Self {
            token,
            ..Self::default()
        }
    }

    pub fn permit(&mut self, on: bool, now: u64) {
        if on && !self.permissions {
            // Never the same twice, as buttons are told apart by it.
            self.permissions_ms = now.max(self.permissions_ms + 1);
        }
        self.permissions = on;
    }

    pub fn paired(&self, chat: i64) -> bool {
        self.chats.iter().any(|c| c.id == chat)
    }

    /// Whether a code can still be used.
    pub fn pairing(&self, now: u64) -> bool {
        self.code.as_ref().is_some_and(|c| now < c.until_ms)
    }

    pub fn api(&self) -> Bot {
        // Only an address of this machine, so that the variable cannot lead
        // the token elsewhere.
        let server = std::env::var(SERVER).ok();
        let server = server.filter(|s| subline_connectors::local(s));
        Bot::new(&self.token, server.as_deref())
    }

    /// A new code for one chat. An earlier one is void.
    fn code(&mut self, now: u64) -> Result<String> {
        // Without letters and digits that look alike.
        const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let random = subline_core::random_key()?;
        let bytes = random.as_bytes().chunks(2).take(8);
        let code: String = bytes
            .map(|pair| {
                let text = std::str::from_utf8(pair).unwrap_or("0");
                let n = usize::from_str_radix(text, 16).unwrap_or(0);
                LETTERS[n % LETTERS.len()] as char
            })
            .collect();
        self.code = Some(Code {
            print: subline_core::fingerprint(code.as_bytes()),
            until_ms: now + CODE_MS,
            tries: 0,
        });
        Ok(code)
    }

    /// Whether this chat sent the code that was shown.
    fn pair(&mut self, chat: i64, name: &str, code: &str, now: u64) -> bool {
        let Some(known) = self.code.as_mut().filter(|c| now < c.until_ms) else {
            self.code = None;
            return false;
        };
        let code = code.trim().to_uppercase();
        if subline_core::fingerprint(code.as_bytes()) != known.print {
            known.tries += 1;
            if known.tries >= TRIES {
                self.code = None;
            }
            return false;
        }
        self.code = None;
        self.chats.retain(|c| c.id != chat);
        self.chats.push(Chat {
            id: chat,
            name: crate::tasks::short(name, 60),
            since_ms: now,
        });
        true
    }
}

#[derive(Clone, Debug)]
pub struct Accounts(pub PathBuf);

impl Accounts {
    pub fn at(dir: &Path) -> Self {
        Self(dir.to_owned())
    }

    /// None before the setup.
    pub fn read(&self) -> Result<Option<Account>> {
        let Some(bytes) = FILE.read(&self.0)? else {
            return Ok(None);
        };
        let account: Account = serde_json::from_slice(&bytes)
            .context("telegram.json in the state directory is damaged")?;
        Ok(Some(account).filter(|a| !a.token.is_empty()))
    }

    pub fn change<T>(&self, change: impl FnOnce(&mut Account) -> Result<T>) -> Result<T> {
        let dir = Directory::private(&self.0)?.lock()?;
        let mut account = self.read()?.unwrap_or_default();
        let before = account.clone();
        let result = change(&mut account)?;
        if account != before {
            FILE.write(&dir, &serde_json::to_vec(&account)?)?;
        }
        Ok(result)
    }

    /// For a change that needs a bot.
    pub fn edit<T>(&self, change: impl FnOnce(&mut Account) -> Result<T>) -> Result<T> {
        self.change(|account| {
            ensure!(!account.token.is_empty(), NO_BOT);
            change(account)
        })
    }

    /// Note that this bot's updates before `next` were taken. False when
    /// another bot was set up meanwhile, which counts its own.
    pub fn took(&self, account: &Account, next: i64) -> Result<bool> {
        self.edit(|a| {
            let same = a.bot == account.bot;
            if same {
                a.offset = a.offset.max(next);
            }
            Ok(same)
        })
    }

    pub fn new_code(&self) -> Result<String> {
        self.edit(|account| account.code(crate::tasks::now_ms()))
    }

    pub fn pair(&self, chat: i64, name: &str, code: &str) -> Result<bool> {
        self.edit(|account| Ok(account.pair(chat, name, code, crate::tasks::now_ms())))
    }

    /// Held by the one server that reads the messages. None while another does.
    pub fn serving(&self) -> Result<Option<File>> {
        Directory::private(&self.0)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(self.0.join(LOCK))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

pub const NO_BOT: &str = "no bot is set up. Start with slc telegram setup";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_pairs_one_chat_once_and_in_time() {
        let mut account = Account::default();
        let code = account.code(0).unwrap();
        assert_eq!(code.len(), 8);
        assert!(!account.pair(5, "A", "WRONG", 1));
        assert!(account.pair(5, "A\u{202e}", &code.to_lowercase(), 1));
        assert_eq!(account.chats[0].name, "A");
        assert!(!account.pair(6, "B", &code, 1), "it was used");
        let late = account.code(0).unwrap();
        assert!(!account.pair(6, "B", &late, CODE_MS));
        let guessed = account.code(0).unwrap();
        for _ in 0..TRIES {
            assert!(!account.pair(6, "B", "GUESS", 1));
        }
        assert!(!account.pair(6, "B", &guessed, 1), "too many tries");
        assert!(account.paired(5) && !account.paired(6));
    }

    #[test]
    fn the_file_is_private_and_one_server_reads_at_a_time() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempfile::tempdir().unwrap();
        let accounts = Accounts::at(&temp.path().join("state"));
        assert!(accounts.new_code().is_err(), "no bot yet");
        accounts
            .change(|a| {
                a.token = "1:x".into();
                Ok(())
            })
            .unwrap();
        let file = accounts.0.join(FILE.name).metadata().unwrap();
        assert_eq!(file.mode() & 0o777, 0o600);
        let old = accounts.read().unwrap().unwrap();
        assert!(accounts.took(&old, 900).unwrap());
        assert!(accounts.took(&old, 3).unwrap());
        assert_eq!(accounts.read().unwrap().unwrap().offset, 900);
        accounts
            .change(|a| {
                *a = Account::fresh("2:y".into());
                a.bot = "other".into();
                Ok(())
            })
            .unwrap();
        assert!(!accounts.took(&old, 901).unwrap());
        assert_eq!(accounts.read().unwrap().unwrap().offset, 0);
        let held = accounts.serving().unwrap();
        assert!(held.is_some() && accounts.serving().unwrap().is_none());
    }
}
