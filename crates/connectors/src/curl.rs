//! One HTTPS request through `curl`. Address and body go in on stdin, as other
//! users can read the arguments of a program and the address holds the token.
use crate::Failure;
use std::{
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

/// The longest answer that is read.
const LIMIT: u64 = 8 * 1024 * 1024;

/// A value in a configuration file of curl. A path need not be UTF-8.
fn quoted(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for b in text {
        match b {
            b'\\' => out.extend(b"\\\\"),
            b'"' => out.extend(b"\\\""),
            b'\n' => out.extend(b"\\n"),
            b'\r' => out.extend(b"\\r"),
            b'\t' => out.extend(b"\\t"),
            b => out.push(*b),
        }
    }
    out.push(b'"');
    out
}

/// A name or a path inside the value of a form, which has marks of its own.
fn in_form(text: &[u8]) -> Vec<u8> {
    let mut out = vec![b'"'];
    for b in text {
        if matches!(b, b'"' | b'\\') {
            out.push(b'\\');
        }
        out.push(*b);
    }
    out.push(b'"');
    out
}

/// The options of one request, a line each.
#[derive(Default)]
struct Config(Vec<u8>);

impl Config {
    fn add(&mut self, name: &str, value: &[u8]) {
        self.0.extend(name.as_bytes());
        self.0.extend(b" = ");
        self.0.extend(quoted(value));
        self.0.push(b'\n');
    }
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
    let mut config = Config::default();
    config.add("data-raw", json.as_bytes());
    config.add("header", b"Content-Type: application/json");
    run(url, config, time, LIMIT)
}

/// Post a form with `fields` and one file, which is read as it is sent.
pub fn post_file(
    url: &str,
    fields: &[(&str, &str)],
    (field, path, name): (&str, &Path, &str),
    time: Duration,
) -> Result<Vec<u8>, Failure> {
    let mut config = Config::default();
    for (name, value) in fields {
        // Unlike `form`, this gives no meaning to an @ in the value.
        config.add("form-string", format!("{name}={value}").as_bytes());
    }
    let path = in_form(path.as_os_str().as_bytes());
    let name = in_form(name.as_bytes());
    let file = [field.as_bytes(), b"=@", &path, b";filename=", &name].concat();
    config.add("form", &file);
    run(url, config, time, LIMIT)
}

/// Get a file of at most `limit` bytes.
pub fn get(url: &str, limit: u64, time: Duration) -> Result<Vec<u8>, Failure> {
    let mut config = Config::default();
    // The text of an error is no file.
    config.0.extend(b"fail\n");
    run(url, config, time, limit)
}

fn run(url: &str, mut config: Config, time: Duration, limit: u64) -> Result<Vec<u8>, Failure> {
    // Plain HTTP is for a server on this machine, as in the tests.
    let local = local(url);
    config.add("url", url.as_bytes());
    let rest = format!(
        "silent\nshow-error\nproto = \"={}\"\nmax-time = {}\nconnect-timeout = 15\n",
        if local { "http" } else { "https" },
        time.as_secs().max(1),
    );
    config.0.extend(rest.as_bytes());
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
    let written = stdin.write_all(&config.0);
    drop(stdin);
    let errors = child.stderr.take().expect("piped");
    let errors = thread::spawn(move || {
        let mut text = vec![];
        let _ = errors.take(4096).read_to_end(&mut text);
        String::from_utf8_lossy(&text).trim().to_owned()
    });
    let mut body = vec![];
    let mut stdout = child.stdout.take().expect("piped").take(limit + 1);
    let read = stdout.read_to_end(&mut body);
    if read.is_err() || body.len() as u64 > limit {
        let _ = child.kill();
    }
    let status = child.wait().map_err(other)?;
    let errors = errors.join().unwrap_or_default();
    if body.len() as u64 > limit {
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
    let once = r#""a\"\noutput = \"/tmp/x\\\t\r""#;
    assert_eq!(quoted(text.as_bytes()), once.as_bytes());
    assert_eq!(in_form(b"a\";type=x\\"), br#""a\";type=x\\""#);
}
