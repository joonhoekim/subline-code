//! A picture in a file tab: what is known about it, how large it is shown and
//! which part. The pixels are the terminal's business, see `crate::pictures`.
use super::{FileStamp, Preview, place};
use crate::theme;
use image::{ImageDecoder, ImageFormat, metadata::Orientation};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style, Stylize},
    text::Line,
};
use std::{
    cell::Cell,
    fs::File,
    io::{self, BufRead, BufReader, Cursor, Read, Seek},
    path::PathBuf,
};
use subline_terminal_proto::{IMAGE_CELL, image::mark};
use unicode_width::UnicodeWidthStr;

/// Cells that a placement can number in each direction.
const MOST: u32 = subline_terminal_proto::image::MARKS.len() as u32;
/// Of its own size in percent.
const STEPS: &[u32] = &[10, 25, 50, 75, 100, 150, 200, 300, 400, 800];

/// Width and height of a cell in pixels.
pub type CellSize = (u32, u32);

#[derive(Debug, PartialEq)]
pub struct Info {
    format: ImageFormat,
    pub width: u32,
    pub height: u32,
    bytes: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct View {
    /// In percent. None fits the pane and never enlarges.
    zoom: Option<u32>,
    /// The first cell shown.
    at: (u32, u32),
}

#[derive(Debug)]
pub struct Picture {
    pub info: Info,
    view: Cell<View>,
    /// The cells that the whole picture takes, and the part that has room.
    grid: Cell<(u16, u16)>,
    room: Cell<(u16, u16)>,
    percent: Cell<u32>,
}

/// What the terminal has of a picture.
pub enum Shown<'a> {
    /// Its number there.
    Here(u32),
    Coming,
    Never(&'a str),
}

fn name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WebP",
        ImageFormat::Bmp => "BMP",
        _ => "Picture",
    }
}

/// The format of a file that starts like this, if it is a picture that can be
/// shown here.
pub(super) fn format(head: &[u8]) -> Option<ImageFormat> {
    let format = image::guess_format(head).ok()?;
    // Two letters start a BMP file, and a text can start with them as well. The
    // numbers after them always have a zero byte.
    let text = format == ImageFormat::Bmp && !head.contains(&0);
    (format.reading_enabled() && !text).then_some(format)
}

/// The size and the turn of a picture are in this much of a JPEG file, whose
/// decoder would read all of it before it looks.
const HEAD: u64 = 8 << 20;

/// Width and height as the picture is shown. Reads little of any file, because
/// opening a tab waits for this.
fn measure(file: &File, format: ImageFormat) -> image::ImageResult<(u32, u32)> {
    fn look(read: impl BufRead + Seek, format: ImageFormat) -> image::ImageResult<(u32, u32)> {
        let mut decoder = image::ImageReader::with_format(read, format).into_decoder()?;
        let (width, height) = decoder.dimensions();
        // A camera held upright saves the picture lying on its side.
        Ok(match decoder.orientation() {
            Ok(
                Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH,
            ) => (height, width),
            _ => (width, height),
        })
    }
    if format != ImageFormat::Jpeg {
        return look(BufReader::new(file), format);
    }
    let mut head = vec![];
    file.take(HEAD).read_to_end(&mut head)?;
    look(Cursor::new(head), format)
}

impl Picture {
    /// Only the header is read.
    pub(super) fn read(file: File, format: ImageFormat) -> io::Result<Self> {
        let bytes = file.metadata()?.len();
        let (width, height) = measure(&file, format)
            .map_err(|e| format!("Damaged {} · {e}", name(format)))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Self {
            info: Info {
                format,
                width: width.max(1),
                height: height.max(1),
                bytes,
            },
            view: Default::default(),
            grid: Default::default(),
            room: Default::default(),
            percent: Cell::new(100),
        })
    }

    pub(super) fn adopt(&self, old: &Self) {
        self.view.set(old.view.get());
    }

    /// The cells for all of the picture at that size, and the size that was
    /// possible.
    fn cells(&self, percent: u32, cell: CellSize) -> (u32, u32, u32) {
        let (width, height) = (u64::from(self.info.width), u64::from(self.info.height));
        let (cw, ch) = (u64::from(cell.0.max(1)), u64::from(cell.1.max(1)));
        let most = u64::from(MOST);
        let limit = (most * cw * 100 / width)
            .min(most * ch * 100 / height)
            .max(1);
        let percent = u64::from(percent).min(limit);
        let count = |size: u64, cell: u64| (size * percent).div_ceil(cell * 100).clamp(1, most);
        (
            count(width, cw) as u32,
            count(height, ch) as u32,
            percent as u32,
        )
    }

    fn fitting(&self, room: (u16, u16), cell: CellSize) -> u32 {
        let across = u64::from(room.0) * u64::from(cell.0) * 100 / u64::from(self.info.width);
        let down = u64::from(room.1) * u64::from(cell.1) * 100 / u64::from(self.info.height);
        across.min(down).clamp(1, 100) as u32
    }

    /// Larger or smaller by one step.
    pub fn zoom(&self, larger: bool) {
        let mut view = self.view.get();
        let now = self.percent.get();
        let next = if larger {
            STEPS.iter().find(|&&s| s > now)
        } else {
            STEPS.iter().rev().find(|&&s| s < now)
        };
        let Some(&next) = next else {
            return;
        };
        // What is in the middle stays there.
        let room = self.room.get();
        let middle = |at: u32, room: u16| {
            let half = u32::from(room) / 2;
            ((at + half) * next / now.max(1)).saturating_sub(half)
        };
        view.at = (middle(view.at.0, room.0), middle(view.at.1, room.1));
        view.zoom = Some(next);
        self.view.set(view);
    }

    pub fn fit(&self) {
        self.view.set(View::default());
    }

    pub fn is_fitted(&self) -> bool {
        self.view.get().zoom.is_none()
    }

    pub fn percent(&self) -> u32 {
        self.percent.get()
    }

    pub fn pan(&self, right: i32, down: i32) {
        let (mut view, grid, room) = (self.view.get(), self.grid.get(), self.room.get());
        let step = |at: u32, by: i32, all: u16, room: u16| {
            at.saturating_add_signed(by)
                .min(all.saturating_sub(room).into())
        };
        view.at = (
            step(view.at.0, right, grid.0, room.0),
            step(view.at.1, down, grid.1, room.1),
        );
        self.view.set(view);
    }

    /// The grid that the last drawing needs. None before the first one.
    pub fn grid(&self) -> Option<(u16, u16)> {
        Some(self.grid.get()).filter(|grid| grid.0 > 0)
    }

    pub fn summary(&self) -> String {
        let Info {
            format,
            width,
            height,
            bytes,
        } = self.info;
        let size = match bytes {
            0..1024 => format!("{bytes} bytes"),
            _ => place::size(bytes as usize),
        };
        format!("{} · {width}×{height} · {size}", name(format))
    }

    pub fn draw(&self, f: &mut Frame, area: Rect, cell: CellSize, shown: Shown) {
        let p = theme::get();
        let mut rows = area.rows();
        let Some(head) = rows.next() else {
            return;
        };
        let body = Rect {
            y: area.y + 1,
            height: area.height - 1,
            ..area
        };
        let room = (body.width, body.height);
        self.room.set(room);
        let wanted = self.view.get().zoom;
        let wanted = wanted.unwrap_or_else(|| self.fitting(room, cell));
        let (cols, lines, percent) = self.cells(wanted, cell);
        self.grid.set((cols as u16, lines as u16));
        self.percent.set(percent);
        self.pan(0, 0);
        let mut text = self.summary();
        if matches!(shown, Shown::Here(_)) {
            text.push_str(&format!(" · {percent}%"));
        }
        f.render_widget(Line::from(format!("  {text}")).fg(p.muted), head);
        let number = match shown {
            Shown::Here(number) => number,
            Shown::Coming | Shown::Never(_) => {
                let text = match shown {
                    Shown::Never(reason) => reason,
                    _ => "Reading…",
                };
                let row = body.rows().nth(usize::from(body.height) / 2);
                let row = row.unwrap_or_default();
                let short = crate::tree::fit(text, row.width);
                let left = row.width.saturating_sub(short.width() as u16) / 2;
                let at = Rect {
                    x: row.x + left,
                    width: row.width - left,
                    ..row
                };
                f.render_widget(Line::from(short).fg(p.muted), at);
                return;
            }
        };
        let [_, r, g, b] = number.to_be_bytes();
        let ink = Style::new().fg(Color::Rgb(r, g, b));
        let (left, top) = self.view.get().at;
        let across = cols.min(body.width.into()) as u16;
        let down = lines.min(body.height.into()) as u16;
        let x = body.x + (body.width - across) / 2;
        for (y, row) in (body.y..).zip(top..).take(down.into()) {
            for (x, col) in (x..).zip(left..).take(across.into()) {
                let (Some(row), Some(col)) = (mark(row as usize), mark(col as usize)) else {
                    continue;
                };
                f.buffer_mut()[(x, y)]
                    .set_symbol(&format!("{IMAGE_CELL}{row}{col}"))
                    .set_style(ink);
            }
        }
    }
}

/// Everything that names the pixels of a file: another state of it is another
/// picture.
pub type Source = (PathBuf, FileStamp);

impl Preview {
    pub fn picture(&self) -> Option<&Picture> {
        self.picture.as_ref()
    }

    /// Whether the file is meant as a picture, also when none can be shown.
    pub fn is_picture(&self) -> bool {
        let named = || ImageFormat::from_path(&self.path).is_ok_and(|f| f.reading_enabled());
        self.picture.is_some() || self.damaged || named()
    }

    pub fn source(&self) -> Source {
        (self.path.clone(), self.stamp)
    }

    /// The picture and the cells that the last drawing gave it.
    pub fn picture_on_screen(&self) -> Option<(Source, (u16, u16))> {
        Some((self.source(), self.picture()?.grid()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn picture(width: u32, height: u32) -> Picture {
        Picture {
            info: Info {
                format: ImageFormat::Png,
                width,
                height,
                bytes: 2048,
            },
            view: Default::default(),
            grid: Default::default(),
            room: Default::default(),
            percent: Cell::new(100),
        }
    }

    fn draw(p: &Picture, width: u16, height: u16, shown: Shown) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
        let frame = t.draw(|f| p.draw(f, f.area(), (10, 20), shown)).unwrap();
        let row = |y| (0..width).map(move |x| (x, y));
        let text = |y| row(y).map(|at| frame.buffer[at].symbol()).collect();
        (0..height).map(text).collect()
    }

    #[test]
    fn a_picture_fits_its_pane_and_a_small_one_is_not_enlarged() {
        let p = picture(1600, 800);
        draw(&p, 40, 21, Shown::Here(1));
        assert_eq!((p.grid(), p.percent()), (Some((40, 10)), 25));
        let p = picture(100, 40);
        let rows = draw(&p, 40, 21, Shown::Here(1));
        assert_eq!((p.grid(), p.percent()), (Some((10, 2)), 100));
        assert!(
            rows[0].contains("PNG · 100×40 · 2 KiB · 100%"),
            "{}",
            rows[0]
        );
        assert_eq!(rows[1].matches(IMAGE_CELL).count(), 10);
        assert_eq!(rows[3].matches(IMAGE_CELL).count(), 0);
    }

    #[test]
    fn enlarging_keeps_the_middle_and_stops_at_the_edges() {
        let p = picture(1600, 800);
        draw(&p, 40, 21, Shown::Here(1));
        p.zoom(true);
        draw(&p, 40, 21, Shown::Here(1));
        assert_eq!((p.percent(), p.grid()), (50, Some((80, 20))));
        assert_eq!(p.view.get().at, (20, 0));
        p.pan(1000, 1000);
        let rows = draw(&p, 40, 21, Shown::Here(1));
        assert_eq!(p.view.get().at, (40, 0));
        let first = format!("{IMAGE_CELL}{}{}", mark(0).unwrap(), mark(40).unwrap());
        assert!(rows[1].starts_with(&first));
        // Cells are numbered up to a limit.
        for _ in 0..20 {
            p.zoom(true);
            draw(&p, 40, 21, Shown::Here(1));
        }
        assert!(p.grid().unwrap().0 <= MOST as u16);
        p.fit();
        draw(&p, 40, 21, Shown::Here(1));
        assert_eq!(p.percent(), 25);
    }

    #[test]
    fn without_graphics_the_facts_and_the_reason_remain() {
        let p = picture(30, 40);
        let rows = draw(&p, 44, 9, Shown::Never("No graphics here"));
        assert!(rows[0].contains("PNG · 30×40 · 2 KiB") && !rows[0].contains('%'));
        assert!(rows[5].contains("No graphics here"));
        for (width, height) in [(1, 1), (3, 2), (200, 60)] {
            draw(&p, width, height, Shown::Never("No graphics here"));
            draw(&p, width, height, Shown::Here(9));
        }
    }
}
