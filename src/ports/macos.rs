use super::*;
use nix::libc;
use std::{mem, process::Command};

pub(super) fn boot() -> Option<String> {
    let mut uuid = [0u8; 64];
    let mut size = uuid.len();
    // Safety: sysctl writes at most size bytes into the supplied buffer.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            uuid.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    let id = std::ffi::CStr::from_bytes_until_nul(&uuid)
        .ok()?
        .to_str()
        .ok()?;
    (!id.is_empty()).then(|| id.to_owned())
}

fn info(pid: u32) -> Option<libc::proc_bsdinfo> {
    let pid = i32::try_from(pid).ok()?;
    let size = mem::size_of::<libc::proc_bsdinfo>() as i32;
    // Safety: proc_pidinfo fills a zeroed plain-data structure of the supplied size.
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = mem::zeroed();
        if libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) != size
        {
            return None;
        }
        info
    };
    (info.pbi_status != libc::SZOMB).then_some(info)
}

pub(super) fn process(pid: u32) -> Option<Process> {
    let info = info(pid)?;
    Some(Process {
        pid: info.pbi_pid,
        parent: info.pbi_ppid,
        start: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
    })
}

pub(super) fn front(pid: u32) -> Option<u32> {
    Some(info(pid)?.e_tpgid).filter(|group| *group != 0)
}

/// `ps` puts spaces between them, so one with a space counts as several.
pub(super) fn arguments(pid: u32) -> Option<Vec<String>> {
    let mut ps = Command::new("/bin/ps");
    let output = ps.args(["-ww", "-o", "args=", "-p", &pid.to_string()]);
    let line = output.output().ok()?.stdout;
    let line = String::from_utf8_lossy(&line);
    Some(line.split_whitespace().map(str::to_owned).collect())
}

pub(super) fn name(pid: u32) -> Option<String> {
    let mut name = [0u8; 64];
    // Safety: proc_name writes at most the supplied size into the buffer.
    let size = unsafe { libc::proc_name(pid as i32, name.as_mut_ptr().cast(), name.len() as u32) };
    let name = name.get(..usize::try_from(size).ok()?)?;
    (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned())
}

pub(super) fn children(pid: u32) -> io::Result<Vec<u32>> {
    let mut pids = vec![0u32; 32];
    loop {
        let size = mem::size_of_val(pids.as_slice()) as i32;
        // Safety: the output buffer is an array of pid-sized integers.
        let count = unsafe { libc::proc_listchildpids(pid as i32, pids.as_mut_ptr().cast(), size) };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if (count as usize) < pids.len() {
            pids.truncate(count as usize);
            return Ok(pids);
        }
        pids.resize(pids.len() * 2, 0);
    }
}

pub(super) fn listeners(processes: &[Process]) -> io::Result<HashMap<u32, Vec<u16>>> {
    let mut result: HashMap<_, _> = processes.iter().map(|p| (p.pid, vec![])).collect();
    let pids = processes
        .iter()
        .map(|p| p.pid.to_string())
        .collect::<Vec<_>>()
        .join(",");
    // -a intersects PID and TCP filters. -nP disables host and service lookups.
    let out = Command::new("/usr/sbin/lsof")
        .env_clear()
        .args(["-nPl", "-a", "-iTCP", "-sTCP:LISTEN", "-Fpn", "-p", &pids])
        .output()?;
    // lsof also returns 1 when no descriptor matched.
    if !out.status.success() && (out.status.code() != Some(1) || !out.stderr.is_empty()) {
        return Err(io::Error::other("Cannot inspect TCP listeners"));
    }
    let mut pid = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = value.parse::<u32>().ok();
        } else if let Some(addr) = line.strip_prefix('n')
            && let Some((_, port)) = addr.rsplit_once(':')
            && let Ok(port) = port.parse::<u16>()
            && let Some(ports) = pid.and_then(|id| result.get_mut(&id))
        {
            ports.push(port);
        }
    }
    Ok(result)
}
