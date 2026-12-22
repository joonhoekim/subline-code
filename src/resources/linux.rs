//! From `/proc`. Memory is the proportional set size: a page that several
//! processes share counts in parts, so that a tree adds up.
use super::{Space, Used};
use std::{fs, time::Duration};

pub const MEMORY: &str = "proportional set size (PSS), shared pages in part";

pub(super) fn usage(pid: u32) -> Option<Used> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    // The name can contain spaces, closing parentheses and non-UTF-8 bytes.
    let end = stat.iter().rposition(|&b| b == b')')?;
    let rest = std::str::from_utf8(&stat[end + 1..]).ok()?;
    let mut fields = rest.split_ascii_whitespace().skip(11);
    let mut ticks = || fields.next()?.parse::<u64>().ok();
    let ticks = ticks()? + ticks()?; // fields 14 and 15
    // Safety: sysconf takes no pointer.
    let second = unsafe { nix::libc::sysconf(nix::libc::_SC_CLK_TCK) }.max(1) as u64;
    // The kernel keeps the memory of another user's process to itself.
    let shares = fs::read_to_string(format!("/proc/{pid}/smaps_rollup"));
    let pss = shares.ok().and_then(|text| field(&text, "Pss:"));
    Some(Used {
        time: Duration::from_millis(ticks * 1000 / second),
        memory: pss.or_else(|| resident(pid)),
        whole: pss.is_none(),
    })
}

/// A line such as `Pss:   238 kB`, in bytes.
fn field(text: &str, name: &str) -> Option<u64> {
    let line = text.lines().find_map(|l| l.strip_prefix(name))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024)
}

fn resident(pid: u32) -> Option<u64> {
    let text = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    field(&text, "VmRSS:")
}

pub(super) fn memory() -> Option<Space> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    Some(Space {
        free: field(&text, "MemAvailable:")?,
        total: field(&text, "MemTotal:")?,
    })
}
