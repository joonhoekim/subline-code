use super::*;
use std::{fs, path::PathBuf};

pub(super) fn boot() -> Option<String> {
    let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_owned())
}

pub(super) fn process(pid: u32) -> Option<Process> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    // comm can contain spaces, closing parentheses and non-UTF-8 bytes.
    let end = stat.iter().rposition(|&b| b == b')')?;
    let mut fields = std::str::from_utf8(&stat[end + 1..])
        .ok()?
        .split_ascii_whitespace();
    if matches!(fields.next()?, "Z" | "X" | "x") {
        return None;
    }
    let parent = fields.next()?.parse().ok()?;
    let start = fields.nth(17)?.parse().ok()?; // field 22, ticks since boot
    Some(Process { pid, parent, start })
}

pub(super) fn front(pid: u32) -> Option<u32> {
    let stat = fs::read(format!("/proc/{pid}/stat")).ok()?;
    let end = stat.iter().rposition(|&b| b == b')')?;
    let fields = std::str::from_utf8(&stat[end + 1..]).ok()?;
    // Field 8. It is -1 without a terminal.
    fields.split_ascii_whitespace().nth(5)?.parse().ok()
}

pub(super) fn arguments(pid: u32) -> Option<Vec<String>> {
    let line = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let line = line.strip_suffix(b"\0").unwrap_or(&line);
    let text = |arg: &[u8]| String::from_utf8_lossy(arg).into_owned();
    Some(line.split(|&b| b == 0).map(text).collect())
}

pub(super) fn name(pid: u32) -> Option<String> {
    let name = fs::read(format!("/proc/{pid}/comm")).ok()?;
    Some(String::from_utf8_lossy(&name).trim_end().to_owned())
}

pub(super) fn children(pid: u32) -> io::Result<Vec<u32>> {
    // Children are listed under the particular thread which forked them.
    let mut children = vec![];
    let tasks = fs::read_dir(format!("/proc/{pid}/task"))?;
    for task in tasks {
        let path = task?.path();
        match fs::read_to_string(path.join("children")) {
            Ok(list) => children.extend(
                list.split_ascii_whitespace()
                    .filter_map(|s| s.parse::<u32>().ok()),
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound && !path.exists() => (),
            Err(e) => return Err(e),
        }
    }
    Ok(children)
}

fn listener(line: &str) -> Option<(u64, u16)> {
    let mut fields = line.split_ascii_whitespace();
    let local = fields.nth(1)?;
    if fields.nth(1)? != "0A" {
        return None;
    }
    let inode = fields.nth(5)?.parse().ok()?;
    let port = u16::from_str_radix(local.rsplit_once(':')?.1, 16).ok()?;
    Some((inode, port))
}

fn sockets(pid: u32) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut sockets = vec![];
    for entry in fs::read_dir(format!("/proc/{pid}/fd"))? {
        let fd = entry?.path();
        match fs::read_link(&fd) {
            Ok(link) => {
                if let Some(inode) = link
                    .to_str()
                    .and_then(|s| s.strip_prefix("socket:["))
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse().ok())
                {
                    sockets.push((fd, inode));
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    Ok(sockets)
}

pub(super) fn listeners(processes: &[Process]) -> io::Result<HashMap<u32, Vec<u16>>> {
    let mut fds = HashMap::new();
    let mut result = HashMap::new();
    for process in processes {
        if let Ok(files) = sockets(process.pid) {
            result.insert(process.pid, vec![]);
            if !files.is_empty() {
                fds.insert(process.pid, files);
            }
        }
    }
    if fds.is_empty() {
        return Ok(result);
    }
    // Read the network namespace's tables once for the entire batch.
    let mut listening = HashMap::new();
    for path in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match fs::read_to_string(path) {
            Ok(table) => listening.extend(table.lines().filter_map(listener)),
            Err(e) if path.ends_with('6') && e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
    }
    for (pid, files) in fds {
        for (fd, inode) in files {
            if let Some(&port) = listening.get(&inode)
                && let Ok(link) = fs::read_link(fd)
                && link.as_os_str() == std::ffi::OsStr::new(&format!("socket:[{inode}]"))
            {
                result.get_mut(&pid).unwrap().push(port);
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listening_tcp_rows() {
        let line =
            " 1: 00000000000000000000000000000000:1F90 0000:0000 0A 0:0 00:0 0 1000 0 1234 1 ";
        assert_eq!(listener(line), Some((1234, 8080)));
        assert_eq!(listener(&line.replace(" 0A ", " 01 ")), None);
        assert_eq!(listener("truncated"), None);
    }
}
