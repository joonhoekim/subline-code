//! The tab owner outlives the worker PTY. Only it holds the private browser pipe.
mod driver;
mod owner;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::Duration,
};
use subline_core::{Run, Store, Worker, browser_origin};

#[derive(Serialize, Deserialize)]
struct Start {
    dir: PathBuf,
    run: i64,
    registration: String,
    url: String,
    local_only: bool,
}

#[derive(Serialize, Deserialize)]
enum Action {
    Url,
    Fill(String, String),
    Click(String),
    Capture,
    Close,
    Submit,
    Review { instance: String, capture: bool },
}

type Reply = std::result::Result<String, String>;
const DEADLINE: Duration = Duration::from_secs(30);

fn send(mut stream: impl Write, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()?;
    Ok(())
}

fn receive<T: serde::de::DeserializeOwned>(mut stream: impl Read, limit: usize) -> Result<T> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    ensure!(size <= limit, "browser message too large");
    let mut data = vec![0; size];
    stream.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

fn reply(stream: &UnixStream) -> Result<String> {
    receive::<Reply>(stream, 48 << 20)?.map_err(anyhow::Error::msg)
}

fn socket_dir(registration: &str) -> Result<PathBuf> {
    ensure!(
        registration.len() == 64 && registration.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid registration"
    );
    Ok(Path::new("/tmp").join(format!("slc-tab-{registration}")))
}

fn private(meta: std::fs::Metadata) -> Result<()> {
    // SAFETY: geteuid takes no arguments and only reads the process identity.
    let uid = unsafe { nix::libc::geteuid() };
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == uid,
        "invalid tab owner"
    );
    Ok(())
}

fn connect(registration: &str) -> Result<UnixStream> {
    let dir = socket_dir(registration)?;
    private(dir.symlink_metadata()?)?;
    let stream = UnixStream::connect(dir.join("control"))?;
    stream.set_read_timeout(Some(DEADLINE))?;
    stream.set_write_timeout(Some(DEADLINE))?;
    Ok(stream)
}

fn request(registration: &str, action: Action) -> Result<(String, UnixStream)> {
    let stream = connect(registration).context("original browser tab unavailable")?;
    send(&stream, &action)?;
    Ok((reply(&stream)?, stream))
}

fn save_png(path: &str, data: &str) -> Result<()> {
    let bytes = STANDARD.decode(data)?;
    ensure!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "invalid browser image"
    );
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&bytes)?;
    Ok(())
}

fn current(db: &Store, worker: &Worker<'_>) -> Result<Run> {
    db.context(worker)?
        .runs
        .into_iter()
        .next()
        .filter(|r| r.id == worker.run)
        .context("run replaced")
}

pub(crate) fn command(
    dir: &Path,
    db: &Store,
    binding: &crate::tasks::Binding,
    args: &[String],
) -> Result<()> {
    let run = current(db, &binding.worker())?;
    ensure!(run.state == "running", "browser input ends at submission");
    let registration = run.observation_key.context("missing registration")?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let action = match args.as_slice() {
        ["open", url] => {
            browser_origin(url, binding.local_only)?;
            let start = Start {
                dir: dir.into(),
                run: run.id,
                registration,
                url: url.to_string(),
                local_only: binding.local_only,
            };
            println!("{}", owner::start(&start)?);
            return Ok(());
        }
        ["url"] => Action::Url,
        ["click", selector] => Action::Click(selector.to_string()),
        ["fill", selector, value] => Action::Fill(selector.to_string(), value.to_string()),
        ["screenshot", path] => return save_png(path, &request(&registration, Action::Capture)?.0),
        ["close"] => Action::Close,
        _ => bail!(
            "expected browser open URL, url, click SELECTOR, fill SELECTOR TEXT, screenshot PATH or close"
        ),
    };
    let (result, _) = request(&registration, action)?;
    if !result.is_empty() {
        println!("{result}");
    }
    Ok(())
}

pub(crate) fn finish(
    db: &mut Store,
    worker: &Worker<'_>,
    result: &str,
    evidence: &str,
    key: &str,
) -> Result<i64> {
    let run = current(db, worker)?;
    // A committed receipt can be replayed even if the reviewer has since closed the tab.
    if let (Some(url), Some(instance)) = (run.preview, run.tab) {
        return db.finish_with_tab(worker, result, evidence, &url, &instance, key);
    }
    ensure!(run.state == "running", "run no longer active");
    // The owner processes no other command until this connection closes.
    let (payload, guard) = request(
        &run.observation_key.context("missing registration")?,
        Action::Submit,
    )?;
    let (url, instance): (String, String) = serde_json::from_str(&payload)?;
    let submitted = db.finish_with_tab(worker, result, evidence, &url, &instance, key);
    drop(guard);
    submitted
}

pub(crate) fn review(db: &Store, id: i64, instance: &str, screenshot: Option<&str>) -> Result<()> {
    let task = db.task_for_run(id)?;
    let run = task
        .runs
        .first()
        .filter(|r| r.id == id && r.state == "review" && r.tab.as_deref() == Some(instance))
        .context("review no longer current")?;
    let (data, _) = request(
        run.observation_key
            .as_deref()
            .context("missing registration")?,
        Action::Review {
            instance: instance.to_owned(),
            capture: screenshot.is_some(),
        },
    )?;
    if let Some(path) = screenshot {
        save_png(path, &data)?;
    }
    Ok(())
}

pub(crate) use owner::serve;
