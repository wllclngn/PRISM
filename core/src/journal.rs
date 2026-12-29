//! The journal and its watcher: What puts the box back when PRISM itself is
//! killed. An undo the exit guard holds that a dead PRISM would leave undone
//! is written here before its change is made, and marked done once it is
//! undone. A watcher process, started with the guard in a session of its
//! own, waits on the journal's lock, which PRISM holds for as long as it
//! lives. When the lock comes free with the journal still there, PRISM ended
//! without its cleanup, by SIGKILL or a crash, and the watcher does what is
//! still open in the guard's order. Under root, where a run changes the
//! host's settings, the watcher stands in a cgroup of its own at the top of
//! the tree, so a kill of the whole cgroup PRISM runs in leaves it to put
//! the box back. A journal whose run and watcher are both gone is done by
//! the next run to start.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cgroup::{self, Cgroup, Stopping};
use crate::changes;
use crate::child::{self, Output, Patience, Spawn};
use crate::guard::{ORDER, Stage};
use crate::log;
use crate::sys;
use crate::user;

/// Set for the watcher alone, to the journal it stands watch over.
pub(crate) const WATCH_ENV: &str = "PRISM_WATCH";
/// How long the watcher gets to end once PRISM's exit lets the journal go.
const WATCHER_BOUND: Duration = Duration::from_secs(2);
/// How long a run that takes the box waits on the cleanup after one that
/// died.
const SETTLE_BOUND: Duration = Duration::from_secs(120);

/// What undoes a change once the PRISM that made it is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Replay {
    /// End what is inside a child's cgroup: `signal` to each process and
    /// SIGKILL past `bound`, which holds while the file at `growing` grows.
    Kill { cgroup: PathBuf, signal: i32, bound: Duration, growing: Option<PathBuf> },
    /// Write `value` to the file at `path`.
    Write { path: PathBuf, value: String },
    /// Run a command, given `bound` to end.
    Run { argv: Vec<OsString>, bound: Duration },
    /// Wait for the file at `path` to read `value`, given `bound`: For what
    /// a command before it starts and does not wait for.
    Await { path: PathBuf, value: String, bound: Duration },
    /// Remove the file at `path`, or the directory there with all it holds:
    /// One that is gone is done.
    Remove { path: PathBuf },
}

struct Journal {
    file: File,
    path: PathBuf,
    next: u64,
    /// The watcher, and a descriptor on it that reads ready at its end.
    watcher: Option<(std::process::Child, OwnedFd)>,
    /// The cgroup of its own the watcher of a run under root stands in.
    apart: Option<Cgroup>,
}

static JOURNAL: Mutex<Option<Journal>> = Mutex::new(None);

fn journal() -> MutexGuard<'static, Option<Journal>> {
    JOURNAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// One undo's record in the journal: Dropping it marks the undo done.
#[derive(Debug)]
pub(crate) struct Entry {
    id: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if self.id == 0 {
            return;
        }
        if let Some(journal) = journal().as_mut() {
            let _ = journal.file.write_all(format!("done {}\n", self.id).as_bytes());
        }
    }
}

/// One word of a journal line: A byte that would end the word or the line is
/// written %XX, and an empty word as a lone %.
pub(crate) fn word(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b' ');
    if bytes.is_empty() {
        out.push(b'%');
    }
    for &b in bytes {
        if b <= b' ' || b == b'%' || b == 0x7f {
            out.extend_from_slice(format!("%{b:02X}").as_bytes());
        } else {
            out.push(b);
        }
    }
}

pub(crate) fn unword(word: &[u8]) -> Option<Vec<u8>> {
    if word == b"%" {
        return Some(Vec::new());
    }
    let mut out = Vec::with_capacity(word.len());
    let mut bytes = word.iter();
    while let Some(&b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = [*bytes.next()?, *bytes.next()?];
        out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
    }
    Some(out)
}

fn number(word: &[u8]) -> Option<u64> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

fn path_of(word: &[u8]) -> Option<PathBuf> {
    unword(word).map(|bytes| PathBuf::from(OsString::from_vec(bytes)))
}

/// Record `replay` as what undoes a change about to be made, before it is
/// made. With no journal open, or nothing to replay, the record is empty.
pub(crate) fn open(stage: Stage, label: &str, replay: &[Replay]) -> io::Result<Entry> {
    if replay.is_empty() {
        return Ok(Entry { id: 0 });
    }
    let mut held = journal();
    let Some(journal) = held.as_mut() else {
        return Ok(Entry { id: 0 });
    };
    let id = journal.next;
    journal.next += 1;
    let mut text = Vec::new();
    for action in replay {
        text.extend_from_slice(format!("hold {id} {}", stage.name()).as_bytes());
        word(&mut text, label.as_bytes());
        match action {
            Replay::Kill { cgroup, signal, bound, growing } => {
                text.extend_from_slice(format!(" kill {signal} {}", bound.as_millis()).as_bytes());
                word(&mut text, cgroup.as_os_str().as_bytes());
                if let Some(path) = growing {
                    word(&mut text, path.as_os_str().as_bytes());
                }
            }
            Replay::Write { path, value } => {
                text.extend_from_slice(b" write");
                word(&mut text, path.as_os_str().as_bytes());
                word(&mut text, value.as_bytes());
            }
            Replay::Run { argv, bound } => {
                text.extend_from_slice(format!(" run {}", bound.as_millis()).as_bytes());
                for arg in argv {
                    word(&mut text, arg.as_bytes());
                }
            }
            Replay::Await { path, value, bound } => {
                text.extend_from_slice(format!(" await {}", bound.as_millis()).as_bytes());
                word(&mut text, path.as_os_str().as_bytes());
                word(&mut text, value.as_bytes());
            }
            Replay::Remove { path } => {
                text.extend_from_slice(b" remove");
                word(&mut text, path.as_os_str().as_bytes());
            }
        }
        text.push(b'\n');
    }
    journal
        .file
        .write_all(&text)
        .map_err(|e| io::Error::new(e.kind(), format!("PRISM's journal took no record of {label}: {e}")))?;
    Ok(Entry { id })
}

/// Record where the run's log is, so what cleans up after it says so there.
pub(crate) fn note_log(path: &Path) {
    if let Some(journal) = journal().as_mut() {
        let mut text = b"log".to_vec();
        word(&mut text, path.as_os_str().as_bytes());
        text.push(b'\n');
        let _ = journal.file.write_all(&text);
    }
}

/// Note in the run's journal that it has the box from now on, which is how
/// another run says since when.
pub(crate) fn note_box() {
    if let Some(journal) = journal().as_mut() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let _ = journal.file.write_all(format!("box {now}\n").as_bytes());
    }
}

/// Since when the run `pid` that started at `start` has the box, as its
/// journal says: None for one that is no PRISM, or another user's.
pub(crate) fn box_since(pid: u32, start: u64) -> Option<SystemTime> {
    let text = fs::read(user::runtime().join("runs").join(format!("{pid}-{start}.journal"))).ok()?;
    read(&text).since.map(|secs| UNIX_EPOCH + Duration::from_secs(secs))
}

/// An undo a journal still holds open.
struct Open {
    stage: Stage,
    label: String,
    actions: Vec<Replay>,
}

/// What a journal holds.
struct Held {
    /// The run that wrote it: Its pid and when it started.
    run: Option<(u32, u64)>,
    log: Option<PathBuf>,
    /// The second it last took the box in.
    since: Option<u64>,
    /// The undos still open, in the order an exit runs them.
    open: Vec<Open>,
}

fn action(kind: &[u8], rest: &[&[u8]]) -> Option<Replay> {
    Some(match (kind, rest) {
        (b"kill", [signal, bound, cgroup, growing @ ..]) => Replay::Kill {
            cgroup: path_of(cgroup)?,
            signal: i32::try_from(number(signal)?).ok()?,
            bound: Duration::from_millis(number(bound)?),
            growing: growing.first().and_then(|g| path_of(g)),
        },
        (b"write", [path, value]) => Replay::Write { path: path_of(path)?, value: String::from_utf8(unword(value)?).ok()? },
        (b"run", [bound, argv @ ..]) if !argv.is_empty() => Replay::Run {
            argv: argv.iter().map(|a| unword(a).map(OsString::from_vec)).collect::<Option<_>>()?,
            bound: Duration::from_millis(number(bound)?),
        },
        (b"await", [bound, path, value]) => Replay::Await {
            path: path_of(path)?,
            value: String::from_utf8(unword(value)?).ok()?,
            bound: Duration::from_millis(number(bound)?),
        },
        (b"remove", [path]) => Replay::Remove { path: path_of(path)? },
        _ => return None,
    })
}

/// Read a journal. A last line cut short by the run's death is left out, as
/// is any line that does not read.
fn read(text: &[u8]) -> Held {
    let (mut run, mut log, mut since) = (None, None, None);
    let mut held: BTreeMap<u64, Open> = BTreeMap::new();
    let whole = text.iter().rposition(|&b| b == b'\n').map_or(&[][..], |end| &text[..end]);
    for line in whole.split(|&b| b == b'\n') {
        let words: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
        match words.as_slice() {
            [b"run", pid, start] => {
                run = number(pid).and_then(|p| u32::try_from(p).ok()).zip(number(start));
            }
            [b"log", path] => log = path_of(path),
            [b"box", at] => since = number(at),
            [b"done", id] => {
                if let Some(id) = number(id) {
                    held.remove(&id);
                }
            }
            [b"hold", id, stage, label, kind, rest @ ..] => {
                let stage = std::str::from_utf8(stage).ok().and_then(Stage::parse);
                let label = unword(label).map(|l| String::from_utf8_lossy(&l).into_owned());
                if let (Some(id), Some(stage), Some(label), Some(action)) = (number(id), stage, label, action(kind, rest)) {
                    held.entry(id).or_insert_with(|| Open { stage, label, actions: Vec::new() }).actions.push(action);
                }
            }
            _ => {}
        }
    }
    let mut left: Vec<Open> = held.into_values().rev().collect();
    let mut open = Vec::new();
    for stage in ORDER {
        let (now, later): (Vec<Open>, Vec<Open>) = left.into_iter().partition(|o| o.stage == stage);
        open.extend(now);
        left = later;
    }
    Held { run, log, since, open }
}

fn shown(argv: &[OsString]) -> String {
    argv.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
}

/// Run one command of a replay, given `bound` to end.
fn run(label: &str, argv: &[OsString], bound: Duration) {
    let line = shown(argv);
    let mut child = match Spawn::new(argv).stdout(Output::Null).stderr(Output::Null).start() {
        Ok(child) => child,
        Err(e) => return log::warn(format!("{label}: {line} did not run: {e}")),
    };
    let ended = if child.ended_within(bound) { child.wait().ok() } else { Some(child.stop()) };
    match ended {
        Some(ended) if ended.code == Some(0) => log::info(format!("{label}: {line}: done")),
        Some(ended) => log::warn(format!("{label}: {line} {ended}")),
        None => log::warn(format!("{label}: {line} was not waited for")),
    }
}

/// Tell what each child of `open` left in its cgroup to end, ahead of the
/// wait for any of it.
fn begin(open: &Open) -> Vec<Option<Stopping>> {
    open.actions
        .iter()
        .map(|action| match action {
            Replay::Kill { cgroup, signal, bound, growing } => {
                Cgroup::at(cgroup).of(open.stage).stop(&open.label, *signal, Patience::new(*bound, growing.clone()))
            }
            _ => None,
        })
        .collect()
}

fn redo(open: &Open, begun: Vec<Option<Stopping>>) {
    for (action, begun) in open.actions.iter().zip(begun) {
        match action {
            Replay::Kill { .. } => {
                if let Some(stop) = begun {
                    stop.finish(&open.label);
                }
            }
            Replay::Write { path, value } => {
                if fs::read_to_string(path).is_ok_and(|now| now.trim() == value.trim()) {
                    continue;
                }
                match fs::write(path, value) {
                    Ok(()) => log::info(format!("{}: {} is {value} again", open.label, path.display())),
                    Err(e) => log::warn(format!("{}: {} did not take {value}: {e}", open.label, path.display())),
                }
            }
            Replay::Run { argv, bound } => run(&open.label, argv, *bound),
            Replay::Await { path, value, bound } => {
                let start = Instant::now();
                if changes::wait(path, *bound, |now| now == Some(value.as_str())) {
                    log::info(format!("{}: {} reads {value} {:.1} s on", open.label, path.display(), start.elapsed().as_secs_f64()));
                } else {
                    log::warn(format!("{}: {} does not read {value} {:.1} s on", open.label, path.display(), bound.as_secs_f64()));
                }
            }
            Replay::Remove { path } => match removed(path) {
                Ok(()) => log::info(format!("{}: {} is removed", open.label, path.display())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => log::warn(format!("{}: {} was not removed: {e}", open.label, path.display())),
            },
        }
    }
}

/// Remove the file at `path`, or the directory there with all it holds.
fn removed(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path)?.is_dir() {
        true => fs::remove_dir_all(path),
        false => fs::remove_file(path),
    }
}

/// Do what the journal at `path` still holds open, then remove it. `file`
/// is the journal, and holds its lock.
fn recover(path: &Path, file: &mut File) {
    let mut text = Vec::new();
    if let Err(e) = file.read_to_end(&mut text) {
        return log::warn(format!("the journal {} did not read: {e}", path.display()));
    }
    let held = read(&text);
    if !held.open.is_empty() {
        let who = held.run.map_or_else(|| "a PRISM run".to_string(), |(pid, _)| format!("PRISM {pid}"));
        let redo_all = || {
            log::warn(format!("{who} ended without its cleanup: Cleaning up after it"));
            // As an exit does it: What every child of a stage left is told
            // to end before any of it is waited for, so they end together.
            for stage in ORDER {
                let of_stage: Vec<&Open> = held.open.iter().filter(|open| open.stage == stage).collect();
                let begun: Vec<_> = of_stage.iter().map(|open| begin(open)).collect();
                of_stage.into_iter().zip(begun).for_each(|(open, begun)| redo(open, begun));
            }
            log::info(format!("{who} is cleaned up after"));
        };
        match &held.log {
            Some(path) => log::into(path, redo_all),
            None => redo_all(),
        }
    }
    let _ = fs::remove_file(path);
}

/// Whether `path` still names the file open as `file`.
fn same_file(path: &Path, file: &File) -> bool {
    match (fs::metadata(path), file.metadata()) {
        (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
        _ => false,
    }
}

fn journals(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries.flatten().map(|e| e.path()).filter(|p| p.extension() == Some(OsStr::new("journal"))).collect()
}

/// The run the journal at `path` is named for, its pid and its start: None
/// for a name PRISM gave no journal.
fn run_named(path: &Path) -> Option<(u32, u64)> {
    let (pid, start) = path.file_stem()?.to_str()?.split_once('-')?;
    Some((pid.parse().ok()?, start.parse().ok()?))
}

/// Do every journal in `dir` whose run and watcher are both gone: One whose
/// run no longer runs and whose lock is free. A run still there holds its
/// journal's lock or is about to take it, between making the file and
/// locking it, and its journal is left alone.
fn recover_stale(dir: &Path) {
    for path in journals(dir) {
        if run_named(&path).is_some_and(|(pid, start)| runs(pid, start)) {
            continue;
        }
        let Ok(mut file) = File::open(&path) else {
            continue;
        };
        if !file.metadata().is_ok_and(|m| m.is_file() && m.uid() == user::euid()) {
            continue;
        }
        if file.try_lock().is_ok() && same_file(&path, &file) {
            recover(&path, &mut file);
        }
    }
}

/// Where the journals of the user PRISM acts as are kept: A directory that
/// user alone can write, in PRISM's own. Where PRISM's own lies in a folder
/// anyone may make names in, as it does in a session that names no runtime
/// directory, it is taken as any folder of PRISM's there is.
fn dir() -> io::Result<PathBuf> {
    let base = user::runtime();
    user::make_dirs(&base, None)?;
    let dir = base.join("runs");
    match DirBuilder::new().mode(0o700).create(&dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != user::euid() || meta.mode() & 0o022 != 0 {
        return Err(io::Error::other(format!("{} is not PRISM's alone to keep a journal in", dir.display())));
    }
    Ok(dir)
}

/// Open this run's journal and start its watcher, after doing any journal a
/// dead run left. The watcher is this binary started again with its own
/// arguments and WATCH_ENV set, so the program must call `stand_watch`
/// before anything else.
pub(crate) fn start() -> io::Result<()> {
    if std::env::var_os(WATCH_ENV).is_some() {
        return Err(io::Error::other("this process was started as a watcher and never stood watch"));
    }
    let dir = dir()?;
    recover_stale(&dir);
    if user::is_root() {
        cgroup::sweep_watch();
    }
    let pid = std::process::id();
    let started = child::start_time(pid).unwrap_or(0);
    let path = dir.join(format!("{pid}-{started}.journal"));
    let mut file = OpenOptions::new().append(true).create_new(true).mode(0o600).open(&path)?;
    // A run without root changes no setting of the host's, and its watcher
    // stays where PRISM is.
    let apart = if user::is_root() {
        cgroup::make_watch(pid)
            .inspect_err(|e| {
                log::warn(format!(
                    "PRISM's watcher stays in the cgroup PRISM runs in, where a kill of the whole of it takes the watcher too: {e}"
                ));
            })
            .ok()
    } else {
        None
    };
    let begun = file
        .try_lock()
        .map_err(|e| io::Error::other(format!("{} did not lock: {e}", path.display())))
        .and_then(|()| file.write_all(format!("run {pid} {started}\n").as_bytes()))
        .and_then(|()| {
            let mut cmd = Command::new(child::OWN);
            cmd.arg0("prismwatch").args(std::env::args_os().skip(1)).env(WATCH_ENV, &path).stdin(Stdio::null());
            sys::own_session(&mut cmd);
            if let Some((_, procs)) = &apart {
                sys::born_in(&mut cmd, procs.as_fd());
            }
            let watcher = cmd.spawn()?;
            let seen = sys::process(watcher.id())?;
            Ok((watcher, seen))
        });
    let apart = apart.map(|(cgroup, _)| cgroup);
    let watcher = match begun {
        Ok(watcher) => watcher,
        Err(e) => {
            let _ = fs::remove_file(&path);
            if let Some(cgroup) = &apart {
                cgroup.discard();
            }
            return Err(e);
        }
    };
    *journal() = Some(Journal { file, path, next: 1, watcher: Some(watcher), apart });
    if let Some(log) = log::path() {
        note_log(&log);
    }
    Ok(())
}

/// Close the journal at the end of a cleanup that ran: Removed, its lock let
/// go, and the watcher, which finds nothing to do, waited for.
pub(crate) fn finish() {
    let Some(Journal { file, path, watcher, apart, .. }) = journal().take() else {
        return;
    };
    let _ = fs::remove_file(&path);
    drop(file);
    if let Some((mut watcher, seen)) = watcher {
        // The watcher takes the lock just let go, finds no journal and ends.
        let _ = sys::wait_on(&mut [sys::Watched::readable(seen.as_fd())], Some(WATCHER_BOUND));
        if matches!(watcher.try_wait(), Ok(None)) {
            log::warn(format!("PRISM's watcher (pid {}) did not end with it", watcher.id()));
        }
    }
    // The watcher removes its own cgroup as it ends: This is for one that
    // ended some other way.
    if let Some(cgroup) = apart {
        cgroup.discard();
    }
}

/// Whether process `pid`, started at `start`, still runs: A zombie does not.
pub(crate) fn runs(pid: u32, start: u64) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some((_, rest)) = stat.rsplit_once(')') else {
        return false;
    };
    let mut fields = rest.split_whitespace();
    fields.next().is_some_and(|state| state != "Z" && state != "X") && fields.nth(18).and_then(|s| s.parse().ok()) == Some(start)
}

/// The journal at `path`, open, where the run that wrote it has died:
/// Whatever cleans up after that run holds its lock.
fn orphaned(path: &Path) -> Option<File> {
    let mut file = File::open(path).ok()?;
    let mut text = Vec::new();
    file.read_to_end(&mut text).ok()?;
    read(&text).run.is_some_and(|(pid, at)| !runs(pid, at)).then_some(file)
}

/// Wait up to `bound` for every lock of `held` to come free: Whether they
/// did. Each is the journal of a run that died, locked by what cleans up
/// after it for as long as that takes or as long as it lives. The wait is
/// for the locks themselves, taken on a thread of its own, so it ends as
/// the last comes free and asks after nothing meanwhile.
fn freed(held: Vec<File>, bound: Duration) -> bool {
    let (done, waiting) = mpsc::channel();
    let waiter = thread::Builder::new().spawn(move || {
        for file in held {
            while file.lock().is_err_and(|e| e.kind() == io::ErrorKind::Interrupted) {}
        }
        let _ = done.send(());
    });
    waiter.is_ok() && waiting.recv_timeout(bound).is_ok()
}

/// Wait out the cleanup after any run that died, doing it here where no
/// watcher is left to: A run that takes the box starts on the box as that
/// run found it.
pub fn settle() {
    let Ok(dir) = dir() else {
        return;
    };
    let start = Instant::now();
    let mut said = false;
    loop {
        recover_stale(&dir);
        let held: Vec<File> = journals(&dir).iter().filter_map(|path| orphaned(path)).collect();
        if held.is_empty() {
            return;
        }
        if !said {
            said = true;
            log::info("a run that died is still being cleaned up after; waiting for that to finish");
        }
        let left = SETTLE_BOUND.saturating_sub(start.elapsed());
        if left.is_zero() || !freed(held, left) {
            return log::warn(format!("a run that died is not cleaned up after {}s on", SETTLE_BOUND.as_secs()));
        }
    }
}

/// The journal at `path`, open, where it is one a PRISM of this user wrote:
/// A file of the user's own in the folder PRISM keeps its journals in, and
/// no link to one. The environment names the watcher's journal, and what a
/// journal holds is done as it is read, so a file from anywhere else is
/// none.
fn own(path: &Path) -> Option<File> {
    if path.parent() != dir().ok().as_deref() {
        return None;
    }
    let file = OpenOptions::new().read(true).custom_flags(sys::O_NOFOLLOW | sys::O_NONBLOCK).open(path).ok()?;
    file.metadata().is_ok_and(|m| m.is_file() && m.uid() == user::euid()).then_some(file)
}

/// Stand watch, when this process was started as a watcher: It waits for the
/// journal's lock, does what the journal still holds open and exits, and
/// never returns. Any other process returns at once. Every program that
/// installs the exit guard calls this first.
pub fn stand_watch() {
    let Some(path) = std::env::var_os(WATCH_ENV).map(PathBuf::from) else {
        return;
    };
    let _ = fs::write("/proc/self/comm", "prismwatch");
    let mut code = 0;
    if let Some(mut file) = own(&path) {
        let locked = loop {
            match file.lock() {
                Ok(()) => break true,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break false,
            }
        };
        if !locked {
            code = 1;
        } else if same_file(&path, &file) {
            recover(&path, &mut file);
        }
    }
    cgroup::leave_watch();
    std::process::exit(code)
}
