//! One HTTPS request through `curl`. Address and body go in on stdin, as other
//! users can read the arguments of a program and the address holds the token.
use crate::Failure;
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

/// The longest answer that is read.
const LIMIT: u64 = 8 * 1024 * 1024;

/// A value in a configuration file of curl.
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Whether an address leads to this machine. Text after the port could name
/// another host, as in `http://127.0.0.1:80@example.org`.
pub fn local(url: &str) -> bool {
    let rest = url.strip_prefix("http://127.0.0.1:").unwrap_or_default();
    let port = rest.split('/').next().unwrap_or_default();
    port.parse::<u16>().is_ok()
}

/// Post JSON and return the body of the answer, whatever its status is.
pub fn post(url: &str, json: &str, time: Duration) -> Result<Vec<u8>, Failure> {
    // Plain HTTP is for a server on this machine, as in the tests.
    let local = local(url);
    let config = format!(
        "url = {}\ndata-raw = {}\nheader = \"Content-Type: application/json\"\n\
         silent\nshow-error\nproto = \"={}\"\nmax-time = {}\nconnect-timeout = 15\n",
        quoted(url),
        quoted(json),
        if local { "http" } else { "https" },
        time.as_secs().max(1),
    );
    let mut command = Command::new("curl");
    // -q comes first: the user's .curlrc could log or redirect the request.
    command
        .args(["-q", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if local {
        command.args(["--noproxy", "*"]);
    }
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe. A request ends with the program.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            }
        });
    }
    let other = |e: io::Error| Failure::Network(e.to_string());
    let mut child = command.spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => Failure::Missing,
        _ => other(e),
    })?;
    let mut stdin = child.stdin.take().expect("piped");
    // curl reads all of it before it writes anything.
    let written = stdin.write_all(config.as_bytes());
    drop(stdin);
    let errors = child.stderr.take().expect("piped");
    let errors = thread::spawn(move || {
        let mut text = vec![];
        let _ = errors.take(4096).read_to_end(&mut text);
        String::from_utf8_lossy(&text).trim().to_owned()
    });
    let mut body = vec![];
    let mut stdout = child.stdout.take().expect("piped").take(LIMIT + 1);
    let read = stdout.read_to_end(&mut body);
    if read.is_err() || body.len() as u64 > LIMIT {
        let _ = child.kill();
    }
    let status = child.wait().map_err(other)?;
    let errors = errors.join().unwrap_or_default();
    if body.len() as u64 > LIMIT {
        return Err(Failure::Network("the answer is too long".into()));
    }
    if !status.success() {
        return Err(Failure::Network(match errors.is_empty() {
            true => format!("curl ended with {status}"),
            false => errors,
        }));
    }
    written.and(read).map_err(other)?;
    Ok(body)
}

#[cfg(test)]
#[test]
fn only_an_address_of_this_machine_is_local() {
    assert!(local("http://127.0.0.1:8080") && local("http://127.0.0.1:8080/bot1:x/getMe"));
    for other in [
        "http://127.0.0.1:80@example.org/",
        "http://127.0.0.1:",
        "http://127.0.0.1:x@example.org:80/",
        "http://127.0.0.1:80?@example.org",
        "http://127.0.0.1.example.org:80/",
        "https://api.telegram.org/",
    ] {
        assert!(!local(other), "{other}");
    }
}

#[cfg(test)]
#[test]
fn a_value_cannot_add_an_option_to_the_request() {
    let text = "a\"\noutput = \"/tmp/x\\\t\r";
    assert_eq!(quoted(text), r#""a\"\noutput = \"/tmp/x\\\t\r""#);
}
