//! Review links come from a specific submission, never from arbitrary text.
use super::{InboxItem, InboxKind, Options, Store, is_worker, state_dir};
use anyhow::{Context, Result, bail, ensure};
use std::{
    process::{Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

fn url(item: &InboxItem) -> Result<&str> {
    let InboxKind::Review {
        preview: Some(url), ..
    } = &item.kind
    else {
        bail!("no preview for R{}", item.run)
    };
    subline_core::validate_preview(url)?;
    Ok(url)
}

pub(super) fn run(db: &Store, run: i64, mut options: Options) -> Result<()> {
    let open = options.flag("--open");
    let screenshot = options.take("--screenshot")?;
    ensure!(
        !open || screenshot.is_none(),
        "choose --open or --screenshot"
    );
    options.done()?;
    let item = db
        .inbox(None)?
        .into_iter()
        .find(|i| i.run == run && matches!(i.kind, InboxKind::Review { .. }))
        .with_context(|| format!("no pending review for R{run}"))?;
    if (open || screenshot.is_some()) && crate::launch::local_only() {
        subline_core::browser_origin(url(&item)?, true)?;
    }
    if let Some(path) = screenshot {
        let InboxKind::Review {
            tab: Some(instance),
            ..
        } = &item.kind
        else {
            bail!("no live tab for R{run}")
        };
        super::browser::review(db, run, instance, Some(&path))
    } else if open {
        open_preview(&item)
    } else {
        println!("{}", url(&item)?);
        Ok(())
    }
}

fn open_preview(item: &InboxItem) -> Result<()> {
    ensure!(!is_worker(), "only the lead can open a review");
    let url = url(item)?;
    ensure!(item.root.is_dir(), "worktree unavailable");
    let db = Store::reader(&state_dir()?)?.context("task database unavailable")?;
    ensure!(
        db.inbox(Some(std::slice::from_ref(&item.root)))?
            .contains(item),
        "review changed, run slc task inbox again"
    );
    if let InboxKind::Review {
        tab: Some(instance),
        ..
    } = &item.kind
    {
        return super::browser::review(&db, item.run, instance, None);
    }
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot start {opener}"))?;
    // Some desktop openers remain attached until the browser closes.
    // Surface immediate failures and reap a longer-lived process off the UI thread.
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait());
    });
    match rx.recv_timeout(Duration::from_millis(350)) {
        Ok(result) => {
            let status = result?;
            ensure!(status.success(), "{opener} failed ({status})");
        }
        Err(RecvTimeoutError::Disconnected) => bail!("lost {opener} status"),
        Err(RecvTimeoutError::Timeout) => {}
    }
    Ok(())
}
