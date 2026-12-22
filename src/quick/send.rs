//! Put text into a running session. The daemon keeps what others type out of
//! it meanwhile and says whether the user has a draft there.
use crate::{live::pasted, sessions};
use std::{
    io, thread,
    time::{Duration, Instant},
};
use subline_terminal_proto::{self as wire, Act, Modes, Notice, Request, SessionId, Stream};

/// How far apart two keys are that a program is to read as two.
const APART: Duration = Duration::from_millis(50);
const HELD: Duration = Duration::from_secs(3);

fn ask<T>(
    socket: &mut Stream,
    id: SessionId,
    act: Act,
    answer: impl Fn(Notice) -> Option<T>,
) -> io::Result<T> {
    wire::write(socket, &Request::numbered(id, act))?;
    loop {
        if let Some(found) = answer(sessions::receive(socket)?) {
            return Ok(found);
        }
    }
}

fn hold(socket: &mut Stream, id: SessionId, unless_draft: bool) -> Result<(), String> {
    let start = Instant::now();
    loop {
        let (taken, draft) = ask(socket, id, Act::Hold { unless_draft }, |n| match n {
            Notice::Held { taken, draft } => Some((taken, draft)),
            _ => None,
        })
        .map_err(|e| e.to_string())?;
        if taken {
            return Ok(());
        }
        if draft {
            return Err("Send or clear your text in the session first".into());
        }
        if start.elapsed() > HELD {
            return Err("Another program is typing into the session. Try again".into());
        }
        thread::sleep(APART);
    }
}

fn bytes(text: &str, modes: Modes, enter: bool) -> Result<Vec<u8>, String> {
    let text = text.trim_end_matches('\n');
    if !enter && !modes.bracketed_paste && text.contains('\n') {
        return Err("The program there would run each line. Use a new tab or one line".into());
    }
    Ok(pasted(text, modes).into_bytes())
}

/// Without `enter` the text joins whatever the user is typing. With it the
/// text is sent, so a draft makes it an error and nothing is typed.
pub fn send(id: u64, text: &str, enter: bool) -> Result<(), String> {
    let failed = |e: io::Error| e.to_string();
    let id = SessionId(id);
    let mut socket = sessions::connect().map_err(failed)?;
    let look = Act::Peek { offset: 0, rows: 1 };
    let modes = ask(&mut socket, id, look, |n| match n {
        Notice::Peek { screen, .. } => Some(screen.map(|s| s.modes)),
        _ => None,
    })
    .map_err(failed)?
    .ok_or("The session is gone")?;
    let bytes = bytes(text, modes, enter)?;
    hold(&mut socket, id, enter)?;
    let send = |bytes| Act::Send { bytes, from: None };
    let typed = (|| {
        sessions::act(&mut socket, id, send(bytes))?;
        if enter {
            thread::sleep(APART);
            sessions::act(&mut socket, id, send(b"\r".to_vec()))?;
        }
        sessions::act(&mut socket, id, Act::Release)
    })();
    typed.map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_lines_need_a_program_that_knows_a_paste() {
        let plain = Modes::default();
        let paste = Modes {
            bracketed_paste: true,
            ..plain
        };
        assert!(bytes("a\nb", plain, false).is_err());
        assert_eq!(bytes("a\nb\n", plain, true).unwrap(), b"a\rb");
        assert_eq!(bytes("ls\n", plain, false).unwrap(), b"ls");
        assert_eq!(
            bytes("a\nb", paste, false).unwrap(),
            b"\x1b[200~a\rb\x1b[201~"
        );
    }
}
