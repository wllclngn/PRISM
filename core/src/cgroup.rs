//! The container. Every child runs in a cgroup of its own, made inside the
//! cgroup PRISM itself runs in. The kernel starts the child there, so it and
//! whatever it goes on to start are born inside it. A process that leaves the
//! child's group, by a session of its own or a second fork, is still there,
//! to be named and ended when the child stops. The cgroup carries no
//! controller, so a child is accounted and scheduled where PRISM is.
//!
//! Root makes a cgroup anywhere, and a user inside a scope of their own, as
//! a desktop terminal's is. A PRISM without root that is started anywhere
//! else, an SSH or console login's session scope or a cron job, takes a
//! scope from its user's systemd and runs again inside it, so the container
//! stands wherever PRISM is started.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

use crate::child::{self, Patience};
use crate::guard::Stage;
use crate::log;
use crate::paths;
use crate::sys;
use crate::user::{self, User};

/// Where the kernel's one cgroup tree is mounted.
const MOUNT: &str = "/sys/fs/cgroup";
/// How long a kill gets to empty a cgroup.
const KILL_BOUND: Duration = Duration::from_secs(5);
/// How long an emptied cgroup gets to let go of its last process.
const GONE_BOUND: Duration = Duration::from_secs(2);
/// How often a release moves out what a cgroup holds before it gives up on
/// one that keeps starting processes.
const RELEASE_TRIES: usize = 50;
/// How many processes a line names before it counts the rest.
const NAMED: usize = 8;
/// What the cgroup of a watcher under root is named, ahead of its run's pid.
const WATCH: &str = "prism-watch-";
/// What the scope a PRISM without root takes is named, ahead of its pid and
/// its start.
const SCOPE: &str = "prism-";

/// The cgroup PRISM runs in, read once.
fn own() -> io::Result<&'static Path> {
    static OWN: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    OWN.get_or_init(|| find_own().map_err(|e| e.to_string()))
        .as_deref()
        .map_err(|e| io::Error::new(io::ErrorKind::Unsupported, e.clone()))
}

fn find_own() -> io::Result<PathBuf> {
    let text = fs::read_to_string("/proc/self/cgroup")?;
    let Some(path) = text.lines().find_map(|line| line.strip_prefix("0::")) else {
        return Err(io::Error::other("the kernel runs no unified cgroup tree"));
    };
    let dir = Path::new(MOUNT).join(path.trim_start_matches('/'));
    if !dir.join("cgroup.procs").is_file() {
        return Err(io::Error::other(format!("{} is no cgroup of the tree at {MOUNT}", dir.display())));
    }
    Ok(dir)
}

/// Stand PRISM where it can make its children's cgroups, before it starts
/// anything. Root can anywhere, and a user inside a cgroup of their own. A
/// user anywhere else has PRISM run again, from the start, in a scope their
/// systemd makes: This call does not return then. An error is a PRISM that
/// cannot be contained. Whatever else is wrong with the tree, the first
/// child's start says.
pub(crate) fn stand() -> io::Result<()> {
    if user::is_root() {
        return Ok(());
    }
    let Ok(own) = own() else {
        return Ok(());
    };
    // No child's cgroup takes the number 0.
    let probe = own.join(format!("prism-{}-0", std::process::id()));
    match fs::create_dir(&probe) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(take_scope(own)),
        made => {
            if made.is_ok() {
                let _ = fs::remove_dir(&probe);
            }
            Ok(())
        }
    }
}

/// Become systemd-run, which asks the user's systemd for a scope, moves this
/// process into it and becomes PRISM again there, under the same pid, with
/// the command line and the environment this one was given. Returns only
/// why that could not be.
fn take_scope(own: &Path) -> io::Error {
    let refused = |why: String| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is not PRISM's to make a cgroup in, and {why}: Run it as root, or from a scope of the user's own, as a desktop terminal is",
                own.display()
            ),
        )
    };
    let pid = std::process::id();
    // The name holds across the exec, so a PRISM already inside the scope it
    // would ask for asks for no second one.
    let unit = format!("{SCOPE}{pid}-{}.scope", child::start_time(pid).unwrap_or(0));
    if own.file_name().is_some_and(|name| name == unit.as_str()) {
        return refused("it is the scope systemd made for it".to_string());
    }
    let run = paths::user_run(user::euid());
    let manager = run.join("systemd/private");
    if !manager.exists() {
        return refused(format!("its user has no systemd to ask for a scope ({} is not there)", manager.display()));
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return refused(format!("it cannot name its own binary to run again in a scope: {e}")),
    };
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = Command::new("systemd-run");
    cmd.args(["--user", "--scope", "--quiet", "--collect"]).arg(format!("--unit={unit}"));
    // systemd-run expands $NAME in the command's words unless told not to,
    // by an option systemd takes from 254 on. An older one expands nothing
    // in a scope's command, so the option goes only with a word that holds
    // a $.
    if std::iter::once(exe.as_os_str()).chain(args.iter().map(OsString::as_os_str)).any(|word| word.as_bytes().contains(&b'$')) {
        cmd.arg("--expand-environment=no");
    }
    // systemd-run finds the user's systemd under the runtime directory
    // alone, and PRISM keeps the one it was given.
    if let Some(given) = std::env::var_os("XDG_RUNTIME_DIR").filter(|given| given.as_os_str() != run.as_os_str()) {
        let mut keep = OsString::from("--setenv=XDG_RUNTIME_DIR=");
        keep.push(given);
        cmd.arg(keep);
    }
    cmd.env("XDG_RUNTIME_DIR", &run).arg("--").arg(exe).args(args);
    log::info(format!("{} is not PRISM's to make a cgroup in: Taking a scope of its own, {unit}", own.display()));
    let err = cmd.exec();
    refused(format!("systemd-run did not run to ask for a scope: {err}"))
}

/// The cgroups this PRISM has made for its children and not yet removed, and
/// the CPU time of those it has: What `Spent` reads as PRISM's own.
struct Made {
    live: Vec<PathBuf>,
    ended: Duration,
}

static MADE: Mutex<Made> = Mutex::new(Made { live: Vec::new(), ended: Duration::ZERO });

fn made() -> MutexGuard<'static, Made> {
    MADE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The CPU time the kernel has charged the cgroup at `dir`, everything that
/// ever ran in it or in a cgroup made inside it.
fn cpu_of(dir: &Path) -> Option<Duration> {
    let stat = fs::read_to_string(dir.join("cpu.stat")).ok()?;
    let usec = stat.lines().find_map(|line| line.strip_prefix("usage_usec "))?;
    Some(Duration::from_micros(usec.trim().parse().ok()?))
}

/// The CPU time taken on the box up to one moment: By every process that
/// stands in a cgroup, and by PRISM's own, itself and each child it has
/// started with whatever that child went on to start, the ended among them.
/// Two of them give what everything else took between. The kernel's own
/// threads stand in the tree's root, in no cgroup of it, and are in neither.
#[derive(Clone, Copy, Debug)]
pub struct Spent {
    at: Instant,
    all: Duration,
    own: Duration,
}

/// What was taken between two moments: The wall time, the CPU time of
/// PRISM's own and the CPU time of everything else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Between {
    pub wall: Duration,
    pub own: Duration,
    pub others: Duration,
}

impl Spent {
    /// Read now: An error where the cgroup tree gives no CPU time, or keeps
    /// none apart for what stands where PRISM does.
    pub fn now() -> io::Result<Spent> {
        // In the tree's root PRISM's time is no cgroup's, nor is that of any
        // other process there, and a child's leaves the tree with its cgroup.
        if own()? == Path::new(MOUNT) {
            return Err(io::Error::other("PRISM stands in the cgroup tree's root, which keeps no process's CPU time apart"));
        }
        let mut all = None;
        for entry in fs::read_dir(MOUNT)?.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && let Some(used) = cpu_of(&entry.path())
            {
                all = Some(all.unwrap_or(Duration::ZERO) + used);
            }
        }
        let Some(all) = all else {
            return Err(io::Error::other(format!("no cgroup under {MOUNT} gives its CPU time")));
        };
        let children = {
            let made = made();
            made.ended + made.live.iter().filter_map(|dir| cpu_of(dir)).sum::<Duration>()
        };
        let Some(itself) = sys::own_cpu() else {
            return Err(io::Error::other("/proc/self/stat gives no CPU time for PRISM itself"));
        };
        Ok(Spent { at: Instant::now(), all, own: children + itself })
    }

    /// What was taken from `self` to `later`.
    pub fn until(&self, later: &Spent) -> Between {
        let own = later.own.saturating_sub(self.own);
        Between {
            wall: later.at.saturating_duration_since(self.at),
            own,
            others: later.all.saturating_sub(self.all).saturating_sub(own),
        }
    }
}

impl Between {
    /// What everything else took, as a percent of one CPU.
    pub fn others_pct(&self) -> f64 {
        match self.wall.as_secs_f64() {
            wall if wall > 0.0 => 100.0 * self.others.as_secs_f64() / wall,
            _ => 0.0,
        }
    }
}

/// Every process on the box at one moment with the CPU time it has taken,
/// but for the kernel's own threads, which stand in no cgroup and are in no
/// `Spent`: Two of them give what each process that is none of PRISM's own
/// took between, which names what `Between` counts as the others'.
#[derive(Clone, Debug)]
pub struct Processes {
    at: Instant,
    /// PRISM's own among them: Itself, and what stands in a cgroup it made.
    own: BTreeSet<u32>,
    stats: BTreeMap<u32, sys::Stat>,
}

/// What one process outside PRISM took between two moments.
#[derive(Clone, Debug, PartialEq)]
pub struct Took {
    pub pid: u32,
    /// Its name, as the kernel had it at the later moment.
    pub name: String,
    pub cpu: Duration,
    /// Its CPU time as a percent of one CPU over the wall time between.
    pub pct: f64,
}

impl Processes {
    /// Read now. A process that ends under the read is in it or not.
    pub fn now() -> Processes {
        let at = Instant::now();
        let own = own_processes();
        let mut stats = BTreeMap::new();
        for process in fs::read_dir("/proc").into_iter().flatten().flatten() {
            if let Some(pid) = process.file_name().to_str().and_then(|name| name.parse::<u32>().ok())
                && let Some(stat) = sys::stat_of(pid)
                && !stat.kernel
            {
                stats.insert(pid, stat);
            }
        }
        Processes { at, own, stats }
    }

    /// What each process took from `self` to `later`, in the order of their
    /// PIDs: Those alive at `later` that took any and were PRISM's own at
    /// neither moment. One that began in between took all it has between them. One
    /// that ended in between is in no read after its end, so what it took
    /// is among the others' time and under no name here.
    pub fn until(&self, later: &Processes) -> Vec<Took> {
        let wall = later.at.saturating_duration_since(self.at).as_secs_f64();
        later
            .stats
            .iter()
            .filter(|(pid, _)| !self.own.contains(pid) && !later.own.contains(pid))
            .filter_map(|(pid, now)| {
                let before = self.stats.get(pid).filter(|was| was.started == now.started).map_or(Duration::ZERO, |was| was.cpu);
                let cpu = now.cpu.saturating_sub(before);
                let pct = if wall > 0.0 { 100.0 * cpu.as_secs_f64() / wall } else { 0.0 };
                (!cpu.is_zero()).then(|| Took { pid: *pid, name: now.name.clone(), cpu, pct })
            })
            .collect()
    }
}

/// The threads alive on the box now that PRISM did not start: Every thread
/// but PRISM's own and those of each child it has started and not yet
/// stopped. What PRISM starts after this is none of them, so one of these
/// that runs later ran beside PRISM's work and was no part of it.
pub fn threads_beside() -> BTreeSet<u32> {
    let numbered = |name: std::ffi::OsString| name.to_str()?.parse::<u32>().ok();
    // A child's thread born under the walk is its own in the read after it.
    let mut own = own_threads();
    let mut alive = BTreeSet::new();
    for process in fs::read_dir("/proc").into_iter().flatten().flatten() {
        if numbered(process.file_name()).is_some()
            && let Ok(tasks) = fs::read_dir(process.path().join("task"))
        {
            alive.extend(tasks.flatten().filter_map(|task| numbered(task.file_name())));
        }
    }
    own.extend(own_threads());
    alive.retain(|tid| !own.contains(tid));
    alive
}

/// The numbers the file `listed` holds in the cgroup of each child PRISM has
/// started and not yet stopped, with whatever cgroup that child made inside
/// its own: cgroup.threads lists a cgroup's threads, cgroup.procs its
/// processes.
fn in_made(listed: &str) -> BTreeSet<u32> {
    let mut ids = BTreeSet::new();
    let mut dirs: Vec<PathBuf> = made().live.clone();
    while let Some(dir) = dirs.pop() {
        if let Ok(text) = fs::read_to_string(dir.join(listed)) {
            ids.extend(text.lines().filter_map(|line| line.trim().parse::<u32>().ok()));
        }
        if let Ok(inside) = fs::read_dir(&dir) {
            dirs.extend(inside.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()));
        }
    }
    ids
}

/// The threads of PRISM's own alive now: Its own, and those in the cgroup of
/// each child it has started and not yet stopped, with whatever cgroup that
/// child made inside its own.
fn own_threads() -> BTreeSet<u32> {
    let mut tids = in_made("cgroup.threads");
    if let Ok(tasks) = fs::read_dir("/proc/self/task") {
        tids.extend(tasks.flatten().filter_map(|task| task.file_name().to_str()?.parse::<u32>().ok()));
    }
    tids
}

/// The processes of PRISM's own alive now: Itself, and those in the cgroup
/// of each child it has started and not yet stopped.
fn own_processes() -> BTreeSet<u32> {
    let mut pids = in_made("cgroup.procs");
    pids.insert(std::process::id());
    pids
}

/// A process a child left running outside its group, which its stop ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Left {
    pub pid: u32,
    /// Its name, as the kernel had it when it was ended.
    pub name: String,
}

/// One child's cgroup.
#[derive(Clone, Debug)]
pub(crate) struct Cgroup {
    dir: PathBuf,
    /// Set once it is ended or let go: A second end does and says nothing.
    closed: Arc<AtomicBool>,
    /// Whether its end waits, with no bound, for it to hold nothing: A
    /// sched_ext scheduler's does, since no CPU comes back while one is on
    /// its way out.
    waited_out: bool,
}

/// A stop under way, of a cgroup whose group no PRISM holds any more: What
/// was inside has its signal, and `finish` waits for it.
pub(crate) struct Stopping {
    cgroup: Cgroup,
    /// Whether anything was inside to wait for.
    held: bool,
    patience: Patience,
}

impl Stopping {
    /// The wait for what was signalled, SIGKILL once its patience is spent,
    /// and the cgroup removed.
    pub(crate) fn finish(mut self, label: &str) {
        if self.held && !self.cgroup.wait_empty(&mut self.patience) {
            self.cgroup.kill(label);
        }
        if self.cgroup.waited_out {
            self.cgroup.wait_gone(label);
        }
        self.cgroup.remove();
    }
}

impl Cgroup {
    /// The next cgroup's place inside PRISM's own. Nothing is made yet.
    pub(crate) fn plan() -> io::Result<Cgroup> {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let name = format!("prism-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        Ok(Cgroup::at(own()?.join(name)))
    }

    /// The cgroup at `dir`, as a journal names it.
    pub(crate) fn at(dir: impl Into<PathBuf>) -> Cgroup {
        Cgroup { dir: dir.into(), closed: Arc::new(AtomicBool::new(false)), waited_out: false }
    }

    /// The same cgroup, as a child of `stage` has it: A scheduler's end is
    /// waited out.
    pub(crate) fn of(mut self, stage: Stage) -> Cgroup {
        self.waited_out = stage == Stage::Scheduler;
        self
    }

    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }

    /// Make it, for a child that runs as `owner`: The cgroup and its
    /// cgroup.procs are that user's when PRISM is root, so a PRISM the child
    /// runs can make its own inside.
    pub(crate) fn make(&self, owner: Option<&User>) -> io::Result<()> {
        fs::create_dir(&self.dir).map_err(|e| match (e.kind(), self.dir.parent()) {
            (io::ErrorKind::PermissionDenied, Some(own)) => io::Error::new(
                e.kind(),
                format!(
                    "{} is not PRISM's to make a cgroup in: Run it as root, or from a scope of the user's own, as a desktop terminal is or systemd-run --user --scope makes",
                    own.display()
                ),
            ),
            _ => e,
        })?;
        let given = user::give(&self.dir, owner).and_then(|()| user::give(&self.dir.join("cgroup.procs"), owner));
        if let Err(e) = given {
            let _ = fs::remove_dir(&self.dir);
            return Err(e);
        }
        say_controllers(&self.dir);
        made().live.push(self.dir.clone());
        Ok(())
    }

    /// Remove a cgroup no child was started in.
    pub(crate) fn discard(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.remove();
        }
    }

    /// The cgroup itself, open: What the kernel is handed to start a child
    /// in.
    pub(crate) fn open(&self) -> io::Result<File> {
        File::open(&self.dir)
    }

    /// The CPU time of everything that ever ran in it.
    pub(crate) fn cpu(&self) -> Option<Duration> {
        cpu_of(&self.dir)
    }

    /// The processes inside, at any depth.
    pub(crate) fn members(&self) -> Vec<u32> {
        let mut pids = Vec::new();
        gather(&self.dir, &mut pids);
        pids
    }

    /// End what is still inside and remove the cgroup. The stop that came
    /// first has ended the child's group, so whatever is here left it: Each
    /// is named, and all are killed as one. What was ended comes back.
    pub(crate) fn end(&self, label: &str) -> Vec<Left> {
        if self.closed.swap(true, Ordering::SeqCst) {
            return Vec::new();
        }
        if !self.dir.is_dir() {
            log::warn(format!("{label}'s cgroup was gone before its stop: {}", self.dir.display()));
            return Vec::new();
        }
        let left = named(&self.members());
        if !left.is_empty() {
            log::warn(format!("{label} left running outside its group, ended now: {}", said(&left)));
            self.kill(label);
        }
        if self.waited_out {
            self.wait_gone(label);
        }
        self.remove();
        left
    }

    /// Begin the stop of a cgroup whose group no PRISM holds any more:
    /// `first` to each process inside, each named. The stop's `finish` waits
    /// for them within `patience`, which counts from here, so several
    /// cgroups begun one after another end together. None where the cgroup
    /// is gone or already ended.
    pub(crate) fn stop(&self, label: &str, first: i32, patience: Patience) -> Option<Stopping> {
        if self.closed.swap(true, Ordering::SeqCst) || !self.dir.is_dir() {
            return None;
        }
        let inside = named(&self.members());
        if !inside.is_empty() {
            log::warn(format!("{label} was left running: Ending {}", said(&inside)));
            for process in &inside {
                let _ = sys::signal_process(process.pid, first);
            }
        }
        Some(Stopping { cgroup: self.clone(), held: !inside.is_empty(), patience })
    }

    /// Let what is inside run on past PRISM: Each process is moved out to
    /// the cgroup PRISM runs in, and this one is removed.
    pub(crate) fn release(&self, label: &str) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        let moved = own().and_then(|own| OpenOptions::new().write(true).open(own.join("cgroup.procs"))).and_then(|mut out| {
            for _ in 0..RELEASE_TRIES {
                let inside = self.members();
                if inside.is_empty() {
                    return Ok(());
                }
                for pid in inside {
                    // One pid a write; one that ended first is no error.
                    let _ = out.write_all(pid.to_string().as_bytes());
                }
            }
            Err(io::Error::other("it holds processes that would not move"))
        });
        match moved {
            Ok(()) => self.remove(),
            Err(e) => log::warn(format!("{label} stays in its cgroup {}: {e}", self.dir.display())),
        }
    }

    /// SIGKILL to everything inside, as one write, then the wait for the
    /// cgroup to empty.
    fn kill(&self, label: &str) {
        if let Err(e) = fs::write(self.dir.join("cgroup.kill"), "1") {
            return log::warn(format!("{label}'s cgroup took no kill: {e}"));
        }
        if !self.wait_empty(&mut Patience::new(KILL_BOUND, None)) {
            log::warn(format!("{label}'s cgroup holds past SIGKILL: {}", said(&named(&self.members()))));
        }
    }

    /// Wait until no live process is inside, at any depth, or `patience` is
    /// spent: Whether none is. The kernel says when the cgroup empties, in
    /// its events file: A read of the file arms it, so a change that comes
    /// after the read is waiting when the wait begins, and none is missed.
    /// The kernel holds one file's changes to one in 10 ms, so the last
    /// process of a cgroup under 10 ms old can be waited on that long.
    fn wait_empty(&self, patience: &mut Patience) -> bool {
        let Ok(events) = File::open(self.dir.join("cgroup.events")) else {
            return true;
        };
        loop {
            if !populated(&events) {
                return true;
            }
            let Some(left) = patience.left() else {
                return false;
            };
            if sys::wait_on(&mut [sys::Watched::changed(events.as_fd())], Some(left)).is_err() {
                return false;
            }
        }
    }

    /// Wait, with no bound, until nothing is inside, and say so once the
    /// wait has outlasted a kill's. A process the kernel has ended is still
    /// inside until it has let go of what it held, a loaded scheduler among
    /// that, so an empty cgroup is a scheduler that is gone.
    fn wait_gone(&self, label: &str) {
        if self.wait_empty(&mut Patience::new(KILL_BOUND, None)) {
            return;
        }
        log::warn(format!("{label} is still on its way out of {}: Nothing comes back until it is gone", self.dir.display()));
        let Ok(events) = File::open(self.dir.join("cgroup.events")) else {
            return;
        };
        while populated(&events) {
            if sys::wait_on(&mut [sys::Watched::changed(events.as_fd())], None).is_err() {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        log::info(format!("{label} is gone"));
    }

    /// Remove it and every cgroup made inside it. A process the kernel has
    /// ended holds its cgroup until it is done switching out, so a busy
    /// cgroup is waited on until it says it is empty, and removed then.
    fn remove(&self) {
        let removed = match self.take_out() {
            Err(e) if e.kind() == io::ErrorKind::ResourceBusy => {
                self.wait_empty(&mut Patience::new(GONE_BOUND, None));
                self.take_out()
            }
            removed => removed,
        };
        match removed {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                log::warn(format!("the cgroup {} stays: {e}", self.dir.display()));
            }
            _ => {}
        }
    }

    /// rmdir, with the cgroups made inside it. One this PRISM made for a
    /// child has its CPU time read first and kept once it is gone, under the
    /// one lock `Spent` reads under: What ran in it stays PRISM's own, and is
    /// counted once.
    fn take_out(&self) -> io::Result<()> {
        let mut made = made();
        let at = made.live.iter().position(|dir| *dir == self.dir);
        let used = at.and_then(|_| cpu_of(&self.dir));
        let removed = remove_tree(&self.dir);
        if let Some(at) = at
            && !matches!(&removed, Err(e) if e.kind() != io::ErrorKind::NotFound)
        {
            made.live.swap_remove(at);
            made.ended += used.unwrap_or_default();
        }
        removed
    }
}

/// Make the cgroup the run `pid` keeps its watcher in under root, one of
/// PRISM's own at the top of the tree: A kill of the whole cgroup PRISM
/// runs in, a session ended or an out-of-memory daemon's, does not reach
/// it, so the watcher is left to put the box back. It comes with its
/// cgroup.procs open, through which a process moves itself in.
pub(crate) fn make_watch(pid: u32) -> io::Result<(Cgroup, File)> {
    let cgroup = Cgroup::at(Path::new(MOUNT).join(format!("{WATCH}{pid}")));
    match fs::create_dir(&cgroup.dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    match OpenOptions::new().write(true).open(cgroup.dir.join("cgroup.procs")) {
        Ok(procs) => Ok((cgroup, procs)),
        Err(e) => {
            let _ = fs::remove_dir(&cgroup.dir);
            Err(e)
        }
    }
}

/// The pid of the run whose watcher's cgroup `dir` is, at the top of the
/// tree.
fn watch_of(dir: &Path) -> Option<u32> {
    if dir.parent() != Some(Path::new(MOUNT)) {
        return None;
    }
    dir.file_name()?.to_str()?.strip_prefix(WATCH)?.parse().ok()
}

/// The last thing a watcher does: Where it stands in a cgroup of its own at
/// the top of the tree, it steps out to the tree's root and removes that
/// cgroup, so nothing of the run is left.
pub(crate) fn leave_watch() {
    let Ok(own) = find_own() else {
        return;
    };
    if watch_of(&own).is_some() && fs::write(Path::new(MOUNT).join("cgroup.procs"), "0").is_ok() {
        Cgroup::at(own).remove();
    }
}

/// Remove every watcher's cgroup at the top of the tree that holds nothing
/// and whose run is gone: What a watcher that was killed left. A run still
/// there has a watcher, or is starting one.
pub(crate) fn sweep_watch() {
    let Ok(entries) = fs::read_dir(MOUNT) else {
        return;
    };
    for dir in entries.flatten().map(|entry| entry.path()) {
        let Some(run) = watch_of(&dir) else {
            continue;
        };
        let run_gone = !Path::new("/proc").join(run.to_string()).exists();
        if run_gone && File::open(dir.join("cgroup.events")).is_ok_and(|events| !populated(&events)) {
            let _ = remove_tree(&dir);
        }
    }
}

/// Whether a live process is inside the cgroup whose events file is open as
/// `events`, at any depth: None is once the file no longer reads, the cgroup
/// gone.
fn populated(events: &File) -> bool {
    let mut text = [0u8; 256];
    events.read_at(&mut text, 0).is_ok_and(|n| text[..n].split(|&b| b == b'\n').any(|line| line == b"populated 1"))
}

/// Say once when the cgroup PRISM runs in hands its children a controller:
/// A child is then a group of its own to it, where PRISM means a child to
/// run where PRISM does.
fn say_controllers(dir: &Path) {
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        let held = fs::read_to_string(dir.join("cgroup.controllers")).unwrap_or_default();
        let held = held.trim();
        if !held.is_empty() {
            log::warn(format!("the cgroup PRISM runs in hands its children its controllers ({held}): Each child is a group of its own to them"));
        }
    });
}

fn gather(dir: &Path, pids: &mut Vec<u32>) {
    if let Ok(text) = fs::read_to_string(dir.join("cgroup.procs")) {
        pids.extend(text.lines().filter_map(|l| l.trim().parse::<u32>().ok()));
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            gather(&entry.path(), pids);
        }
    }
}

/// rmdir, with the cgroups made inside it first when it holds any.
fn remove_tree(dir: &Path) -> io::Result<()> {
    match fs::remove_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::ResourceBusy => {}
        done => return done,
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_tree(&entry.path())?;
        }
    }
    fs::remove_dir(dir)
}

/// Each of `pids` with its name, `?` for one that ended before it was read.
fn named(pids: &[u32]) -> Vec<Left> {
    pids.iter()
        .map(|&pid| {
            let name = fs::read_to_string(format!("/proc/{pid}/comm")).map_or_else(|_| "?".to_string(), |c| c.trim_end().to_string());
            Left { pid, name }
        })
        .collect()
}

/// Each process as `name (pid N)`, the first NAMED of them.
fn said(processes: &[Left]) -> String {
    let mut said: Vec<String> = processes.iter().take(NAMED).map(|p| format!("{} (pid {})", p.name, p.pid)).collect();
    if processes.len() > NAMED {
        said.push(format!("{} more", processes.len() - NAMED));
    }
    said.join(", ")
}
