//! Reach slc from a phone through a Telegram bot of the user's own. Nothing
//! here runs before the user set up a bot and paired a chat.
pub mod account;
mod chat;
pub mod journal;
pub mod serve;

pub const SERVICE: crate::service::Job = crate::service::Job {
    name: "telegram",
    word: "serve",
    about: "Reach slc through Telegram",
    instead: "slc telegram serve",
    timer: None,
};
