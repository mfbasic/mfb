//! bug-2540: the one deadline every "still decoding / still running / draws in bounded
//! time" test puts on a launched child.
//!
//! A deadline in WALL seconds measures the machine as much as the program: the first
//! launch of a freshly built binary (code-signing and on-access scans, a cold page
//! cache) plus a saturated host can spend 20 s before the program's first instruction,
//! and the failure then names a decompression bomb the decoder refused in 80 ms. What a
//! bomb test wants to know is how much WORK the program did, so the budget here is the
//! child's CPU time (user + system, every thread). A program that is slow to START
//! spends none of it; a decoder that loops, or allocates and scans gigabytes, spends it
//! at once and is cut off exactly as before. The budget is not a larger constant: a
//! caller passes the same number it used as a wall deadline, and CPU time never runs
//! faster than the wall clock, so the test can only get stricter about slow work.
//!
//! One thing CPU time cannot see is a child that is BLOCKED (a deadlock, a lost wake-up):
//! it spends none. So a wall backstop, [`WALL_BACKSTOP_FACTOR`] times the budget, still
//! ends the wait; it is a hang detector, not a performance bound.

use super::*;
use std::process::Child;

/// The wall backstop is this many times the CPU budget. A hung child spends no CPU, so
/// without a wall limit the suite would wait on it forever.
pub const WALL_BACKSTOP_FACTOR: u32 = 10;

/// How a bounded wait on a launched child ended.
#[derive(Debug)]
pub enum ChildWait {
    /// The child exited by itself within both limits.
    Exited(ExitStatus),
    /// The child used more than its CPU budget and was killed. `cpu` is what it had
    /// spent when it was cut off.
    CpuBudgetSpent { cpu: Duration },
    /// The child spent neither its CPU budget nor exited by the wall backstop — it is
    /// blocked, not slow — and was killed.
    Stuck { wall: Duration },
}

impl ChildWait {
    /// The exit status, or the failure message every caller reports. `budget` is the CPU
    /// budget the wait was given; `slow_work` names what a spent budget means for this
    /// test (for example "a decompression bomb the decoder did not refuse").
    pub fn exit_status(self, budget: Duration, slow_work: &str) -> Result<ExitStatus, String> {
        match self {
            ChildWait::Exited(status) => Ok(status),
            ChildWait::CpuBudgetSpent { cpu } => Err(format!(
                "still running after {cpu:?} of CPU time (budget {budget:?}) — {slow_work}"
            )),
            ChildWait::Stuck { wall } => Err(format!(
                "blocked for {wall:?} of wall time without spending its {budget:?} CPU budget — \
                 a hang, not slow work ({slow_work})"
            )),
        }
    }
}

/// Wait for `child`, killing it once it has spent `cpu_budget` of CPU time, or once the
/// wall backstop ([`WALL_BACKSTOP_FACTOR`] x `cpu_budget`) passes.
pub fn wait_within_cpu_budget(child: &mut Child, cpu_budget: Duration) -> ChildWait {
    wait_within(child, cpu_budget, cpu_budget * WALL_BACKSTOP_FACTOR)
}

/// [`wait_within_cpu_budget`] with an explicit wall backstop.
pub fn wait_within(child: &mut Child, cpu_budget: Duration, wall_backstop: Duration) -> ChildWait {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return ChildWait::Exited(status);
        }
        // `None` means the child ended between the poll above and the read; the next
        // poll reports it.
        if let Some(cpu) = child_cpu_time(child) {
            if cpu > cpu_budget {
                reap(child);
                return ChildWait::CpuBudgetSpent { cpu };
            }
        }
        if start.elapsed() > wall_backstop {
            reap(child);
            return ChildWait::Stuck {
                wall: start.elapsed(),
            };
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// The CPU time (user + system, all threads, including threads that have ended) the
/// running `child` has used so far, or `None` when it can no longer be read.
#[cfg(target_os = "linux")]
pub fn child_cpu_time(child: &Child) -> Option<Duration> {
    // /proc/<pid>/stat: fields 14 and 15 (utime, stime), in clock ticks. The command
    // name is field 2 and may hold spaces and parentheses, so count from the LAST `)`.
    let stat = fs::read_to_string(format!("/proc/{}/stat", child.id())).ok()?;
    let after_name = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = after_name.split_whitespace().collect();
    // `fields[0]` is field 3 (the state), so utime is `fields[11]` and stime `fields[12]`.
    let ticks: u64 = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    assert!(per_second > 0, "sysconf(_SC_CLK_TCK) failed");
    Some(Duration::from_secs_f64(ticks as f64 / per_second as f64))
}

// libc marks `mach_timebase_info` deprecated in favour of the `mach2` crate, which this
// repo does not depend on; the two fields read are stable Mach ABI.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn child_cpu_time(child: &Child) -> Option<Duration> {
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let got = unsafe {
        libc::proc_pidinfo(
            child.id() as libc::c_int,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    if got != size {
        return None;
    }
    // `pti_total_*` are Mach absolute-time ticks, which are NOT nanoseconds on Apple
    // silicon (the timebase is 125/3 there): scale by the host's timebase.
    let mut timebase = libc::mach_timebase_info { numer: 0, denom: 0 };
    assert_eq!(
        unsafe { libc::mach_timebase_info(&mut timebase) },
        0,
        "mach_timebase_info failed"
    );
    let ticks = info.pti_total_user + info.pti_total_system;
    let nanos = ticks as u128 * timebase.numer as u128 / timebase.denom as u128;
    Some(Duration::from_nanos(nanos as u64))
}

#[cfg(windows)]
pub fn child_cpu_time(child: &Child) -> Option<Duration> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    extern "system" {
        fn GetProcessTimes(
            process: *mut std::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let (mut creation, mut exit, mut kernel, mut user) = Default::default();
    let ok = unsafe {
        GetProcessTimes(
            child.as_raw_handle(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return None;
    }
    // FILETIME counts 100 ns intervals.
    let hundred_ns = |t: FileTime| ((t.high as u64) << 32) | t.low as u64;
    Some(Duration::from_nanos(
        (hundred_ns(kernel) + hundred_ns(user)) * 100,
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("tests/common/cpu_deadline.rs has no child CPU-time reader for this host");
