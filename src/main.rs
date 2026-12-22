mod add;
mod advice;
mod after_limit;
mod agents;
mod app;
mod artifacts;
mod automation;
mod background;
mod before;
mod blame;
mod branch;
mod browser;
mod catalog;
mod changes;
mod channel;
mod cleanup;
mod cli;
mod config;
mod context_menu;
mod create;
mod daemon;
mod decisions;
mod diff;
mod discovery;
mod dock;
mod doctor;
mod editor;
mod facts;
mod files;
mod find;
mod forge;
mod held;
mod history;
mod include;
mod instructions;
mod jump;
mod keys;
mod labels;
mod launch;
mod layout_store;
mod links;
mod listing;
mod live;
mod logs;
mod notes;
mod notify;
mod overlay;
mod pages;
mod panes;
mod past;
mod phone;
mod picker;
mod pictures;
mod pointer;
mod ports;
mod project_settings;
mod projects;
mod quick;
mod quick_open;
mod registry;
mod remove;
mod resources;
mod saved;
mod search;
mod service;
mod sessions;
mod settings;
mod setup;
mod shell;
mod skill;
mod state_file;
mod sync;
mod tasks;
mod telegram;
#[cfg(test)]
mod testing;
mod theme;
mod tools;
mod transcript;
mod tree;
mod typing;
mod ui;
mod usage;
mod viewport;
mod widgets;
mod workspace;

use app::{Action, App};
use config::{config_dir, setting};
use crossterm::{
    event::{DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture},
    execute,
};
use sessions::clean;
use std::{env, io};
use workspace::{Page, Panel, Worktree};

fn main() -> std::process::ExitCode {
    logs::start();
    match start() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("slc: {}", advice::with(&error.to_string()));
            std::process::ExitCode::FAILURE
        }
    }
}

fn start() -> io::Result<()> {
    let Some(startup) = cli::run(env::args_os().skip(1).collect())? else {
        return Ok(());
    };
    let mut app = App::from_paths(startup.paths, startup.shared)?;
    let preferred = startup.preferred.as_deref().and_then(|p| app.index_at(p));
    if let Some(i) = preferred {
        app.selected = i;
    }
    match settings::Preferences::load() {
        Ok(value) => app.preferences = value,
        Err(e) => app.failed("Settings", &e),
    }
    if let Err(e) = theme::init(app.preferences.theme.preset()) {
        app.failed("Theme", &e);
    }
    if app.error.is_none() && !advice::has_git() {
        let text = "git is not installed or not on PATH. Projects show as plain folders";
        app.error = Some(text.into());
    }
    let keys = keys::load();
    if let Some(problem) = keys.problems.first().filter(|_| app.error.is_none()) {
        let more = match keys.problems.len() {
            1 => String::new(),
            n => format!(" · {} more under Keys in Settings", n - 1),
        };
        app.error = Some(format!("{problem}{more}"));
    }
    keys::install(keys);
    let layout = startup.layout.as_ref().and_then(|key| key.name());
    match channel::server::Server::start(layout.map(str::to_owned)) {
        Ok(server) => app.incoming.server = Some(server),
        Err(e) if app.error.is_none() => {
            let reason = clean(&e.to_string());
            app.error = Some(format!("slc open cannot reach this window · {reason}"));
        }
        Err(_) => {}
    }
    let store = startup.layout.and_then(|key| {
        layout_store::Store::open(key, &mut app, preferred)
            .map_err(|e| {
                app.failed("Layout disabled", &e.to_string());
            })
            .ok()
    });
    let ended = ratatui::run(|terminal| {
        execute!(io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
        let result = app::run(terminal, app, store);
        execute!(io::stdout(), DisableMouseCapture, DisableBracketedPaste)?;
        result
    });
    ended.inspect_err(|e| logs::note("The workbench ended", &e.to_string()))
}
