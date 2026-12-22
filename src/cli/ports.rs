//! Listening ports of the local sessions.
use super::Command;
use crate::{ports, sessions};
use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, Write},
};
use subline_terminal_proto as wire;

pub(super) const COMMAND: Command = Command {
    about: "List the TCP ports that sessions listen on",
    usage: "slc ports [--json] [SESSION]",
    notes: "",
    own_help: true,
    claims: |args| args[0] == "ports",
    run: |args| Ok(run(&args[1..])?),
};

const USAGE: &str = "Usage: slc ports [--json] [SESSION]";

fn run(args: &[OsString]) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput, USAGE);
    let mut json = false;
    let mut target = None;
    for arg in args {
        match arg.to_str().ok_or_else(invalid)? {
            "--help" | "-h" if args.len() == 1 => {
                println!("{USAGE}\nList local listening TCP ports by session name or numeric ID.");
                return Ok(());
            }
            "--json" if !json => json = true,
            value if !value.is_empty() && !value.starts_with('-') && target.is_none() => {
                target = Some(value)
            }
            _ => return Err(invalid()),
        }
    }
    if let Some(host) = wire::remote::host() {
        return Err(io::Error::other(format!(
            "slc lists the ports of this machine's sessions: \
             `subline-terminal remote {host} --ports` lists those of {host}"
        )));
    }
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err(io::Error::other(
            "TCP listener discovery unavailable on this platform",
        ));
    }
    let mut socket = sessions::connect()?;
    let mut list = sessions::list(&mut socket)?;
    list.retain(|s| s.ended.is_none());
    if let Some(value) = target {
        let by_id = match value {
            "." => wire::env::own_session(),
            _ => value
                .strip_prefix('#')
                .unwrap_or(value)
                .parse::<wire::SessionId>()
                .ok(),
        };
        let selected = list
            .iter()
            .find(|s| s.name == value)
            .or_else(|| list.iter().find(|s| Some(s.id) == by_id))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No such live session"))?;
        let id = selected.id;
        list.retain(|s| s.id == id);
    } else {
        // The current shell may report this very command as its foreground program.
        list.retain(|s| !s.name.starts_with("slc-view-"));
    }
    let before = ports::roots(&socket, &list);
    let found = ports::scan(&before);
    if !before.is_empty() {
        let original: HashMap<_, _> = list.iter().map(|s| (s.id, s.pid)).collect();
        list = sessions::list(&mut socket)?;
        list.retain(|s| s.ended.is_none() && original.get(&s.id) == Some(&s.pid));
        if target.is_some() && list.is_empty() {
            return Err(io::Error::other(
                "Session exited or changed during discovery",
            ));
        }
    }
    let mut output = io::stdout().lock();
    let mut rows = Vec::new();
    for s in list {
        let ports = before
            .get(&s.id.0)
            .filter(|p| p.current())
            .and_then(|p| found.get(p));
        if json {
            rows.push(serde_json::json!({"id":s.id.0,"name":s.name,"ports":ports}));
        } else {
            let detail = match ports {
                None => "unavailable".to_owned(),
                Some(p) if p.is_empty() => "none".to_owned(),
                Some(p) => numbers(p),
            };
            writeln!(
                output,
                "{}  {}  TCP {detail}",
                s.id,
                sessions::clean(&s.name)
            )?;
        }
    }
    if json {
        writeln!(output, "{}", serde_json::Value::Array(rows))?;
    }
    Ok(())
}

fn numbers(ports: &[u16]) -> String {
    ports
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}
