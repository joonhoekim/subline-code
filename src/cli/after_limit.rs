//! Going on after a usage limit, for one session at a time.
use super::Command;
use crate::{
    after_limit::{GIVE_UP, LINE, Store},
    sessions::clean,
};
use anyhow::{Context, Error, Result};
use std::ffi::OsString;
use subline_terminal_proto as wire;

pub(super) const COMMAND: Command = Command {
    about: "Continue a session after its usage limit has reset",
    usage: "slc continue [on | off] [SESSION]",
    notes: "continue on types one fixed line into the session, once, when its last turn ended
at a usage limit and that has reset. SESSION is a name or #ID, and the session
of this shell without one. Alone, continue lists the sessions it is on for.",
    own_help: false,
    claims: |args| matches!(args[0].to_str(), Some("continue" | "__after_limit")),
    run,
};

fn run(args: &[OsString]) -> Result<()> {
    if args[0] == "__after_limit" {
        let dir = args.get(1).context("missing folder")?;
        return crate::after_limit::serve(dir.as_ref()).map_err(Error::msg);
    }
    let store = Store::user().map_err(Error::msg)?;
    let words: Option<Vec<_>> = args[1..].iter().map(|a| a.to_str()).collect();
    let words = words.context("expected UTF-8 arguments")?;
    let (op, name) = match words[..] {
        [] => {
            for entry in store.list().map_err(Error::msg)? {
                let name = clean(&entry.name);
                println!("#{}  {name}  {}", entry.session, clean(&entry.words()));
            }
            return Ok(());
        }
        [op @ ("on" | "off")] => (op, None),
        [op @ ("on" | "off"), name] => (op, Some(name)),
        _ => return Err(super::invalid()),
    };
    let id = match name {
        None => Some(wire::env::own_session().context("Name a session")?.0),
        Some(name) => name.strip_prefix('#').and_then(|id| id.parse().ok()),
    };
    if op == "off" {
        let all = store.list().map_err(Error::msg)?;
        // Another daemon counts its sessions from one as well.
        let entry = all.iter().filter(|e| e.here()).find(|e| match id {
            Some(id) => e.session == id,
            None => Some(&*e.name) == name,
        });
        let entry = entry.context("It is not on for that session")?;
        store.off(&entry.process).map_err(Error::msg)?;
        return Ok(());
    }
    let entry = store.on(|s| match id {
        Some(id) => s.id.0 == id,
        None => Some(&*s.name) == name,
    });
    let entry = entry.map_err(Error::msg)?;
    println!(
        "#{}  {}  {}",
        entry.session,
        clean(&entry.name),
        entry.words()
    );
    println!(
        "Types once, after the reset: {LINE}\nGives up {} minutes after the reset.",
        GIVE_UP / 60
    );
    Ok(())
}
