//! Every call PRISM makes into libc, and the one module where unsafe code is
//! allowed. Each wrapper is safe to call. The declarations follow glibc on
//! 64-bit Linux (x86_64 and aarch64), the only targets PRISM builds for.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, OsString, c_char, c_int, c_long, c_short, c_ulong, c_void};
use std::fs::File;
use std::io::{self, Read};
use std::marker::PhantomData;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::Once;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const SIGHUP: i32 = 1;
pub const SIGINT: i32 = 2;
pub const SIGQUIT: i32 = 3;
pub const SIGKILL: i32 = 9;
pub const SIGTERM: i32 = 15;

const SIG_DFL: usize = 0;
const SIG_IGN: usize = 1;
const SIG_SETMASK: c_int = 2;
const SIGPIPE: c_int = 13;
/// What a child's end sends its parent: clone3 is told the signal by number.
const SIGCHLD: u64 = 17;
/// What a background group's change to the terminal draws, a tcsetpgrp among
/// them: It stops the group unless the signal is ignored.
const SIGTTOU: c_int = 22;
const EPERM: c_int = 1;
const ENOENT: c_int = 2;
const ENOEXEC: c_int = 8;
const EACCES: c_int = 13;
const ENODEV: c_int = 19;
const ENOTDIR: c_int = 20;
const ERANGE: c_int = 34;
const ETIMEDOUT: c_int = 110;
const ESTALE: c_int = 116;
const WNOHANG: c_int = 1;
const PR_SET_PDEATHSIG: c_int = 1;
const PR_SET_DUMPABLE: c_int = 4;
const F_GETFD: c_int = 1;
const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;
/// open's flags for a file a child writes before its program is its own.
const O_WRONLY: c_int = 1;
const O_CLOEXEC: c_int = 0o2_000_000;
/// unshare's words for a mount namespace and for a user namespace of the
/// caller's own, and mount's for a folder laid over another with what is
/// mounted under it, and for mounts that no other namespace sees.
const CLONE_NEWNS: c_int = 0x2_0000;
const CLONE_NEWUSER: c_int = 0x1000_0000;
const MS_BIND: c_ulong = 0x1000;
const MS_REC: c_ulong = 0x4000;
const MS_PRIVATE: c_ulong = 0x4_0000;
/// The CPUs an affinity mask holds: glibc's cpu_set_t.
const MASK_CPUS: u32 = 1024;
/// inotify's word for a write to a watched file.
const IN_MODIFY: u32 = 0x2;
/// inotify's words for a watched directory: A file written there, moved out
/// or in, made or removed.
const IN_ENTRIES: u32 = IN_MODIFY | 0x40 | 0x80 | 0x100 | 0x200;
/// inotify's words for a watched file: Opened, and an open of it closed,
/// which comes once nothing holds that open any more.
const IN_OPEN: u32 = 0x20;
const IN_CLOSE: u32 = 0x8 | 0x10;
/// inotify's word that it dropped what it had to tell.
const IN_Q_OVERFLOW: u32 = 0x4000;
/// inotify_init1's flags, which are open's O_NONBLOCK and O_CLOEXEC.
const IN_NONBLOCK: c_int = 0o4000;
const IN_CLOEXEC: c_int = 0o2_000_000;
/// The socket family of the kernel's own messages, a socket that takes each
/// whole, and the protocol its objects' uevents come by.
const AF_NETLINK: c_int = 16;
const SOCK_RAW: c_int = 3;
const NETLINK_KOBJECT_UEVENT: c_int = 15;
/// socket's flags, which are open's O_NONBLOCK and O_CLOEXEC.
const SOCK_NONBLOCK: c_int = 0o4000;
const SOCK_CLOEXEC: c_int = 0o2_000_000;
/// The group the kernel itself sends uevents to.
const UEVENT_KERNEL: u32 = 1;
/// clone3, by the number it has on x86_64 and aarch64 alike.
const SYS_CLONE3: c_long = 435;
/// mount_setattr, by the number it has on both too, and what it is asked: To
/// have the mount at a path and every one under it read and not written.
const SYS_MOUNT_SETATTR: c_long = 442;
const AT_FDCWD: c_long = -100;
const AT_RECURSIVE: c_long = 0x8000;
const MOUNT_ATTR_RDONLY: u64 = 1;
/// Start the child in the cgroup the clone names, not in its parent's.
const CLONE_INTO_CGROUP: u64 = 0x2_0000_0000;
/// Hand back a descriptor on the child the clone starts. It holds the child's
/// identity: No process that takes the child's number later is taken for it.
const CLONE_PIDFD: u64 = 0x1000;
/// pidfd_send_signal and pidfd_open, by the numbers they have on x86_64 and
/// aarch64 alike.
const SYS_PIDFD_SEND_SIGNAL: c_long = 424;
const SYS_PIDFD_OPEN: c_long = 434;
const SYS_PIDFD_GETFD: c_long = 438;
const SYS_QUOTACTL_FD: c_long = 443;
/// quotactl(2)'s command for one user's quota: Q_GETQUOTA of the user's kind.
const GET_USER_QUOTA: c_long = 0x80_0007 << 8;
/// Signal the process group the descriptor's process leads, where
/// pidfd_send_signal otherwise signals the process: Linux 6.9.
const PIDFD_SIGNAL_PROCESS_GROUP: c_long = 4;
/// waitid's name for a child by a descriptor on it.
const P_PIDFD: c_int = 3;
const WEXITED: c_int = 4;
const CLD_EXITED: c_int = 1;
const CLD_DUMPED: c_int = 3;
const POLLIN: c_short = 0x1;
const POLLPRI: c_short = 0x2;
/// setgroups, setgid and setuid as the kernel numbers them. A child between
/// its fork and its exec calls them by number: glibc's own first signal every
/// thread of the process, and the child's glibc still counts the threads of
/// the process it was forked from, none of which it has.
#[cfg(target_arch = "x86_64")]
const SYS_SET_IDS: (c_long, c_long, c_long) = (116, 106, 105);
#[cfg(target_arch = "aarch64")]
const SYS_SET_IDS: (c_long, c_long, c_long) = (159, 144, 146);
/// prlimit64 as the kernel numbers it, and its names for the limits on a
/// process's core file and on the memory it locks.
#[cfg(target_arch = "x86_64")]
const SYS_PRLIMIT64: c_long = 302;
#[cfg(target_arch = "aarch64")]
const SYS_PRLIMIT64: c_long = 261;
const RLIMIT_CORE: c_long = 4;
const RLIMIT_MEMLOCK: c_long = 8;
/// open's flag that refuses a link as the last name of a path, as each
/// architecture numbers it.
#[cfg(target_arch = "x86_64")]
pub const O_NOFOLLOW: c_int = 0o400_000;
#[cfg(target_arch = "aarch64")]
pub const O_NOFOLLOW: c_int = 0o100_000;
/// open's flag that waits on nothing, a pipe with no writer among it.
pub const O_NONBLOCK: c_int = 0o4_000;
/// open's flag that makes a file with no name in the folder it is given, as
/// each architecture numbers it: The flag itself and the one that takes a
/// folder alone.
#[cfg(target_arch = "x86_64")]
pub const O_TMPFILE: c_int = 0o20_200_000;
#[cfg(target_arch = "aarch64")]
pub const O_TMPFILE: c_int = 0o20_040_000;
/// bpf(2) as each architecture numbers it.
#[cfg(target_arch = "x86_64")]
const SYS_BPF: c_long = 321;
#[cfg(target_arch = "aarch64")]
const SYS_BPF: c_long = 280;
/// bpf(2)'s commands PRISM makes, each of them a read.
const BPF_MAP_LOOKUP_ELEM: c_long = 1;
const BPF_MAP_GET_NEXT_ID: c_long = 12;
const BPF_MAP_GET_FD_BY_ID: c_long = 14;
const BPF_OBJ_GET_INFO_BY_FD: c_long = 15;
const BPF_BTF_GET_FD_BY_ID: c_long = 19;
const BPF_LINK_GET_FD_BY_ID: c_long = 30;
const BPF_LINK_GET_NEXT_ID: c_long = 31;
/// bpf(2)'s flag for a map opened to read alone.
const BPF_F_RDONLY: u32 = 1 << 3;
/// The kernel's number for a link that attaches a struct_ops map.
const BPF_LINK_TYPE_STRUCT_OPS: u32 = 9;
/// The kernel's numbers for an array map and for one that keeps a value a
/// CPU, the two kinds a lookup of PRISM's reads.
pub const BPF_MAP_TYPE_ARRAY: u32 = 2;
pub const BPF_MAP_TYPE_PERCPU_ARRAY: u32 = 6;
/// Where the kernel lists the CPUs it holds possible.
const POSSIBLE_CPUS: &str = "/sys/devices/system/cpu/possible";

/// glibc's sigset_t.
#[repr(C)]
struct SigSet([u64; 16]);

/// The kernel's struct rlimit64: A soft limit and the hard one over it.
#[repr(C)]
struct Rlimit {
    cur: u64,
    max: u64,
}

/// glibc's struct timespec.
#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: c_long,
}

/// The kernel's struct pollfd.
#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

/// The kernel's struct sockaddr_nl.
#[repr(C)]
struct SockaddrNl {
    family: u16,
    pad: u16,
    pid: u32,
    groups: u32,
}

/// glibc's siginfo_t, as waitid fills it for a child.
#[repr(C, align(8))]
struct SigInfo {
    signo: c_int,
    errno: c_int,
    code: c_int,
    pad: c_int,
    pid: c_int,
    uid: u32,
    status: c_int,
    rest: [c_int; 25],
}

/// The kernel's clone_args, through the cgroup a clone3 starts its child in.
#[repr(C)]
struct CloneArgs {
    flags: u64,
    pidfd: u64,
    child_tid: u64,
    parent_tid: u64,
    exit_signal: u64,
    stack: u64,
    stack_size: u64,
    tls: u64,
    set_tid: u64,
    set_tid_size: u64,
    cgroup: u64,
}

#[repr(C)]
struct Tm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
    tm_gmtoff: c_long,
    tm_zone: *const c_char,
}

#[repr(C)]
struct Passwd {
    pw_name: *mut c_char,
    pw_passwd: *mut c_char,
    pw_uid: u32,
    pw_gid: u32,
    pw_gecos: *mut c_char,
    pw_dir: *mut c_char,
    pw_shell: *mut c_char,
}

/// What uname fills: Six names of 65 bytes each, NUL-terminated.
#[repr(C)]
struct Utsname {
    sysname: [c_char; 65],
    nodename: [c_char; 65],
    release: [c_char; 65],
    version: [c_char; 65],
    machine: [c_char; 65],
    domainname: [c_char; 65],
}

unsafe extern "C" {
    safe fn tzset();
    safe fn sysconf(name: c_int) -> c_long;
    safe fn getpid() -> c_int;
    safe fn getpgrp() -> c_int;
    safe fn setsid() -> c_int;
    safe fn setpgid(pid: c_int, pgid: c_int) -> c_int;
    safe fn _exit(code: c_int) -> !;
    safe fn geteuid() -> u32;
    safe fn getuid() -> u32;
    safe fn getegid() -> u32;
    safe fn getgid() -> u32;
    safe fn kill(pid: c_int, sig: c_int) -> c_int;
    safe fn raise(sig: c_int) -> c_int;
    safe fn tcgetpgrp(fd: c_int) -> c_int;
    safe fn tcsetpgrp(fd: c_int, pgrp: c_int) -> c_int;
    fn uname(name: *mut Utsname) -> c_int;
    fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    fn gmtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    fn signal(sig: c_int, handler: usize) -> usize;
    fn write(fd: c_int, buf: *const c_void, len: usize) -> isize;
    fn __errno_location() -> *mut c_int;
    fn prctl(option: c_int, ...) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn sched_setaffinity(pid: c_int, size: usize, mask: *const u64) -> c_int;
    fn sched_getaffinity(pid: c_int, size: usize, mask: *mut u64) -> c_int;
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
    fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn bind(fd: c_int, addr: *const SockaddrNl, len: u32) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    fn waitid(kind: c_int, id: u32, info: *mut SigInfo, options: c_int) -> c_int;
    fn ppoll(fds: *mut PollFd, count: c_ulong, timeout: *const Timespec, mask: *const SigSet) -> c_int;
    fn getpwnam_r(
        name: *const c_char,
        pwd: *mut Passwd,
        buf: *mut c_char,
        len: usize,
        out: *mut *mut Passwd,
    ) -> c_int;
    fn getpwuid_r(
        uid: u32,
        pwd: *mut Passwd,
        buf: *mut c_char,
        len: usize,
        out: *mut *mut Passwd,
    ) -> c_int;
    fn getgrouplist(user: *const c_char, group: u32, groups: *mut u32, count: *mut c_int) -> c_int;
    fn dup2(from: c_int, to: c_int) -> c_int;
    fn chdir(dir: *const c_char) -> c_int;
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn unshare(flags: c_int) -> c_int;
    fn mount(from: *const c_char, at: *const c_char, kind: *const c_char, flags: c_ulong, data: *const c_void) -> c_int;
    fn execve(file: *const c_char, argv: *const *const c_char, env: *const *const c_char) -> c_int;
    fn syscall(number: c_long, ...) -> c_long;
    fn pthread_sigmask(how: c_int, set: *const SigSet, old: *mut SigSet) -> c_int;
}

/// sysconf's name for the clock ticks a second /proc counts a process's
/// times in.
const SC_CLK_TCK: c_int = 2;

/// When a process started that /proc says started `ticks` clock ticks after
/// boot: The boot's own time, as /proc/stat gives it, and the ticks past it.
pub fn started_at(ticks: u64) -> Option<SystemTime> {
    let rate = u64::try_from(sysconf(SC_CLK_TCK)).ok().filter(|rate| *rate > 0)?;
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let boot: u64 = stat.lines().find_map(|line| line.strip_prefix("btime "))?.trim().parse().ok()?;
    Some(UNIX_EPOCH + Duration::from_secs(boot) + Duration::from_millis(ticks.saturating_mul(1000) / rate))
}

/// The CPU time this process has taken, every thread of it, as /proc counts
/// it in clock ticks.
pub fn own_cpu() -> Option<Duration> {
    let rate = u64::try_from(sysconf(SC_CLK_TCK)).ok().filter(|rate| *rate > 0)?;
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // The name may hold anything, a ')' among it: The fields count from the
    // last one, the state first, utime and stime the twelfth and thirteenth.
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    Some(Duration::from_micros(user.saturating_add(system).saturating_mul(1_000_000) / rate))
}

/// The flag /proc sets on a thread of the kernel's own.
const PF_KTHREAD: u64 = 0x0020_0000;

/// One process as /proc counts it.
#[derive(Clone, Debug)]
pub struct Stat {
    /// Its name, as the kernel has it.
    pub name: String,
    /// When it started, in clock ticks after boot: With its pid, the
    /// process itself, a pid alone being given again once its process ends.
    pub started: u64,
    /// The CPU time it has taken, every thread of it.
    pub cpu: Duration,
    /// Whether it is a thread of the kernel's own.
    pub kernel: bool,
}

/// The process `pid` as /proc counts it now: None once it is gone.
pub fn stat_of(pid: u32) -> Option<Stat> {
    let rate = u64::try_from(sysconf(SC_CLK_TCK)).ok().filter(|rate| *rate > 0)?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name may hold anything, a ')' among it: The fields count from the
    // last one, the state first, the flags the seventh, utime and stime the
    // twelfth and thirteenth and the start the twentieth.
    let (head, rest) = stat.rsplit_once(')')?;
    let name = head.split_once('(')?.1.to_string();
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let number = |at: usize| fields.get(at)?.parse::<u64>().ok();
    let ticks = number(11)?.saturating_add(number(12)?);
    Some(Stat {
        name,
        started: number(19)?,
        cpu: Duration::from_micros(ticks.saturating_mul(1_000_000) / rate),
        kernel: number(6)? & PF_KTHREAD != 0,
    })
}

/// A wall-clock time, in the box's own time zone or at UTC.
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// How far it stands from UTC, in seconds to the east.
    pub offset: i32,
}

pub fn local_time(at: SystemTime) -> LocalTime {
    broken_down(at, true)
}

pub fn utc_time(at: SystemTime) -> LocalTime {
    broken_down(at, false)
}

fn broken_down(at: SystemTime, local: bool) -> LocalTime {
    static TZ: Once = Once::new();
    // A closure clippy calls redundant where the compiler takes the function
    // itself: Rust 1.100 takes no extern function where a closure is asked.
    #[allow(clippy::redundant_closure)]
    TZ.call_once(|| tzset());
    let secs = match at.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    };
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 1,
        tm_mon: 0,
        tm_year: 70,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: ptr::null(),
    };
    // SAFETY: Each reads secs and writes only the tm it is handed.
    let read = if local { unsafe { localtime_r(&secs, &mut tm) } } else { unsafe { gmtime_r(&secs, &mut tm) } };
    if read.is_null() {
        let day = secs.rem_euclid(86_400);
        tm.tm_hour = (day / 3600) as c_int;
        tm.tm_min = (day % 3600 / 60) as c_int;
        tm.tm_sec = (day % 60) as c_int;
    }
    LocalTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        offset: tm.tm_gmtoff as i32,
    }
}

static SIGNAL_PIPE: AtomicI32 = AtomicI32::new(-1);
/// The signals `on_signal` is caught for, each the bit of its number.
static CAUGHT: AtomicU64 = AtomicU64::new(0);

extern "C" fn on_signal(sig: c_int) {
    // SAFETY: Only async-signal-safe work: errno is saved and restored around
    // one write(2) of one byte to a pipe that lives as long as the process.
    unsafe {
        let errno = __errno_location();
        let saved = *errno;
        let fd = SIGNAL_PIPE.load(Ordering::Relaxed);
        if fd >= 0 {
            let byte = sig as u8;
            write(fd, (&byte as *const u8).cast(), 1);
        }
        *errno = saved;
    }
}

/// Deliver each of `signals` to `fd`, a pipe's write end that stays open for
/// the life of the process, as one byte holding the signal's number.
pub fn catch_into(fd: RawFd, signals: &[i32]) {
    SIGNAL_PIPE.store(fd, Ordering::Relaxed);
    let handler = on_signal as extern "C" fn(c_int) as usize;
    for &sig in signals {
        // SAFETY: on_signal is async-signal-safe and lives for the process.
        unsafe { signal(sig, handler) };
        if let Some(bit) = u32::try_from(sig).ok().and_then(|sig| 1u64.checked_shl(sig)) {
            CAUGHT.fetch_or(bit, Ordering::Relaxed);
        }
    }
}

/// End the process by `sig` under the signal's default action, so its parent
/// sees the death it would have seen had PRISM never caught it. No core is
/// written, which SIGQUIT's default action would: PRISM ends in order. The
/// signal is raised on the calling thread, which takes it before the call
/// returns: One sent to the process goes to the main thread, and where its
/// action dumps core the kernel ends the process only once that thread
/// takes it, which the exit below would beat.
pub fn die_by(sig: i32) -> ! {
    // SAFETY: PR_SET_DUMPABLE takes one integer argument; then a default
    // disposition is restored.
    unsafe {
        prctl(PR_SET_DUMPABLE, 0 as c_ulong);
        signal(sig, SIG_DFL);
    }
    raise(sig);
    std::process::exit(128 + sig)
}

/// Signal one process. Refuses pid 0 and 1, which kill(2) reads as the
/// caller's own group and as init, and the caller itself.
pub fn signal_process(pid: u32, sig: i32) -> io::Result<()> {
    let id = c_int::try_from(pid).unwrap_or(0);
    if id <= 1 || id == getpid() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("process {pid} is not one to signal")));
    }
    if kill(id, sig) == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn signal_self(sig: i32) {
    kill(getpid(), sig);
}

/// Refuses group 0 and 1, which kill(2) reads as the caller's own group and as
/// every process on the box, and the caller's own group.
fn group_target(pgid: u32) -> io::Result<c_int> {
    let id = c_int::try_from(pgid).unwrap_or(0);
    if id <= 1 || id == getpgrp() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("process group {pgid} is not a child's group"),
        ));
    }
    Ok(-id)
}

pub fn signal_group(pgid: u32, sig: i32) -> io::Result<()> {
    let target = group_target(pgid)?;
    if kill(target, sig) == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Whether any process, a zombie included, is still in group `pgid`.
pub fn group_exists(pgid: u32) -> bool {
    let Ok(target) = group_target(pgid) else {
        return false;
    };
    kill(target, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(EPERM)
}

/// Reap every child of this process in group `pgid` that has ended.
pub fn reap_group(pgid: u32) {
    let Ok(target) = group_target(pgid) else {
        return;
    };
    let mut status: c_int = 0;
    // SAFETY: waitpid writes only the status it is handed.
    while unsafe { waitpid(target, &mut status, WNOHANG) } > 0 {}
}

/// Signal the process group the process behind `process` leads, by the
/// process itself and not by its number: The group that was started is the
/// one signalled, whether or not its leader has been waited for since.
pub fn signal_group_of(process: BorrowedFd, sig: i32) -> io::Result<()> {
    // SAFETY: pidfd_send_signal reads four integers, its siginfo null.
    let rc = unsafe {
        syscall(
            SYS_PIDFD_SEND_SIGNAL,
            c_long::from(process.as_raw_fd()),
            c_long::from(sig),
            0 as c_long,
            PIDFD_SIGNAL_PROCESS_GROUP,
        )
    };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Whether any process, a zombie included, is still in the group the process
/// behind `process` leads.
pub fn group_of_exists(process: BorrowedFd) -> bool {
    match signal_group_of(process, 0) {
        Ok(()) => true,
        Err(e) => e.raw_os_error() == Some(EPERM),
    }
}

/// A descriptor on process `pid`. It holds the process's identity, not its
/// number: It reads ready once that process has ended, and is never
/// another's that takes the number later.
pub fn process(pid: u32) -> io::Result<OwnedFd> {
    let id = c_int::try_from(pid)
        .ok()
        .filter(|&id| id > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{pid} names no process")))?;
    // SAFETY: pidfd_open reads two integers.
    let fd = unsafe { syscall(SYS_PIDFD_OPEN, c_long::from(id), 0 as c_long) };
    let fd = c_int::try_from(fd).ok().filter(|&fd| fd >= 0).ok_or_else(io::Error::last_os_error)?;
    // SAFETY: The kernel opened the descriptor for this call alone.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A duplicate of descriptor `fd` of the process behind `process`, on the
/// same open file: What that process holds through it, a lock among it, the
/// caller holds too, and goes on holding once the process has ended. The
/// caller must be allowed to trace the process. Linux 5.6.
pub fn descriptor_of(process: BorrowedFd, fd: c_int) -> io::Result<OwnedFd> {
    // SAFETY: pidfd_getfd reads three integers.
    let got = unsafe { syscall(SYS_PIDFD_GETFD, c_long::from(process.as_raw_fd()), c_long::from(fd), 0 as c_long) };
    let got = c_int::try_from(got).ok().filter(|&got| got >= 0).ok_or_else(io::Error::last_os_error)?;
    // SAFETY: The kernel opened the descriptor for this call alone.
    Ok(unsafe { OwnedFd::from_raw_fd(got) })
}

/// The kernel's if_dqblk: The limits in KiB, 0 for none, and the use in
/// bytes.
#[repr(C)]
#[derive(Default)]
struct Quota {
    hard: u64,
    soft: u64,
    used: u64,
    files: [u64; 3],
    graces: [u64; 2],
    valid: u32,
}

/// The bytes user `uid` may still take of the file system `on` is on, by its
/// quota there: None where it has none.
pub fn quota_left(on: BorrowedFd, uid: u32) -> Option<u64> {
    let mut quota = Quota::default();
    // SAFETY: quotactl_fd reads three integers and writes the one record it
    // is handed, laid out as the kernel's.
    let rc = unsafe { syscall(SYS_QUOTACTL_FD, c_long::from(on.as_raw_fd()), GET_USER_QUOTA, c_long::from(uid), ptr::from_mut(&mut quota)) };
    let limit = [quota.hard, quota.soft].into_iter().find(|limit| *limit > 0).filter(|_| rc == 0)?;
    Some(limit.saturating_mul(1024).saturating_sub(quota.used))
}

/// How the child behind `process` ended, as wait(2) packs it: None while it
/// still runs. This is the wait for it, which a child is given once.
pub fn ended(process: BorrowedFd) -> io::Result<Option<i32>> {
    let mut info = SigInfo { signo: 0, errno: 0, code: 0, pad: 0, pid: 0, uid: 0, status: 0, rest: [0; 25] };
    // SAFETY: waitid writes only the siginfo it is handed.
    while unsafe { waitid(P_PIDFD, process.as_raw_fd().unsigned_abs(), &mut info, WEXITED | WNOHANG) } != 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    if info.pid == 0 {
        return Ok(None);
    }
    Ok(Some(match info.code {
        CLD_EXITED => (info.status & 0xff) << 8,
        CLD_DUMPED => (info.status & 0x7f) | 0x80,
        _ => info.status & 0x7f,
    }))
}

/// One descriptor a wait watches, for as long as the descriptor is borrowed.
#[repr(transparent)]
pub struct Watched<'a>(PollFd, PhantomData<BorrowedFd<'a>>);

impl<'a> Watched<'a> {
    /// Ready once `fd` has something to read: A process's descriptor once
    /// the process has ended, a pipe once it holds a byte.
    pub fn readable(fd: BorrowedFd<'a>) -> Watched<'a> {
        Watched(PollFd { fd: fd.as_raw_fd(), events: POLLIN, revents: 0 }, PhantomData)
    }

    /// Ready once the kernel says the file behind `fd` changed after it was
    /// last read, as a cgroup's events file does.
    pub fn changed(fd: BorrowedFd<'a>) -> Watched<'a> {
        Watched(PollFd { fd: fd.as_raw_fd(), events: POLLPRI, revents: 0 }, PhantomData)
    }

    /// A place in a set that watches nothing.
    pub fn nothing() -> Watched<'a> {
        Watched(PollFd { fd: -1, events: 0, revents: 0 }, PhantomData)
    }

    /// Whether the last wait found it ready: What it watches for, or an
    /// error or a hangup on the descriptor, which end a wait as well.
    pub fn ready(&self) -> bool {
        self.0.revents != 0
    }
}

/// Wait until one of `set` is ready or `timeout` passes, with no bound where
/// there is none: Whether one is ready. The kernel wakes the wait at the
/// event itself, so nothing is looked at in between and nothing that happens
/// between the caller's last look and the wait is missed. An error is no
/// wait that ran: A caller ends its own wait on one and does not ask again.
pub fn wait_on(set: &mut [Watched], timeout: Option<Duration>) -> io::Result<bool> {
    let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
    loop {
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        let spec = left.map(|l| Timespec {
            tv_sec: i64::try_from(l.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: c_long::from(l.subsec_nanos()),
        });
        let within = spec.as_ref().map_or(ptr::null(), ptr::from_ref);
        // SAFETY: A Watched is a pollfd and nothing else, and ppoll reads and
        // writes only the `set.len()` of them and reads the timeout.
        let ready = unsafe { ppoll(set.as_mut_ptr().cast(), set.len() as c_ulong, within, ptr::null()) };
        if ready >= 0 {
            return Ok(ready > 0);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// One of PRISM's own limits, which a child starts under: u64::MAX is none.
fn limit(which: c_long) -> io::Result<Rlimit> {
    let mut now = Rlimit { cur: 0, max: 0 };
    // SAFETY: With no new limit to set, prlimit64 writes the calling
    // process's own into the struct it is pointed at and changes nothing.
    let rc = unsafe { syscall(SYS_PRLIMIT64, 0 as c_long, which, ptr::null::<Rlimit>(), ptr::from_mut(&mut now)) };
    if rc == 0 { Ok(now) } else { Err(io::Error::last_os_error()) }
}

/// The limit on the memory PRISM locks, soft then hard, in bytes.
pub fn locked_limit() -> io::Result<(u64, u64)> {
    limit(RLIMIT_MEMLOCK).map(|now| (now.cur, now.max))
}

/// Take PRISM's own soft limit on a core file to its hard one, or to 0. The
/// hard one stays, so a program PRISM starts can raise its own.
pub fn core_files(kept: bool) -> io::Result<()> {
    let Rlimit { max, .. } = limit(RLIMIT_CORE)?;
    let own = Rlimit { cur: if kept { max } else { 0 }, max };
    // SAFETY: prlimit64 reads the struct it is pointed at, and writes no old
    // limit where it is given no place for one.
    let rc = unsafe { syscall(SYS_PRLIMIT64, 0 as c_long, RLIMIT_CORE, ptr::from_ref(&own), ptr::null_mut::<Rlimit>()) };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

pub fn euid() -> u32 {
    geteuid()
}

pub fn egid() -> u32 {
    getegid()
}

pub fn uid() -> u32 {
    getuid()
}

pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

pub fn account_by_name(name: &str) -> io::Result<Option<Account>> {
    let cname = c_string(name)?;
    // SAFETY: Every pointer handed to getpwnam_r is valid for the call.
    lookup(|pwd, buf, len, out| unsafe { getpwnam_r(cname.as_ptr(), pwd, buf, len, out) })
}

pub fn account_by_uid(uid: u32) -> io::Result<Option<Account>> {
    // SAFETY: Every pointer handed to getpwuid_r is valid for the call.
    lookup(|pwd, buf, len, out| unsafe { getpwuid_r(uid, pwd, buf, len, out) })
}

fn c_string(s: &str) -> io::Result<CString> {
    CString::new(s).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name holds a NUL"))
}

fn lookup(
    call: impl Fn(*mut Passwd, *mut c_char, usize, *mut *mut Passwd) -> c_int,
) -> io::Result<Option<Account>> {
    let mut size = 1024;
    loop {
        let mut buf: Vec<c_char> = vec![0; size];
        let mut pwd = Passwd {
            pw_name: ptr::null_mut(),
            pw_passwd: ptr::null_mut(),
            pw_uid: 0,
            pw_gid: 0,
            pw_gecos: ptr::null_mut(),
            pw_dir: ptr::null_mut(),
            pw_shell: ptr::null_mut(),
        };
        let mut out: *mut Passwd = ptr::null_mut();
        let rc = call(&mut pwd, buf.as_mut_ptr(), buf.len(), &mut out);
        if rc == ERANGE && size < 1 << 20 {
            size *= 4;
            continue;
        }
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        if out.is_null() || pwd.pw_name.is_null() || pwd.pw_dir.is_null() {
            return Ok(None);
        }
        // SAFETY: On success both strings point into buf, which is alive here.
        let (name, dir) = unsafe { (CStr::from_ptr(pwd.pw_name), CStr::from_ptr(pwd.pw_dir)) };
        return Ok(Some(Account {
            name: name.to_string_lossy().into_owned(),
            uid: pwd.pw_uid,
            gid: pwd.pw_gid,
            home: PathBuf::from(OsString::from_vec(dir.to_bytes().to_vec())),
        }));
    }
}

/// The supplementary groups `name` belongs to, `gid` among them.
pub fn group_list(name: &str, gid: u32) -> io::Result<Vec<u32>> {
    let cname = c_string(name)?;
    let mut room: c_int = 32;
    loop {
        let mut groups = vec![0u32; room as usize];
        let mut count = room;
        // SAFETY: groups holds `count` entries, as getgrouplist is told.
        let rc = unsafe { getgrouplist(cname.as_ptr(), gid, groups.as_mut_ptr(), &mut count) };
        if rc >= 0 {
            groups.truncate(count.max(0) as usize);
            return Ok(groups);
        }
        room = if count > room { count } else { room * 2 };
        if room > 65_536 {
            return Err(io::Error::other(format!("{name} belongs to too many groups")));
        }
    }
}

/// What a child finds laid over the box's own files, in a mount namespace
/// of its own that no other process sees into.
pub struct View {
    /// For a PRISM that is not root, its user's line and its group's: The
    /// mounts are then made in a user namespace of the child's own, which
    /// knows each of the two by its own number and no other.
    pub own: Option<[CString; 2]>,
    /// Each file or folder laid, in turn.
    pub laid: Vec<Mount>,
}

/// A file or folder laid over another.
pub struct Mount {
    pub from: CString,
    pub at: CString,
    pub how: How,
}

pub enum How {
    /// It is found there itself.
    Itself,
    /// It is found there, and only read.
    Sealed,
    /// An overlay shows it there, by these options of mount(2)'s, which name
    /// it and where what is written goes.
    Overlay(CString),
}

/// What mount_setattr(2) is asked to change of a mount.
#[repr(C)]
struct MountAttr {
    set: u64,
    clear: u64,
    propagation: u64,
    userns: u64,
}

/// What a child is started with: Every string and number its start hands the
/// kernel, readied before the fork, since the child may allocate nothing.
pub struct Start<'a> {
    /// The files to run, tried in order as execvp tries them: The program
    /// itself where its name holds a slash, else that name under each
    /// directory of the child's PATH.
    pub tries: &'a [CString],
    pub argv: &'a [CString],
    pub env: &'a [CString],
    pub cwd: Option<&'a CStr>,
    /// Its stdin, stdout and stderr, each a descriptor above 2: None leaves
    /// PRISM's own.
    pub stdio: [Option<RawFd>; 3],
    /// The cgroup it is born in, open as that cgroup's directory.
    pub cgroup: RawFd,
    /// The limit on the memory it locks, soft then hard, in bytes: Set
    /// ahead of its ids, since a hard limit is raised by root alone.
    pub locked: Option<(u64, u64)>,
    /// The uid, gid and groups it takes, for which PRISM must be root.
    pub ids: Option<(u32, u32, &'a [u32])>,
    /// A descriptor left open past its exec, where every other closes.
    pub keep: Option<RawFd>,
    /// The CPUs it runs on alone: Its affinity, which what it starts inherits.
    pub cpus: Option<&'a [u32]>,
    /// Make its group the foreground of the terminal on its stdin, as a
    /// shell hands a job the terminal.
    pub terminal: bool,
    /// What it finds laid over the box's own files: None leaves it in
    /// PRISM's namespaces.
    pub view: Option<&'a View>,
}

/// Start a child in a process group of its own, born inside its cgroup: The
/// kernel makes it there, so it joins nothing, and whatever it goes on to
/// start is born inside too. Returns its pid and a descriptor on it, held
/// from its birth, once it runs its program, or the error of the step that
/// failed, the child then waited for. The descriptor closes at an exec, and
/// the child itself never holds it. Until its exec the child holds every
/// signal blocked, so one sent to it then lands on the program, not on
/// PRISM's own handlers, which it still carries.
pub fn start(s: &Start) -> io::Result<(u32, OwnedFd)> {
    let mask = s.cpus.map(mask_of).transpose()?;
    let end = ptr::null::<c_char>();
    let argv: Vec<*const c_char> = s.argv.iter().map(|a| a.as_ptr()).chain([end]).collect();
    // What a shell is handed for a file the kernel runs as no program: sh,
    // the file in the slot left for it, and the arguments.
    let mut script: Vec<*const c_char> =
        [c"/bin/sh".as_ptr(), end].into_iter().chain(s.argv.iter().skip(1).map(|a| a.as_ptr())).chain([end]).collect();
    let env: Vec<*const c_char> = s.env.iter().map(|e| e.as_ptr()).chain([end]).collect();
    let (mut said, says) = io::pipe()?;
    let every = SigSet([!0; 16]);
    let mut before = SigSet([0; 16]);
    let mut held: c_int = -1;
    let mut args = CloneArgs {
        flags: CLONE_INTO_CGROUP | CLONE_PIDFD,
        pidfd: ptr::from_mut(&mut held) as u64,
        child_tid: 0,
        parent_tid: 0,
        exit_signal: SIGCHLD,
        stack: 0,
        stack_size: 0,
        tls: 0,
        set_tid: 0,
        set_tid_size: 0,
        cgroup: u64::from(s.cgroup.unsigned_abs()),
    };
    // SAFETY: clone3 reads the arguments it is given the size of and writes
    // the child's descriptor where they point, and with no stack of its own
    // for the child is a fork: The child runs on a copy of this thread's
    // memory, and does only what become_program's contract allows before it
    // execs or exits. The signal masks are valid for both calls that read or
    // write them.
    let (pid, failed) = unsafe {
        pthread_sigmask(SIG_SETMASK, &every, &mut before);
        let pid = syscall(SYS_CLONE3, &mut args as *mut CloneArgs, std::mem::size_of::<CloneArgs>());
        if pid == 0 {
            let (errno, step) = match s.view.map_or((0, 0), |view| look(view)) {
                (0, _) => (become_program(s, mask.as_ref(), &argv, &mut script, &env), 0),
                failed => failed,
            };
            let words = [errno, step];
            write(says.as_raw_fd(), words.as_ptr().cast(), std::mem::size_of_val(&words));
            _exit(127)
        }
        let failed = (pid < 0).then(io::Error::last_os_error);
        pthread_sigmask(SIG_SETMASK, &before, ptr::null_mut());
        (pid, failed)
    };
    if let Some(e) = failed {
        return Err(io::Error::new(e.kind(), format!("the kernel started no process in its cgroup: {e}")));
    }
    // The pipe closes at the child's exec: Nothing read is a child that runs
    // its program, and eight bytes are the errno of the step that failed and
    // which step of its view that was, 0 for one past them all.
    drop(says);
    let mut words = [0u8; 8];
    let mut got = 0;
    while got < words.len() {
        match said.read(&mut words[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    // SAFETY: The kernel opened the descriptor for this start alone.
    let process = unsafe { OwnedFd::from_raw_fd(held) };
    let pid = u32::try_from(pid).map_err(|_| io::Error::other("the kernel named a child no pid names"))?;
    if got == 0 {
        return Ok((pid, process));
    }
    let _ = wait_on(&mut [Watched::readable(process.as_fd())], None);
    let _ = ended(process.as_fd());
    if got < words.len() {
        return Err(io::Error::other("a child ended before it said why it did not start"));
    }
    let (errno, step) = words.split_at(4);
    let number = |bytes: &[u8]| bytes.try_into().map_or(0, i32::from_ne_bytes);
    let e = io::Error::from_raw_os_error(number(errno));
    let laid = usize::try_from(number(step)).unwrap_or(0).checked_sub(2).and_then(|nth| s.view?.laid.get(nth));
    Err(match (number(step), laid) {
        (0, _) => e,
        (_, Some(Mount { from, at, .. })) => io::Error::new(e.kind(), format!("{} was not laid over {}: {e}", from.to_string_lossy(), at.to_string_lossy())),
        (_, None) => io::Error::new(e.kind(), format!("the kernel gave it no mount namespace of its own: {e}")),
    })
}

/// Give the calling child a mount namespace of its own and lay `view` in it:
/// 0, or the errno of the step that failed and which it was, 1 for the
/// namespace and 2 on for each file or folder in turn. Nothing is laid
/// before every mount it starts from is private, so none is ever laid for
/// another process.
///
/// # Safety
///
/// As become_program's: The caller is the one thread of a process just
/// forked.
unsafe fn look(view: &View) -> (c_int, c_int) {
    // SAFETY: Only async-signal-safe calls are made, on memory readied before
    // the fork, each string of it ended by its own NUL.
    unsafe {
        if unshare(CLONE_NEWNS | if view.own.is_some() { CLONE_NEWUSER } else { 0 }) != 0 {
            return (*__errno_location(), 1);
        }
        if let Some([user, group]) = &view.own {
            // A group is mapped by one who may not take others only once
            // setgroups is given up.
            for (path, line) in [(c"/proc/self/setgroups", c"deny"), (c"/proc/self/uid_map", user.as_c_str()), (c"/proc/self/gid_map", group.as_c_str())] {
                let fd = open(path.as_ptr(), O_WRONLY | O_CLOEXEC);
                let len = line.count_bytes();
                if fd < 0 || write(fd, line.as_ptr().cast(), len).cast_unsigned() != len {
                    return (*__errno_location(), 1);
                }
                close(fd);
            }
        }
        if mount(ptr::null(), c"/".as_ptr(), ptr::null(), MS_REC | MS_PRIVATE, ptr::null()) != 0 {
            return (*__errno_location(), 1);
        }
        let reads = MountAttr { set: MOUNT_ATTR_RDONLY, clear: 0, propagation: 0, userns: 0 };
        for (step, Mount { from, at, how }) in (2..).zip(&view.laid) {
            let bound = || mount(from.as_ptr(), at.as_ptr(), ptr::null(), MS_BIND | MS_REC, ptr::null()) == 0;
            let laid = match how {
                How::Itself => bound(),
                How::Sealed => bound() && syscall(SYS_MOUNT_SETATTR, AT_FDCWD, at.as_ptr(), AT_RECURSIVE, ptr::from_ref(&reads), size_of::<MountAttr>()) == 0,
                How::Overlay(options) => mount(c"overlay".as_ptr(), at.as_ptr(), c"overlay".as_ptr(), 0, options.as_ptr().cast()) == 0,
            };
            if !laid {
                return (*__errno_location(), step);
            }
        }
    }
    (0, 0)
}

/// The child's half of `start`, between its fork and its exec, in the order
/// the standard library's own child takes: Its stdio, its directory, its
/// group, the memory it may lock, then its user, the descriptor it keeps, its
/// CPUs and the terminal.
/// Returns only when a step fails, with that step's errno.
///
/// # Safety
///
/// The caller is the one thread of a process just forked from a threaded
/// one, with every signal blocked. `argv`, `script` and `env` each end in a
/// null, and `script` holds the slot at 1 for the file a shell is handed.
unsafe fn become_program(
    s: &Start,
    mask: Option<&Mask>,
    argv: &[*const c_char],
    script: &mut [*const c_char],
    env: &[*const c_char],
) -> c_int {
    // SAFETY: Only async-signal-safe calls are made, on memory readied before
    // the fork: Nothing is allocated and nothing can panic.
    unsafe {
        for (to, from) in (0..).zip(s.stdio) {
            if let Some(from) = from
                && dup2(from, to) < 0
            {
                return *__errno_location();
            }
        }
        if let Some(dir) = s.cwd
            && chdir(dir.as_ptr()) != 0
        {
            return *__errno_location();
        }
        if setpgid(0, 0) != 0 {
            return *__errno_location();
        }
        // The standard library ignores SIGPIPE for PRISM, which a program
        // would inherit.
        signal(SIGPIPE, SIG_DFL);
        if let Some((cur, max)) = s.locked {
            let limit = Rlimit { cur, max };
            if syscall(SYS_PRLIMIT64, 0 as c_long, RLIMIT_MEMLOCK, ptr::from_ref(&limit), ptr::null_mut::<Rlimit>()) != 0 {
                return *__errno_location();
            }
        }
        if let Some((uid, gid, groups)) = s.ids {
            if syscall(SYS_SET_IDS.0, groups.len(), groups.as_ptr()) != 0
                || syscall(SYS_SET_IDS.1, c_long::from(gid)) != 0
                || syscall(SYS_SET_IDS.2, c_long::from(uid)) != 0
            {
                return *__errno_location();
            }
            // The three calls go by numbers this module keeps: A child that
            // is not the user it was to become runs nothing.
            if getuid() != uid || geteuid() != uid || getgid() != gid || getegid() != gid {
                return EPERM;
            }
        }
        if let Some(fd) = s.keep {
            let flags = fcntl(fd, F_GETFD);
            if flags < 0 || fcntl(fd, F_SETFD, flags & !FD_CLOEXEC) != 0 {
                return *__errno_location();
            }
        }
        if let Some(mask) = mask
            && sched_setaffinity(0, std::mem::size_of_val(mask), mask.as_ptr()) != 0
        {
            return *__errno_location();
        }
        if s.terminal {
            signal(SIGTTOU, SIG_IGN);
            let errno = if tcsetpgrp(0, getpid()) == 0 { 0 } else { *__errno_location() };
            signal(SIGTTOU, SIG_DFL);
            if errno != 0 {
                return errno;
            }
        }
        // A signal sent to the child since its fork has waited behind the
        // mask and lands as it empties. It is the program's: PRISM's handler,
        // which the child still carries and which would tell PRISM the
        // signal was PRISM's own, goes first, as the exec would drop it.
        let caught = CAUGHT.load(Ordering::Relaxed);
        for sig in 1..64 {
            if caught & (1 << sig) != 0 {
                signal(sig, SIG_DFL);
            }
        }
        let none = SigSet([0; 16]);
        pthread_sigmask(SIG_SETMASK, &none, ptr::null_mut());
        let mut denied = false;
        for file in s.tries {
            execve(file.as_ptr(), argv.as_ptr(), env.as_ptr());
            match *__errno_location() {
                ENOEXEC => {
                    script[1] = file.as_ptr();
                    execve(c"/bin/sh".as_ptr(), script.as_ptr(), env.as_ptr());
                    return *__errno_location();
                }
                EACCES => denied = true,
                ENOENT | ESTALE | ENOTDIR | ENODEV | ETIMEDOUT => {}
                other => return other,
            }
        }
        if denied { EACCES } else { ENOENT }
    }
}


/// Make the child `cmd` starts the leader of a session of its own, with no
/// terminal: Neither a hangup nor an interrupt of PRISM's terminal reaches it.
pub fn own_session(cmd: &mut Command) {
    // SAFETY: The hook makes one async-signal-safe call, and allocates nothing.
    unsafe {
        cmd.pre_exec(|| {
            if setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Have the child `cmd` starts move itself into the cgroup whose
/// cgroup.procs is open as `procs`, before it becomes its program, so it is
/// that program nowhere else. `procs` stays open until the child is started.
pub fn born_in(cmd: &mut Command, procs: BorrowedFd<'_>) {
    let fd = procs.as_raw_fd();
    // SAFETY: The hook makes one async-signal-safe call, and allocates nothing.
    unsafe {
        cmd.pre_exec(move || {
            // A 0 names the process that writes it.
            if write(fd, b"0".as_ptr().cast(), 1) != 1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Whether PRISM's group is the foreground of the terminal on its stdin.
pub fn holds_terminal() -> bool {
    let foreground = tcgetpgrp(0);
    foreground > 0 && foreground == getpgrp()
}


/// Make PRISM's group the foreground of the terminal on its stdin again.
pub fn take_terminal() {
    // SAFETY: SIGTTOU is ignored for the one call, then set back as it was.
    unsafe {
        let before = signal(SIGTTOU, SIG_IGN);
        tcsetpgrp(0, getpgrp());
        signal(SIGTTOU, before);
    }
}

type Mask = [u64; (MASK_CPUS / 64) as usize];

fn mask_of(cpus: &[u32]) -> io::Result<Mask> {
    if cpus.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "an empty CPU list"));
    }
    let mut mask: Mask = [0; (MASK_CPUS / 64) as usize];
    for &cpu in cpus {
        if cpu >= MASK_CPUS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("CPU {cpu} is past the {MASK_CPUS} an affinity mask holds"),
            ));
        }
        mask[(cpu / 64) as usize] |= 1 << (cpu % 64);
    }
    Ok(mask)
}

/// The CPUs the calling thread may run on.
pub fn thread_cpus() -> io::Result<Vec<u32>> {
    let mut mask: Mask = [0; (MASK_CPUS / 64) as usize];
    // SAFETY: The kernel writes at most the size given into the mask.
    if unsafe { sched_getaffinity(0, std::mem::size_of_val(&mask), mask.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((0..MASK_CPUS).filter(|&c| mask[(c / 64) as usize] & (1 << (c % 64)) != 0).collect())
}

/// Hold the calling thread to `cpus`.
pub fn pin_thread(cpus: &[u32]) -> io::Result<()> {
    let mask = mask_of(cpus)?;
    // SAFETY: The kernel reads the size given from the mask.
    if unsafe { sched_setaffinity(0, std::mem::size_of_val(&mask), mask.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Let the calling thread run on every CPU it may have, one that comes
/// online after this with them.
pub fn free_thread() -> io::Result<()> {
    let mask: Mask = [u64::MAX; (MASK_CPUS / 64) as usize];
    // SAFETY: The kernel reads the size given from the mask.
    if unsafe { sched_setaffinity(0, std::mem::size_of_val(&mask), mask.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Hold the thread `tid`, of this process or another, to the one CPU `cpu`.
pub fn pin_task(tid: u32, cpu: u32) -> io::Result<()> {
    let mask = mask_of(&[cpu])?;
    let tid = c_int::try_from(tid).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "no thread has that id"))?;
    // SAFETY: The kernel reads the size given from the mask.
    if unsafe { sched_setaffinity(tid, std::mem::size_of_val(&mask), mask.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A descriptor the kernel's word of what it is set to watch is read from,
/// without waiting.
pub fn watches() -> io::Result<OwnedFd> {
    // SAFETY: inotify_init1 takes its flags and gives a new descriptor or -1.
    let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The descriptor is new, and this is its one owner.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn watch(watches: BorrowedFd, path: &Path, mask: u32) -> io::Result<()> {
    let named = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("{} holds a NUL", path.display())))?;
    // SAFETY: The path is a C string that outlives the call.
    if unsafe { inotify_add_watch(watches.as_raw_fd(), named.as_ptr(), mask) } < 0 {
        let e = io::Error::last_os_error();
        return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display())));
    }
    Ok(())
}

/// Have `watches` tell of the directory at `dir`: Each file made there,
/// removed, moved in or out, or written. One watched already stays so.
pub fn watch_entries(watches: BorrowedFd, dir: &Path) -> io::Result<()> {
    watch(watches, dir, IN_ENTRIES)
}

/// A descriptor the kernel's uevents are read from, without waiting: Its
/// word that an object of its own was added, removed or changed, sent for
/// every object on the box to any process that listens.
pub fn uevents() -> io::Result<OwnedFd> {
    // SAFETY: socket takes three integers and gives a new descriptor or -1.
    let fd = unsafe { socket(AF_NETLINK, SOCK_RAW | SOCK_NONBLOCK | SOCK_CLOEXEC, NETLINK_KOBJECT_UEVENT) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The descriptor is new, and this is its one owner.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let addr = SockaddrNl { family: AF_NETLINK as u16, pad: 0, pid: 0, groups: UEVENT_KERNEL };
    // SAFETY: bind reads the one address it is handed, of the size given.
    if unsafe { bind(fd.as_raw_fd(), &addr, size_of::<SockaddrNl>() as u32) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fd)
}

/// The kernel's word of writes to files: Its descriptor is readable once any
/// of them has been written to, so a wait on it asks no clock.
pub struct Writes(File);

impl Writes {
    /// A watch on each of `paths`, every one a file that is there.
    pub fn to(paths: &[&Path]) -> io::Result<Writes> {
        let fd = watches()?;
        for path in paths {
            watch(fd.as_fd(), path, IN_MODIFY)?;
        }
        Ok(Writes(File::from(fd)))
    }

    /// What a wait watches.
    pub fn event(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }

    /// Take what the kernel has told since the last take: Whether it told of
    /// a write.
    pub fn take(&mut self) -> bool {
        let mut told = [0u8; 4096];
        let mut any = false;
        while self.0.read(&mut told).is_ok_and(|n| n > 0) {
            any = true;
        }
        any
    }
}

/// The kernel's word of who has one file open: Its descriptor is readable
/// once the file has been opened or an open of it closed, so a wait on it
/// asks no clock.
pub struct Opens {
    told: File,
    /// The opens made since the watch began and not closed since.
    open: usize,
    /// The kernel dropped part of what it had to tell, so the count is no
    /// longer known.
    lost: bool,
}

impl Opens {
    /// A watch on the file `file` holds open, whatever its path names now.
    /// The opens made before it are not counted.
    pub fn of(file: BorrowedFd) -> io::Result<Opens> {
        let fd = watches()?;
        watch(fd.as_fd(), Path::new(&format!("/proc/self/fd/{}", file.as_raw_fd())), IN_OPEN | IN_CLOSE)?;
        Ok(Opens { told: File::from(fd), open: 0, lost: false })
    }

    /// What a wait watches.
    pub fn event(&self) -> BorrowedFd<'_> {
        self.told.as_fd()
    }

    /// Take what the kernel has told since the last take: Whether an open
    /// made since the watch began may still be held, as it is for as long
    /// as a process waits on a lock on the file. True from then on where
    /// the kernel dropped part of its word.
    pub fn held(&mut self) -> bool {
        self.opened();
        self.lost || self.open > 0
    }

    /// Take what the kernel has told since the last take: Whether the file
    /// was opened in it, or may have been where part of its word was
    /// dropped.
    pub fn opened(&mut self) -> bool {
        let mut opened = false;
        let mut told = [0u8; 4096];
        while let Ok(n) = self.told.read(&mut told)
            && n > 0
        {
            // Each event is four 32-bit words, its mask the second and the
            // length of the name after it the fourth.
            let mut at = 0;
            while let Some(event) = told[..n].get(at..at + 16) {
                let word = |i: usize| u32::from_ne_bytes([event[i], event[i + 1], event[i + 2], event[i + 3]]);
                let mask = word(4);
                self.lost |= mask & IN_Q_OVERFLOW != 0;
                opened |= mask & (IN_OPEN | IN_Q_OVERFLOW) != 0;
                if mask & IN_OPEN != 0 {
                    self.open += 1;
                }
                if mask & IN_CLOSE != 0 {
                    self.open = self.open.saturating_sub(1);
                }
                at += 16 + word(12) as usize;
            }
        }
        opened
    }
}


/// The running kernel's release as uname names it to this process, such as
/// 7.3.9-arch1-1.
pub fn kernel_release() -> io::Result<String> {
    let mut name = Utsname {
        sysname: [0; 65],
        nodename: [0; 65],
        release: [0; 65],
        version: [0; 65],
        machine: [0; 65],
        domainname: [0; 65],
    };
    // SAFETY: uname fills the one struct it is handed.
    if unsafe { uname(&mut name) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let bytes: Vec<u8> = name.release.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Have the kernel send this process `sig` when its parent ends.
pub fn die_with_parent(sig: i32) -> io::Result<()> {
    // SAFETY: PR_SET_PDEATHSIG takes one integer argument.
    if unsafe { prctl(PR_SET_PDEATHSIG, sig as c_ulong) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// bpf(2)'s argument for the next id of a kind of object and for a
/// descriptor on the object an id names.
#[repr(C)]
struct BpfById {
    id: u32,
    next_id: u32,
    open_flags: u32,
}

/// bpf(2)'s argument for what the kernel tells of the object behind a
/// descriptor.
#[repr(C)]
struct BpfTold {
    fd: u32,
    len: u32,
    info: u64,
}

/// bpf(2)'s argument for a lookup in a map.
#[repr(C)]
struct BpfLookup {
    fd: u32,
    pad: u32,
    key: u64,
    value: u64,
    flags: u64,
}

/// The kernel's struct bpf_map_info, as far as the types its value is read
/// by.
#[repr(C)]
#[derive(Default)]
struct BpfMapInfo {
    kind: u32,
    id: u32,
    key_size: u32,
    value_size: u32,
    max_entries: u32,
    map_flags: u32,
    name: [u8; 16],
    ifindex: u32,
    btf_vmlinux_value_type_id: u32,
    netns_dev: u64,
    netns_ino: u64,
    btf_id: u32,
    btf_key_type_id: u32,
    btf_value_type_id: u32,
    pad: u32,
}

/// The kernel's struct bpf_link_info, as far as the map a struct_ops link
/// attaches: In a link of another kind the same bytes say something else.
#[repr(C)]
#[derive(Default)]
struct BpfLinkInfo {
    kind: u32,
    id: u32,
    prog_id: u32,
    pad: u32,
    map_id: u32,
    more: u32,
}

/// The kernel's struct bpf_btf_info.
#[repr(C)]
#[derive(Default)]
struct BpfBtfInfo {
    btf: u64,
    btf_size: u32,
    id: u32,
    name: u64,
    name_len: u32,
    kernel_btf: u32,
}

/// One bpf(2) call.
///
/// # Safety
/// `arg` is the kernel's argument for `command`, and each address it holds
/// is good for as many bytes as the kernel reads or writes there.
unsafe fn bpf<T>(command: c_long, arg: &mut T) -> io::Result<c_long> {
    // SAFETY: The kernel reads the argument and no more than its size; what
    // it holds is the caller's to vouch for.
    let rc = unsafe { syscall(SYS_BPF, command, ptr::from_mut(arg), size_of::<T>()) };
    if rc < 0 { Err(io::Error::last_os_error()) } else { Ok(rc) }
}

/// A descriptor on the object `id` names to `command`, opened under `flags`.
fn bpf_by_id(command: c_long, id: u32, flags: u32) -> io::Result<OwnedFd> {
    let mut arg = BpfById { id, next_id: 0, open_flags: flags };
    // SAFETY: The kernel reads three integers.
    let fd = unsafe { bpf(command, &mut arg) }?;
    let fd = c_int::try_from(fd).map_err(|_| io::Error::other("bpf gave no descriptor"))?;
    // SAFETY: The kernel opened the descriptor for this call alone.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// What the kernel tells of the object behind `fd`, written over `info`,
/// one of the kernel's own records and at most its size.
///
/// # Safety
/// `T` is the head of the kernel's record for that kind of object, and each
/// address `info` holds is good for the bytes the record says lie there.
unsafe fn bpf_told<T>(fd: BorrowedFd, info: &mut T) -> io::Result<()> {
    let len = u32::try_from(size_of::<T>()).map_err(|_| io::Error::other("a record past bpf's reach"))?;
    let mut arg = BpfTold { fd: fd.as_raw_fd().unsigned_abs(), len, info: ptr::from_mut(info) as u64 };
    // SAFETY: The kernel writes at most `len` bytes at `info`, which is
    // that long; the addresses inside it are the caller's to vouch for.
    unsafe { bpf(BPF_OBJ_GET_INFO_BY_FD, &mut arg) }.map(drop)
}

/// Which of the kernel's BPF objects a walk of ids goes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BpfIds {
    Maps,
    Links,
}

/// The id of the kernel's next BPF object of `ids` past `after`, the first
/// of them past 0: None past the last. Root's to ask.
pub fn bpf_next(ids: BpfIds, after: u32) -> io::Result<Option<u32>> {
    let command = match ids {
        BpfIds::Maps => BPF_MAP_GET_NEXT_ID,
        BpfIds::Links => BPF_LINK_GET_NEXT_ID,
    };
    let mut arg = BpfById { id: after, next_id: 0, open_flags: 0 };
    // SAFETY: The kernel reads one integer and writes one into the argument.
    match unsafe { bpf(command, &mut arg) } {
        Ok(_) => Ok(Some(arg.next_id)),
        Err(e) if e.raw_os_error() == Some(ENOENT) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The map the link `id` names attaches, where it is a struct_ops link:
/// None for a link of another kind.
pub fn bpf_link_map(id: u32) -> io::Result<Option<u32>> {
    let link = bpf_by_id(BPF_LINK_GET_FD_BY_ID, id, 0)?;
    let mut info = BpfLinkInfo::default();
    // SAFETY: The record is zeroed, so each address a link's kind reads
    // from it is null with no length, and the kernel writes integers alone.
    unsafe { bpf_told(link.as_fd(), &mut info) }?;
    Ok((info.kind == BPF_LINK_TYPE_STRUCT_OPS).then_some(info.map_id))
}

/// The bytes of the BTF object `id` names, as the kernel holds them.
pub fn bpf_btf(id: u32) -> io::Result<Vec<u8>> {
    let btf = bpf_by_id(BPF_BTF_GET_FD_BY_ID, id, 0)?;
    let mut info = BpfBtfInfo::default();
    // SAFETY: The record names no buffer, so the kernel writes its integers
    // alone, the object's size among them.
    unsafe { bpf_told(btf.as_fd(), &mut info) }?;
    let mut bytes = vec![0u8; info.btf_size as usize];
    let mut info = BpfBtfInfo { btf: bytes.as_mut_ptr() as u64, btf_size: info.btf_size, ..BpfBtfInfo::default() };
    // SAFETY: The kernel writes at most `btf_size` bytes at `btf`, which is
    // that long, and the record names no other buffer.
    unsafe { bpf_told(btf.as_fd(), &mut info) }?;
    bytes.truncate(info.btf_size as usize);
    Ok(bytes)
}

/// How many CPUs the kernel holds possible, which is how many values it
/// writes for one entry of a per-CPU map.
fn possible_cpus() -> io::Result<usize> {
    let listed = std::fs::read_to_string(POSSIBLE_CPUS)?;
    let mut count = 0usize;
    for part in listed.trim().split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        match (first.parse::<usize>(), last.parse::<usize>()) {
            (Ok(first), Ok(last)) if first <= last => count += last - first + 1,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{POSSIBLE_CPUS} reads {:?}", listed.trim()))),
        }
    }
    Ok(count)
}

/// A BPF map of the kernel's, open to read alone, with what the kernel
/// tells of it.
#[derive(Debug)]
pub struct BpfMap {
    fd: OwnedFd,
    kind: u32,
    key_size: u32,
    value_size: u32,
    max_entries: u32,
    name: String,
    btf_id: u32,
    btf_value_type_id: u32,
    /// How many values one lookup gives: One, and for a map that keeps a
    /// value a CPU one a possible CPU. None for a kind of map whose answer
    /// PRISM does not know the length of, which it looks nothing up in.
    values: Option<usize>,
}

impl BpfMap {
    /// The map `id` names. Root's to open.
    pub fn open(id: u32) -> io::Result<BpfMap> {
        let fd = bpf_by_id(BPF_MAP_GET_FD_BY_ID, id, BPF_F_RDONLY)?;
        let mut info = BpfMapInfo::default();
        // SAFETY: A map's record holds no address, and the kernel writes
        // no more of it than the argument's length.
        unsafe { bpf_told(fd.as_fd(), &mut info) }?;
        let values = match info.kind {
            BPF_MAP_TYPE_ARRAY => Some(1),
            BPF_MAP_TYPE_PERCPU_ARRAY => Some(possible_cpus()?),
            _ => None,
        };
        let name = info.name.split(|byte| *byte == 0).next().unwrap_or_default();
        Ok(BpfMap {
            fd,
            kind: info.kind,
            key_size: info.key_size,
            value_size: info.value_size,
            max_entries: info.max_entries,
            name: String::from_utf8_lossy(name).into_owned(),
            btf_id: info.btf_id,
            btf_value_type_id: info.btf_value_type_id,
            values,
        })
    }

    /// The kind of map, by the kernel's number for it.
    pub fn kind(&self) -> u32 {
        self.kind
    }

    pub fn value_size(&self) -> u32 {
        self.value_size
    }

    pub fn max_entries(&self) -> u32 {
        self.max_entries
    }

    /// Its name, as much of it as the kernel keeps.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The BTF object its types are in: 0 with none.
    pub fn btf_id(&self) -> u32 {
        self.btf_id
    }

    /// Its value's type in that object: 0 with none.
    pub fn btf_value_type_id(&self) -> u32 {
        self.btf_value_type_id
    }

    /// How many values one lookup gives, each a multiple of 8 bytes on from
    /// the one before: One, and for a per-CPU array one a possible CPU, in
    /// the kernel's order of them. None for a kind of map `lookup` refuses.
    pub fn values(&self) -> Option<usize> {
        self.values
    }

    /// The entry under `key`, read into `into`: Its value, and for a per-CPU
    /// array each possible CPU's. An array and a per-CPU array alone are
    /// looked up in.
    pub fn lookup(&self, key: &[u8], into: &mut Vec<u8>) -> io::Result<()> {
        let Some(values) = self.values else {
            return Err(io::Error::new(io::ErrorKind::Unsupported, format!("{} is no array PRISM looks up in", self.name)));
        };
        if key.len() != self.key_size as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} takes a key of {} bytes", self.name, self.key_size)));
        }
        // What the kernel writes for one lookup: The value, and for a map
        // that keeps one a CPU each possible CPU's, rounded up to 8 bytes.
        let answer = match values {
            1 if self.kind == BPF_MAP_TYPE_ARRAY => self.value_size as usize,
            cpus => (self.value_size as usize).next_multiple_of(8) * cpus,
        };
        into.clear();
        into.resize(answer, 0);
        let mut arg = BpfLookup { fd: self.fd.as_raw_fd().unsigned_abs(), pad: 0, key: key.as_ptr() as u64, value: into.as_mut_ptr() as u64, flags: 0 };
        // SAFETY: The kernel reads the map's key size at `key`, which is
        // that long, and writes one answer at `value`, which is as long as
        // the kernel sizes an answer of this kind of map.
        unsafe { bpf(BPF_MAP_LOOKUP_ELEM, &mut arg) }.map(drop)
    }
}
