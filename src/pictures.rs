//! Pictures of open files on their way to the terminal. They go through kitty's
//! graphics protocol like the pictures of a session. The pixels travel in a
//! temporary file, which the terminal deletes, and not through the screen's
//! stream, where a large picture would hold up everything else.
use crate::{
    App,
    files::picture::{CellSize, Shown, Source},
    live, sync,
};
use base64::Engine;
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};
use std::{
    fs::File,
    io::{self, BufReader, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};
use tempfile::TempPath;

/// The terminal takes this many pixels. A larger picture is made smaller.
const PIXELS: u64 = 16 << 20;
/// What decoding one picture may take.
const MEMORY: u64 = 512 << 20;

struct Pixels {
    file: TempPath,
    width: u32,
    height: u32,
}

enum State {
    Decoding(Receiver<Result<Pixels, String>>),
    /// The grid it is placed on. The file is kept until the terminal had time
    /// to read it, and removed with the picture if it never did.
    Sent(Option<(u16, u16)>, #[allow(dead_code)] TempPath),
    Failed(String),
}

struct Entry {
    source: Source,
    number: u32,
    state: State,
}

#[derive(Default)]
pub struct Pictures {
    entries: Vec<Entry>,
    last: u32,
}

/// The size of a cell, or a usual one where the terminal does not tell.
pub fn cell() -> CellSize {
    match live::cell_size() {
        Some((width, height)) if width > 0 && height > 0 => (width.into(), height.into()),
        _ => (8, 16),
    }
}

fn decode(path: &Path) -> Result<Pixels, String> {
    let error = |e: &dyn std::fmt::Display| format!("Cannot show it · {e}");
    let file = File::open(path).map_err(|e| error(&e))?;
    let reader = ImageReader::new(BufReader::new(file));
    let mut reader = reader.with_guessed_format().map_err(|e| error(&e))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| error(&e))?;
    let turned = decoder.orientation().map_err(|e| error(&e))?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|e| error(&e))?;
    picture.apply_orientation(turned);
    let pixels = u64::from(picture.width()) * u64::from(picture.height());
    if pixels > PIXELS {
        let scale = (PIXELS as f64 / pixels as f64).sqrt();
        let size = |n: u32| ((f64::from(n) * scale) as u32).max(1);
        let (width, height) = (size(picture.width()), size(picture.height()));
        picture = picture.resize_exact(width, height, FilterType::Triangle);
    }
    let picture = picture.into_rgba8();
    // The terminal reads and deletes only files with this name in such a folder.
    let mut file = tempfile::Builder::new()
        .prefix("tty-graphics-protocol-")
        .tempfile_in("/tmp")
        .map_err(|e| error(&e))?;
    file.write_all(picture.as_raw()).map_err(|e| error(&e))?;
    Ok(Pixels {
        file: file.into_temp_path(),
        width: picture.width(),
        height: picture.height(),
    })
}

impl Pictures {
    /// Bring the terminal up to date with what is on screen. `wanted` are the
    /// visible pictures and the cells of each. True when the screen changed.
    fn sync(&mut self, wanted: &[(Source, (u16, u16))], out: &mut impl Write) -> io::Result<bool> {
        let mut changed = false;
        for entry in self.entries.extract_if(.., |e| {
            !wanted.iter().any(|(source, _)| *source == e.source)
        }) {
            if matches!(entry.state, State::Sent(..)) {
                write!(out, "\x1b_Ga=d,d=I,i={},q=2\x1b\\", entry.number)?;
            }
        }
        for (source, grid) in wanted {
            let Some(entry) = self.entries.iter_mut().find(|e| e.source == *source) else {
                let (send, receive) = mpsc::channel();
                let path = source.0.clone();
                thread::spawn(move || send.send(decode(&path)));
                self.last += 1;
                self.entries.push(Entry {
                    source: source.clone(),
                    // Far from the numbers that a session's pictures get.
                    number: 0xc0_0000 | self.last & 0x3f_ffff,
                    state: State::Decoding(receive),
                });
                continue;
            };
            let number = entry.number;
            if let State::Decoding(receive) = &entry.state {
                entry.state = match receive.try_recv() {
                    Err(TryRecvError::Empty) => continue,
                    Ok(Ok(pixels)) => {
                        let name = pixels.file.as_os_str().as_bytes();
                        let name = base64::engine::general_purpose::STANDARD.encode(name);
                        let (width, height) = (pixels.width, pixels.height);
                        write!(
                            out,
                            "\x1b_Ga=t,t=t,f=32,i={number},s={width},v={height},q=2;{name}\x1b\\"
                        )?;
                        State::Sent(None, pixels.file)
                    }
                    Ok(Err(error)) => State::Failed(error),
                    Err(TryRecvError::Disconnected) => State::Failed("Cannot show it".into()),
                };
                changed = true;
            }
            if let State::Sent(placed, _) = &mut entry.state
                && *placed != Some(*grid)
            {
                let (cols, rows) = grid;
                write!(
                    out,
                    "\x1b_Ga=p,U=1,i={number},p=1,c={cols},r={rows},q=2\x1b\\"
                )?;
                *placed = Some(*grid);
                changed = true;
            }
        }
        out.flush()?;
        Ok(changed)
    }

    pub fn shown(&self, source: &Source) -> Shown<'_> {
        if !live::supports_web() {
            return Shown::Never("Pictures show in a window of subline-terminal on this computer");
        }
        match self.entries.iter().find(|e| e.source == *source) {
            Some(Entry {
                state: State::Failed(error),
                ..
            }) => Shown::Never(error),
            Some(Entry {
                state: State::Sent(Some(_), _),
                number,
                ..
            }) => Shown::Here(*number),
            _ => Shown::Coming,
        }
    }

    pub fn waiting(&self) -> bool {
        let mut entries = self.entries.iter();
        entries.any(|e| matches!(e.state, State::Decoding(_)))
    }

    /// Take every picture back when the window ends.
    pub fn clear(&mut self) {
        let _ = self.sync(&[], &mut io::stdout().lock());
    }
}

impl App {
    pub fn poll_pictures(&mut self) -> bool {
        if self.trees.is_empty() || !live::supports_web() {
            return false;
        }
        let wanted: Vec<_> = sync::panes(self)
            .filter_map(|(i, _)| self.file_preview(i)?.picture_on_screen())
            .collect();
        if wanted.is_empty() && self.pictures.entries.is_empty() {
            return false;
        }
        let mut out = io::BufWriter::new(io::stdout().lock());
        self.pictures.sync(&wanted, &mut out).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Preview;
    use std::time::{Duration, Instant};

    /// Write a picture and return what the window knows of it.
    fn source(dir: &Path, name: &str, width: u32, height: u32) -> Source {
        let path = dir.join(name);
        let picture = DynamicImage::new_rgb8(width, height);
        picture.save(&path).unwrap();
        Preview::load(&path, 0).unwrap().source()
    }

    fn run(pictures: &mut Pictures, wanted: &[(Source, (u16, u16))]) -> String {
        let mut out = vec![];
        let start = Instant::now();
        loop {
            pictures.sync(wanted, &mut out).unwrap();
            if !pictures.waiting() {
                return String::from_utf8(out).unwrap();
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_picture_is_sent_once_placed_again_and_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for name in ["a.png", "a.jpg", "a.gif", "a.bmp", "a.webp"] {
            let source = source(&root, name, 30, 20);
            let mut pictures = Pictures::default();
            let sent = run(&mut pictures, &[(source.clone(), (3, 1))]);
            assert!(
                sent.contains("a=t,t=t,f=32") && sent.contains("s=30,v=20"),
                "{sent}"
            );
            assert!(sent.contains("U=1") && sent.contains("c=3,r=1"), "{sent}");
            let State::Sent(_, file) = &pictures.entries[0].state else {
                panic!("{name} was not sent");
            };
            let path = file.to_path_buf();
            assert_eq!(path.metadata().unwrap().len(), 30 * 20 * 4);
            let again = run(&mut pictures, &[(source.clone(), (6, 2))]);
            assert!(again.contains("a=p") && !again.contains("a=t"), "{again}");
            assert_eq!(run(&mut pictures, &[(source, (6, 2))]), "");
            assert!(run(&mut pictures, &[]).contains("a=d,d=I"));
            // The terminal deletes the file. If it never did, it goes now.
            assert!(!path.exists() && pictures.entries.is_empty());
        }
    }

    #[test]
    fn a_very_large_picture_is_made_smaller_and_a_damaged_one_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("large.png");
        DynamicImage::new_luma8(8000, 3000).save(&path).unwrap();
        let pixels = decode(&path).unwrap();
        assert!(u64::from(pixels.width) * u64::from(pixels.height) <= PIXELS);
        assert_eq!(pixels.width / 100, pixels.height * 8 / 300);
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..60]).unwrap();
        assert!(decode(&path).is_err());
    }
}
