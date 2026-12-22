//! Fit a standalone picture to a narrower terminal. Keep the wire screen intact:
//! later row deltas, input and cursor coordinates refer to the original grid.
use subline_terminal_proto::{IMAGE_CELL, Screen, Size, flags, image};

pub(super) fn fit(screen: &Screen, size: Size) -> Option<Screen> {
    let [pic] = screen.images.as_slice() else {
        return None;
    };
    let cols = usize::from(screen.cols);
    if cols == 0 || pic.cols == 0 || pic.rows == 0 || screen.modes.mouse || screen.offset != 0 {
        return None;
    }
    let places = image::places(screen);
    let &(start, first) = places.first()?;
    if start % cols != 0 || first.col % cols != 0 {
        return None;
    }
    // Earlier daemons reflowed the right edge onto another physical line.
    // Accept only one contiguous, left-aligned placement, with either clipped
    // or wrapped rows. Never move nearby text, interactive grids or overlays.
    let end = (places.last()?.0 / cols + 1) * cols;
    let cells = screen.cells.get(start..end)?;
    if cells.iter().any(|c| {
        c.link.is_some()
            || c.flags & flags::HIDDEN != 0
            || (c.c != IMAGE_CELL && (c.c != ' ' || c.extra.is_some() || c.flags != 0))
    }) {
        return None;
    }
    let stride = places.iter().map(|(_, p)| p.col + 1).max()?;
    let original = usize::from(pic.cols);
    if stride > original || (stride <= cols && (stride == original || first.row != 0)) {
        return None;
    }
    let physical = stride.div_ceil(cols) * cols;
    for (i, &(index, place)) in places.iter().enumerate() {
        let n = i + first.col;
        if place.id != pic.id
            || place.row != first.row + n / stride
            || place.col != n % stride
            || index + first.col != start + n / stride * physical + place.col
        {
            return None;
        }
    }
    // Use the host cell aspect ratio when available. The session may have
    // started detached with a different default cell size.
    let ratio = if size.cell_width > 0 && size.cell_height > 0 && pic.width > 0 && pic.height > 0 {
        f64::from(pic.height) * f64::from(size.cell_width)
            / (f64::from(pic.width) * f64::from(size.cell_height))
    } else {
        f64::from(pic.rows) / f64::from(pic.cols)
    };
    let max_rows = cells.len() / cols;
    let width = cols
        .min(original)
        .min(((max_rows as f64 / ratio).round() as usize).max(1));
    let rows = ((width as f64 * ratio).round() as usize).clamp(1, max_rows);
    let mut fitted = screen.clone();
    fitted.images[0].cols = width as u16;
    fitted.images[0].rows = rows as u16;
    for (i, cell) in fitted.cells[start..end].iter_mut().enumerate() {
        if i / cols < rows && i % cols < width {
            cell.clone_from(&cells[0]);
            cell.extra = Some(format!(
                "{}{}",
                image::mark(i / cols)?,
                image::mark(i % cols)?
            ));
            if pic.id >> 24 != 0 {
                cell.extra
                    .as_mut()?
                    .push(image::mark((pic.id >> 24) as usize)?);
            }
        } else if cell.c == IMAGE_CELL {
            cell.c = ' ';
            cell.extra = None;
            cell.flags = 0;
        }
    }
    Some(fitted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use subline_terminal_proto::{Cell, Color, ImageRef};

    fn picture(cols: u16, stride: usize) -> Screen {
        let mut screen = super::super::tests::screen(ratatui::layout::Rect::new(0, 0, cols, 4));
        screen.images.push(ImageRef {
            id: 7,
            version: 1,
            width: 8,
            height: 8,
            cols: 4,
            rows: 2,
        });
        let mut blank = Cell {
            c: ' ',
            extra: None,
            fg: Color::Indexed(7),
            bg: Color::Background,
            flags: 0,
            underline: None,
            link: None,
        };
        screen.cells = vec![blank.clone(); usize::from(cols) * 4];
        blank.c = IMAGE_CELL;
        for row in 0..2 {
            for col in 0..stride {
                let i = row * stride.div_ceil(cols as usize) * cols as usize + col;
                blank.extra = Some(format!(
                    "{}{}",
                    image::mark(row).unwrap(),
                    image::mark(col).unwrap()
                ));
                screen.cells[i] = blank.clone();
            }
        }
        screen
    }

    #[test]
    fn fit_clipped_wrapped_and_widened_grids_without_changing_the_wire_image() {
        for (cols, stride, width, rows) in [(3, 3, 3, 2), (3, 4, 3, 2), (5, 3, 4, 2)] {
            let size = Size {
                cols,
                rows: 4,
                cell_width: 8,
                cell_height: 16,
            };
            let source = picture(cols, stride);
            let view = fit(&source, size).unwrap();
            assert_eq!((view.images[0].cols, view.images[0].rows), (width, rows));
            let places = image::places(&view);
            assert_eq!(places.len(), usize::from(width * rows));
            for (index, p) in places {
                assert_eq!(index, p.row * usize::from(cols) + p.col);
            }
            assert_eq!(source.images[0].cols, 4);
            assert_eq!(source.cursor, view.cursor);
        }
    }

    #[test]
    fn rejoin_a_wrapped_picture_when_its_first_row_is_in_history() {
        let mut s = picture(3, 4);
        s.cells.drain(..3);
        s.rows -= 1;
        let size = Size {
            cols: 3,
            rows: 3,
            cell_width: 0,
            cell_height: 0,
        };
        let view = fit(&s, size).unwrap();
        assert_eq!(image::places(&view).len(), 6);
        assert_eq!(view.images[0].cols, 3);
        s.offset = 1;
        assert!(fit(&s, size).is_none());
    }

    #[test]
    fn fitting_a_picture_leaves_mixed_content_and_interactive_programs_alone() {
        let mut s = picture(3, 4);
        let size = Size {
            cols: 3,
            rows: 4,
            cell_width: 0,
            cell_height: 0,
        };
        s.modes.mouse = true;
        assert!(fit(&s, size).is_none());
        s.modes.mouse = false;
        s.cells[4].c = 'x';
        assert!(fit(&s, size).is_none());
    }
}
