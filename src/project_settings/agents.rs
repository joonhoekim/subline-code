//! The table `[agents.NAME]`: how an agent starts. The user's files take every
//! option. A repository can only suggest a model and an effort, because
//! arguments, variables and permissions decide what runs without a question.
use super::{
    file::{plain, put},
    keys::Value,
};
use crate::agents::options::{NAMES, Options};
use std::ops::Range;
use toml_edit::{Item, Table, TableLike};

pub const TABLE: &str = "agents";
const SHAREABLE: [&str; 2] = ["model", "effort"];

fn refused(option: &str) -> String {
    format!("A shared file sets only model and effort of an agent, not {option}")
}

/// What is wrong at an option: its name after a dot, its place and why.
type Wrong = (String, Option<Range<usize>>, String);

pub fn read(item: &Item, shared: bool) -> (Options, Vec<Wrong>) {
    let mut options = Options::default();
    let mut wrong = vec![];
    let Some(table) = item.as_table_like() else {
        return (
            options,
            vec![(String::new(), item.span(), "Expected table".into())],
        );
    };
    for (name, item) in table.iter() {
        let at = table.key(name).and_then(|k| k.span()).or(item.span());
        let mut fail = |name: &str, message| wrong.push((format!(".{name}"), at.clone(), message));
        if shared && !SHAREABLE.contains(&name) {
            fail(name, refused(name));
            continue;
        }
        if name == "env" {
            let Some(variables) = item.as_table_like() else {
                fail(name, "Expected table".into());
                continue;
            };
            for (name, item) in variables.iter() {
                let name = format!("env.{name}");
                let value = plain(item).ok_or("Expected text in quotes".to_owned());
                if let Err(e) = value.and_then(|v| options.set(&name, Some(vec![v]))) {
                    fail(&name, e);
                }
            }
            continue;
        }
        let words = match name {
            "args" => item.as_array().and_then(|list| {
                let words = list.iter().map(|v| v.as_str().map(str::to_owned));
                words.collect::<Option<Vec<_>>>()
            }),
            _ => item.as_str().map(|text| vec![text.to_owned()]),
        };
        let kind = if name == "args" { "list" } else { "text" };
        let mut next = options.clone();
        let result = match words {
            _ if !NAMES.contains(&name) => next.set(name, None),
            None => Err(format!("Expected {kind}")),
            words => next.set(name, words).and_then(|()| next.plain()),
        };
        match result {
            Ok(()) => options = next,
            Err(e) => fail(name, e),
        }
    }
    (options, wrong)
}

pub(super) fn child<'a>(
    table: &'a mut dyn TableLike,
    name: &str,
) -> Result<&'a mut dyn TableLike, String> {
    if table.get(name).is_none() {
        let mut new = Table::new();
        // Its own heading would be an empty line about nothing.
        new.set_implicit(true);
        table.insert(name, Item::Table(new));
    }
    let item = table.get_mut(name).and_then(Item::as_table_like_mut);
    item.ok_or_else(|| format!("{name} · Expected table"))
}

pub fn write(root: &mut Table, shared: bool, agent: &str, options: &Options) -> Result<(), String> {
    options.plain()?;
    let table = child(child(root, TABLE)?, agent)?;
    for name in NAMES {
        let value = match (name, &options.args) {
            ("args", args) => args.clone().map(Value::List),
            _ => options.text(name).map(Value::Text),
        };
        match value {
            Some(_) if shared && !SHAREABLE.contains(&name) => return Err(refused(name)),
            Some(value) => put(table, name, value),
            None => drop(table.remove(name)),
        }
    }
    if options.env.is_empty() {
        table.remove("env");
    } else if shared {
        return Err(refused("env"));
    } else {
        let variables = child(table, "env")?;
        let gone: Vec<_> = variables
            .iter()
            .map(|(name, _)| name.to_owned())
            .filter(|name| !options.env.contains_key(name))
            .collect();
        for name in gone {
            variables.remove(&name);
        }
        for (name, value) in &options.env {
            put(variables, name, Value::Text(value.clone()));
        }
    }
    if table.is_empty() {
        let all = child(root, TABLE)?;
        all.remove(agent);
        if all.is_empty() {
            root.remove(TABLE);
        }
    }
    Ok(())
}
