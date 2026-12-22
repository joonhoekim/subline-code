//! The event loop. Slow work runs elsewhere and is collected here.
use super::*;

use crate::{layout_store, sessions::Feed, sync};
use crossterm::event;

/// Events taken at once before the window looks at anything else.
const PENDING: usize = 64;

pub fn run(
    terminal: &mut ratatui::DefaultTerminal,
    mut app: App,
    mut store: Option<layout_store::Store>,
) -> io::Result<()> {
    let mut feed = Feed::start();
    let usage = usage::start();
    let previews = panes::Previews::start();
    let mut catalog = app.shared.then(catalog::Watch::start);
    let mut updates = sync::Updates::start();
    app.staging.trash = crate::changes::act::Trash::find();
    app.commits.store = crate::tasks::state_dir().ok();
    app.labels.dir = crate::tasks::state_dir().ok();
    app.forge.requests.drafts.dir = crate::forge::state().ok();
    app.board.watch = Some(crate::decisions::requests::Watch::start());
    let mut dirty = true;
    loop {
        // A press belongs to the frame it was made on. Take what came
        // meanwhile before news from sessions moves the rows below it.
        for _ in 0..PENDING {
            if dirty || !event::poll(Duration::ZERO)? {
                break;
            }
            if !input(&mut app, &mut store, &mut dirty)? {
                return Ok(());
            }
        }
        if let Some(request) = app.edit.take() {
            let result = editor::run(terminal, request);
            // Draw everything again. `clear` would wait for the terminal to tell
            // where the cursor is, and end the window when it does not answer.
            terminal.resize(terminal.size()?.into())?;
            app.current_mut().files.refresh();
            app.error = result.err().map(|e| clean(&e.to_string()));
            dirty = true;
        }
        if let Some(catalog) = &mut catalog {
            dirty |= catalog.tick(&mut app)
        }
        if let Some(update) = feed.latest() {
            let rows = update.map(|update| {
                dirty |= app.end_sessions(&update.ended);
                app.closed.extend(update.closed);
                dirty |= app.workers != update.workers;
                app.workers = update.workers;
                update.rows
            });
            dirty |= app.update(rows);
        }
        if let Ok(snapshot) = usage.try_recv() {
            dirty |= snapshot != app.usage || app.overlay.is::<usage::Details>();
            app.usage = snapshot;
            if app.usage == usage::Usage::default() && app.overlay.is::<usage::Details>() {
                app.close_overlay();
            }
        }
        let now = Instant::now();
        dirty |= app.feedback.expire(now);
        dirty |= app
            .layout
            .next_frame
            .is_some_and(|deadline| now >= deadline);
        dirty |= app.tick();
        if let Some(layout) = &mut store
            && layout.due()
            && let Err(e) = layout.save(&mut app)
        {
            app.failed("Layout saving disabled", &e.to_string());
            store = None;
            dirty = true;
        }
        if !app.trees.is_empty() {
            dirty |= previews.update(&mut app)
        }
        if dirty {
            let mut layout = ui::Layout::default();
            terminal.draw(|frame| layout = ui::draw(frame, &app))?;
            if layout.body.height != app.layout.body.height {
                app.preview_at = Instant::now();
            }
            app.layout = layout;
            dirty = false;
        }
        if app.focus_after_layout() {
            dirty = true;
            continue;
        }
        if updates.tick(&mut app) {
            dirty = true;
            continue;
        }
        if !app.trees.is_empty() {
            previews.schedule(&mut app);
        }
        let wait = match (
            app.waits(),
            app.attached || app.commits.running() || app.branches.running(),
        ) {
            (true, _) => 15,
            (_, true) => 25,
            _ => 160,
        };
        let mut timeout = app.feedback.timeout(Duration::from_millis(wait));
        if let Some(deadline) = app.layout.next_frame {
            timeout = timeout.min(deadline.saturating_duration_since(Instant::now()));
        }
        if event::poll(timeout)? && !input(&mut app, &mut store, &mut dirty)? {
            return Ok(());
        }
    }
}

/// Handle the next event. False when the window closes.
fn input(
    app: &mut App,
    store: &mut Option<layout_store::Store>,
    dirty: &mut bool,
) -> io::Result<bool> {
    let e = event::read()?;
    let motion = matches!(&e, Event::Mouse(m) if m.kind == MouseEventKind::Moved);
    *dirty |= app.redraw_for_input(&e);
    match app.handle(e) {
        Ok(false) => {
            if let Some(layout) = store {
                layout.save(app)?;
            }
            app.notes.finish();
            app.labels.finish().map_err(io::Error::other)?;
            app.pictures.clear();
            return Ok(false);
        }
        Err(err) => {
            app.error = Some(clean(&err));
            *dirty = true
        }
        _ => *dirty |= app.redraw_after_input() && !motion,
    }
    Ok(true)
}
