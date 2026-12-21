use super::{Limits, window};
use serde_json::Value;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const TAIL_BYTES: u64 = 256 * 1024;

pub(super) fn read(home: &Path, now: u64) -> Option<Limits> {
    let sessions = home.join("sessions");
    for dir in [home, sessions.as_path()] {
        if !dir.symlink_metadata().ok()?.is_dir() {
            return None;
        }
    }

    // A resumed session can still be in its original date directory.
    let mut dirs = vec![sessions];
    for (digits, count) in [(4, 3), (2, 6), (2, 31)] {
        let mut next = Vec::new();
        for dir in dirs {
            for entry in entries(&dir).take(64).flatten() {
                let name = entry.file_name();
                if name.len() == digits
                    && name.as_encoded_bytes().iter().all(u8::is_ascii_digit)
                    && entry.file_type().is_ok_and(|t| t.is_dir())
                {
                    next.push(entry.path());
                }
            }
        }
        next.sort_unstable_by(|a, b| b.cmp(a));
        next.truncate(count);
        dirs = next;
    }

    let mut files = Vec::new();
    for entry in dirs
        .iter()
        .flat_map(|dir| entries(dir))
        .take(2048)
        .flatten()
    {
        let name = entry.file_name();
        let name = name.as_encoded_bytes();
        if name.starts_with(b"rollout-")
            && name.ends_with(b".jsonl")
            && let Ok(meta) = entry.metadata()
            && meta.is_file()
            && let Ok(time) = meta.modified()
        {
            files.push((time, entry.path()));
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    files.iter().take(8).find_map(|(_, path)| latest(path, now))
}

fn entries(dir: &Path) -> impl Iterator<Item = std::io::Result<fs::DirEntry>> {
    fs::read_dir(dir).into_iter().flatten()
}

fn latest(path: &Path, now: u64) -> Option<Limits> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES + 1);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = vec![0; (len - start) as usize];
    file.read_exact(&mut bytes).ok()?;
    let mut lines = bytes.split(|&b| b == b'\n');
    if len > TAIL_BYTES {
        lines.next();
    }
    lines.rev().find_map(|line| snapshot(line, now))
}

fn snapshot(line: &[u8], now: u64) -> Option<Limits> {
    let text = std::str::from_utf8(line).ok()?;
    if !text.contains(r#""token_count""#)
        || !text.contains(r#""rate_limits""#)
        || !text.contains(r#""event_msg""#)
    {
        return None;
    }
    let event: Value = serde_json::from_str(text).ok()?;
    let payload = &event["payload"];
    let limits = &payload["rate_limits"];
    if event["type"] != "event_msg"
        || payload["type"] != "token_count"
        || !(limits["limit_id"].is_null() || limits["limit_id"] == "codex")
    {
        return None;
    }
    let mut result = Limits::default();
    for item in [&limits["primary"], &limits["secondary"]] {
        let slot = match item["window_minutes"].as_u64() {
            Some(300) => &mut result.short,
            Some(10080) => &mut result.week,
            _ => continue,
        };
        if let (Some(used), Some(reset)) =
            (item["used_percent"].as_f64(), item["resets_at"].as_u64())
            && let Some(valid) = window(used, reset, now)
        {
            *slot = Some(valid);
        }
    }
    (result.short.is_some() || result.week.is_some()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{os::unix::fs::symlink, time::SystemTime};

    fn event(limits: Value) -> String {
        json!({"type":"event_msg","payload":{"type":"token_count","rate_limits":limits}})
            .to_string()
    }

    fn period(minutes: u64, used: f64) -> Value {
        json!({"window_minutes":minutes,"used_percent":used,"resets_at":200})
    }

    #[test]
    fn maps_by_duration_and_skips_invalid_windows() {
        let short = period(300, 12.6);
        let week = period(10080, 42.);
        let both = event(json!({"limit_id":"codex","primary":week,"secondary":short}));
        assert_eq!(
            snapshot(both.as_bytes(), 100),
            Some(Limits {
                short: window(12.6, 200, 100),
                week: window(42., 200, 100),
            })
        );
        assert_eq!(snapshot(both.as_bytes(), 201), None);
        let weekly = event(json!({"limit_id":null,"primary":week,"secondary":period(60, 8.)}));
        let result = snapshot(weekly.as_bytes(), 100).unwrap();
        assert_eq!(result.short, None);
        assert_eq!(result.week.unwrap().used, 42);
    }

    #[test]
    fn prefers_mtime_then_last_valid_event_without_combining_snapshots() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/02/03");
        fs::create_dir_all(&day).unwrap();
        let first = event(json!({"primary":period(300, 20.)}));
        let last = event(json!({"primary":period(10080, 55.)}));
        let other = event(json!({"limit_id":"other","primary":period(300, 9.)}));
        let old = day.join("rollout-z.jsonl");
        fs::write(&old, &first).unwrap();
        fs::File::open(old)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH)
            .unwrap();
        fs::write(
            day.join("rollout-a.jsonl"),
            format!("{first}\n{last}\n{other}\n{{"),
        )
        .unwrap();
        assert_eq!(
            read(home.path(), 100),
            Some(Limits {
                short: None,
                week: window(55., 200, 100),
            })
        );
    }

    #[test]
    fn ignores_symlinks_and_events_outside_the_tail() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/02/03");
        fs::create_dir_all(&day).unwrap();
        let data = event(json!({"primary":period(300, 20.)}));
        let target = home.path().join("rollout-target.jsonl");
        fs::write(&target, &data).unwrap();
        symlink(target, day.join("rollout-link.jsonl")).unwrap();
        symlink(home.path(), day.with_file_name("04")).unwrap();
        let padded = data + "\n" + &"x".repeat(TAIL_BYTES as usize);
        fs::write(day.join("rollout-long.jsonl"), padded).unwrap();
        assert_eq!(read(home.path(), 100), None);
    }
}
