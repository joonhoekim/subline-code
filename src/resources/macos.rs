//! From libproc and the Mach host. Memory is the footprint, which Activity
//! Monitor shows too.
use super::{Space, Used};
use nix::libc;
use std::{mem, sync::OnceLock, time::Duration};

pub const MEMORY: &str = "memory footprint, as in Activity Monitor";

/// Nanoseconds in a tick of the processor times, as a fraction.
#[allow(deprecated)]
fn tick() -> (u64, u64) {
    static TICK: OnceLock<(u64, u64)> = OnceLock::new();
    *TICK.get_or_init(|| {
        // Safety: the call fills the plain structure it gets.
        let info = unsafe {
            let mut info: libc::mach_timebase_info = mem::zeroed();
            libc::mach_timebase_info(&mut info);
            info
        };
        (info.numer.max(1).into(), info.denom.max(1).into())
    })
}

pub(super) fn usage(pid: u32) -> Option<Used> {
    // Safety: the flavour tells how much is written, which is this structure.
    let info = unsafe {
        let mut info: libc::rusage_info_v2 = mem::zeroed();
        let buffer = (&raw mut info).cast();
        if libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, buffer) != 0 {
            return None;
        }
        info
    };
    let (numer, denom) = tick();
    let ticks = info.ri_user_time + info.ri_system_time;
    Some(Used {
        time: Duration::from_nanos(ticks.saturating_mul(numer) / denom),
        memory: Some(info.ri_phys_footprint),
        whole: false,
    })
}

pub(super) fn memory() -> Option<Space> {
    let mut total = 0u64;
    let mut size = mem::size_of::<u64>();
    // Safety: each call writes at most the size given with its buffer.
    let (pages, page) = unsafe {
        let name = c"hw.memsize".as_ptr();
        let into = (&raw mut total).cast();
        if libc::sysctlbyname(name, into, &mut size, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        let mut info: libc::vm_statistics64 = mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        let into = (&raw mut info).cast();
        if libc::host_statistics64(host, libc::HOST_VM_INFO64, into, &mut count) != 0 {
            return None;
        }
        let pages = info.free_count + info.inactive_count + info.purgeable_count;
        (u64::from(pages), libc::sysconf(libc::_SC_PAGESIZE))
    };
    Some(Space {
        free: (pages * u64::try_from(page).ok()?).min(total),
        total,
    })
}
