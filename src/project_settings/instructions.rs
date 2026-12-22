//! The table `[instructions.NAME]`: which agent gets a kind of work and what
//! it is told. A repository can suggest a text, which waits for approval. It
//! cannot choose the agent, because that decides who gets the code.
use super::{
    agents::child,
    file::{plain, put},
    keys::Value,
};
use crate::instructions::{Instruction, TABLE, Work, check};
use std::ops::Range;
use toml_edit::{Item, Table};

type Wrong = (String, Option<Range<usize>>, String);

pub fn read(id: &str, item: &Item, shared: bool) -> (Instruction, Vec<Wrong>) {
    let mut found = Instruction::default();
    let mut wrong = vec![];
    if Work::find(id).is_none() {
        let names: Vec<_> = Work::ALL.iter().map(|w| w.id()).collect();
        let message = format!("Unknown instruction. Use one of {}", names.join(", "));
        return (found, vec![(String::new(), item.span(), message)]);
    }
    let Some(table) = item.as_table_like() else {
        let message = "Expected table".to_owned();
        return (found, vec![(String::new(), item.span(), message)]);
    };
    for (name, item) in table.iter() {
        let at = table.key(name).and_then(|k| k.span()).or(item.span());
        let value = plain(item).ok_or_else(|| "Expected text in quotes".to_owned());
        let result = match name {
            "agent" if shared => Err("A shared file cannot choose the agent".into()),
            "agent" => value.map(|v| found.agent = Some(v)),
            "text" => value.and_then(|v| {
                check(&v)?;
                found.text = Some(v);
                Ok(())
            }),
            _ => Err("Unknown option. Use agent or text".into()),
        };
        if let Err(message) = result {
            wrong.push((format!(".{name}"), at, message));
        }
    }
    (found, wrong)
}

pub fn write(root: &mut Table, id: &str, new: &Instruction) -> Result<(), String> {
    let table = child(child(root, TABLE)?, id)?;
    for (name, value) in [("agent", &new.agent), ("text", &new.text)] {
        match value {
            Some(value) => put(table, name, Value::Text(value.clone())),
            None => drop(table.remove(name)),
        }
    }
    if table.is_empty() {
        let all = child(root, TABLE)?;
        all.remove(id);
        if all.is_empty() {
            root.remove(TABLE);
        }
    }
    Ok(())
}
