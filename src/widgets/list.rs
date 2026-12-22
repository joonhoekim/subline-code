//! The selected row of a list and the part of it on screen. The wheel moves
//! only the view. The next key brings the selection back.
use crate::viewport::Viewport;
use crossterm::event::{KeyCode as Key, KeyEvent};

#[derive(Default)]
pub struct List {
    pub index: usize,
    view: Viewport,
}

impl List {
    /// Start over for other rows, with `index` selected.
    pub fn reset(&mut self, index: usize) {
        *self = Self {
            index,
            ..Self::default()
        };
    }

    pub fn select(&mut self, index: usize) {
        self.index = index;
        self.view.follow();
    }

    pub fn step(&mut self, delta: isize, count: usize) {
        self.select(
            self.index
                .saturating_add_signed(delta)
                .min(count.saturating_sub(1)),
        );
    }

    /// True when the key moved the selection.
    pub fn key(&mut self, key: &KeyEvent, count: usize, page: usize) -> bool {
        let page = page.max(1) as isize;
        let delta = match key.code {
            Key::Up => -1,
            Key::Down => 1,
            Key::PageUp => -page,
            Key::PageDown => page,
            Key::Home => isize::MIN,
            Key::End => isize::MAX,
            _ => return false,
        };
        self.step(delta, count);
        true
    }

    pub fn scroll(&mut self, delta: i32) {
        self.view.scroll(delta);
    }

    /// The first row to draw. Call it with the rows and height of each frame.
    pub fn first(&self, count: usize, capacity: usize) -> usize {
        self.first_of(count, capacity, self.index)
    }

    /// For a list with lines that are no rows: `line` is that of the selection.
    pub fn first_of(&self, count: usize, capacity: usize, line: usize) -> usize {
        self.view.layout(count, capacity, line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_stop_at_the_ends_and_the_wheel_leaves_the_selection() {
        let mut list = List::default();
        let press = |list: &mut List, code: Key| list.key(&code.into(), 20, 5);
        press(&mut list, Key::PageDown);
        assert_eq!((list.index, list.first(20, 5)), (5, 1));
        list.scroll(6);
        assert_eq!((list.index, list.first(20, 5)), (5, 7));
        press(&mut list, Key::Up);
        assert_eq!((list.index, list.first(20, 5)), (4, 4));
        press(&mut list, Key::End);
        press(&mut list, Key::Down);
        assert_eq!((list.index, list.first(20, 5)), (19, 15));
        press(&mut list, Key::Home);
        press(&mut list, Key::Up);
        assert_eq!((list.index, list.first(20, 5)), (0, 0));
        assert!(!press(&mut list, Key::Enter));
        list.step(1, 0);
        assert_eq!((list.index, list.first(0, 5)), (0, 0));
    }
}
