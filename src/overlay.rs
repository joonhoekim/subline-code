//! The one modal in front of the workbench: a dialog, a form or a menu.
//! While it is open it receives every key, click and paste.
use crate::{App, sessions::clean, ui::Layout};
use crossterm::event::Event;
use ratatui::Frame;
use std::any::Any;

/// What happens to the modal after an event.
pub enum Flow {
    Stay,
    Close,
    /// Close, then continue with the window. It may open another modal. False
    /// ends the program.
    Then(Next),
}

type Next = Box<dyn FnOnce(&mut App) -> Result<bool, String>>;

impl Flow {
    pub fn then(next: impl FnOnce(&mut App) -> Result<bool, String> + 'static) -> Self {
        Self::Then(Box::new(next))
    }
}

pub trait Overlay: Any {
    /// Draw over the finished workbench. The minimum window is 44 × 10. Clear
    /// the area with `ClearOverlay`, and clear `layout.targets` before adding
    /// buttons of your own.
    fn draw(&self, f: &mut Frame, layout: &mut Layout, app: &App);

    /// An error keeps the modal open and appears in the status line.
    fn event(&mut self, app: &mut App, event: Event) -> Result<Flow, String>;

    /// Collect the result of a thread. None when nothing changed.
    fn poll(&mut self, _: &mut App) -> Option<Flow> {
        None
    }

    /// The window has a new size and is not drawn yet.
    fn resized(&mut self, _: &mut App) -> Flow {
        Flow::Stay
    }

    /// Undo a preview when something other than an event closes the modal.
    fn dismissed(&mut self, _: &mut App) {}

    /// Redraw for pointer movement, for a row that follows the pointer.
    fn follows_pointer(&self) -> bool {
        false
    }

    /// A result of a thread is due, so look for it often.
    fn waits(&self) -> bool {
        false
    }

    /// Leave out the highlight of buttons under the pointer.
    fn hides_feedback(&self) -> bool {
        false
    }

    /// Stay open behind the notice that a session stopped.
    fn outlives_session(&self) -> bool {
        false
    }

    /// Changes to the project list by other windows wait until it closes.
    fn holds_projects(&self) -> bool {
        false
    }

    /// Close when the selected worktree disappears.
    fn needs_worktree(&self) -> bool {
        false
    }
}

#[derive(Default)]
pub struct Slot(Option<Box<dyn Overlay>>);

impl Slot {
    pub fn open(&mut self, overlay: impl Overlay) {
        self.0 = Some(Box::new(overlay));
    }

    pub fn current(&self) -> Option<&dyn Overlay> {
        self.0.as_deref()
    }

    pub fn get<T: Overlay>(&self) -> Option<&T> {
        (self.current()? as &dyn Any).downcast_ref()
    }

    #[cfg(test)]
    pub fn get_mut<T: Overlay>(&mut self) -> Option<&mut T> {
        (self.0.as_deref_mut()? as &mut dyn Any).downcast_mut()
    }

    pub fn is<T: Overlay>(&self) -> bool {
        self.get::<T>().is_some()
    }

    pub fn is_open(&self) -> bool {
        self.0.is_some()
    }

    pub fn has(&self, property: fn(&dyn Overlay) -> bool) -> bool {
        self.current().is_some_and(property)
    }
}

impl App {
    pub fn close_overlay(&mut self) {
        if let Some(mut overlay) = self.overlay.0.take() {
            overlay.dismissed(self);
        }
    }

    pub fn overlay_event(&mut self, event: Event) -> Result<bool, String> {
        // Taken out of the window so that it can change the rest of it.
        let Some(mut overlay) = self.overlay.0.take() else {
            return Ok(true);
        };
        match overlay.event(self, event) {
            Ok(flow) => self.follow(overlay, flow),
            Err(error) => {
                self.overlay.0 = Some(overlay);
                Err(error)
            }
        }
    }

    pub fn poll_overlay(&mut self) -> bool {
        let Some(mut overlay) = self.overlay.0.take() else {
            return false;
        };
        let Some(flow) = overlay.poll(self) else {
            self.overlay.0 = Some(overlay);
            return false;
        };
        if let Err(error) = self.follow(overlay, flow) {
            self.error = Some(clean(&error));
        }
        true
    }

    pub fn resize_overlay(&mut self) -> Result<bool, String> {
        let Some(mut overlay) = self.overlay.0.take() else {
            return Ok(true);
        };
        let flow = overlay.resized(self);
        self.follow(overlay, flow)
    }

    fn follow(&mut self, overlay: Box<dyn Overlay>, flow: Flow) -> Result<bool, String> {
        match flow {
            Flow::Stay => self.overlay.0 = Some(overlay),
            Flow::Close => {}
            Flow::Then(next) => return next(self),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode as Key;

    struct Probe;

    impl Overlay for Probe {
        fn draw(&self, _: &mut Frame, _: &mut Layout, _: &App) {}

        fn event(&mut self, _: &mut App, event: Event) -> Result<Flow, String> {
            match event {
                Event::Key(k) if k.code == Key::Esc => Ok(Flow::Close),
                Event::Key(_) => Ok(Flow::then(|app| {
                    app.overlay.open(crate::ui::Help::default());
                    Ok(true)
                })),
                _ => Err("no".into()),
            }
        }

        fn dismissed(&mut self, app: &mut App) {
            app.wide = true;
        }
    }

    #[test]
    fn a_modal_stays_on_errors_hands_over_and_undoes_only_when_dismissed() {
        let mut app = App::new(vec![]).unwrap();
        app.overlay.open(Probe);
        assert!(app.handle(Event::Paste("x".into())).is_err());
        assert!(app.overlay.is::<Probe>());
        app.handle(Event::Key(Key::Char('q').into())).unwrap();
        assert!(app.overlay.is::<crate::ui::Help>());
        app.overlay.open(Probe);
        app.handle(Event::Key(Key::Esc.into())).unwrap();
        assert!(!app.overlay.is_open() && !app.wide);
        app.overlay.open(Probe);
        app.interrupted = true;
        app.handle(Event::Paste("x".into())).unwrap();
        assert!(!app.overlay.is_open() && app.wide);
    }
}
