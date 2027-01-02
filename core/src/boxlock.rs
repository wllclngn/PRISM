//! One heavy run at a time on the box: A lock file held with flock(2) for the
//! life of the process that takes it, and released however that process
//! ends. The file is opened read-only and created as the invoking user, so a
//! run without root takes the same lock later. A run that died lets the lock
//! go while its watcher still puts the box back, so the run that takes the
//! lock next waits that cleanup out first.
//!
//! The lock is taken once in a run, however the run is nested: A run whose
//! own process, or one it descends from, holds the lock goes under that
//! hold. Who holds is read from the kernel, as each of those processes'
//! open descriptors on the lock's file, since the kernel's table of locks
//! names the process that took a lock and not one that holds it now: Under
//! `flock 9` in a shell the taker has exited, and the shell holds on. The
//! table is the second read, for a process whose descriptors are another
//! user's to see. Nothing is passed down and nothing trusted, so the rule
//! holds across sudo, which drops the environment.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::child;
use crate::journal;
use crate::line::{self, Own, Stands};
use crate::log;
use crate::sys::{self, Opens};
use crate::user::{self, User};

/// How much of a holder's command a line names.
const COMMAND: usize = 120;
/// How often a holder asks who waits on its lock, while another process has
/// the lock's file open.
const ASK: Duration = Duration::from_secs(1);
/// What a read of the kernel's table of locks has room for, which is more
/// than the page the kernel hands out at the most.
const ROOM: usize = 1 << 16;
/// How often a table of several pages is read for a file it does not name.
const TABLE_READS: usize = 5;

pub struct BoxLock {
    file: File,
    path: PathBuf,
    /// The run's place in the line it had to stand in for it.
    place: Option<Own>,
}

impl Drop for BoxLock {
    /// The line is told ahead of the lock's end, so whoever has it next reads
    /// that this run let it go.
    fn drop(&mut self) {
        if let Some(place) = &self.place {
            place.lets_go();
        }
    }
}

/// A process the kernel names on a lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u32,
    pub name: String,
}

impl Holder {
    /// Process `pid`, under the name the kernel has for it.
    pub fn of(pid: u32) -> Holder {
        Holder { pid, name: name_of(pid) }
    }

    /// The command it runs, as the kernel has it on one line, cut where it
    /// runs long: Empty once it has exited.
    pub fn command(&self) -> String {
        let words = fs::read(format!("/proc/{}/cmdline", self.pid)).unwrap_or_default();
        let line = String::from_utf8_lossy(&words).replace('\0', " ");
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        match line.char_indices().nth(COMMAND) {
            Some((cut, _)) => format!("{}...", &line[..cut]),
            None => line,
        }
    }

    /// When it started.
    pub fn started(&self) -> Option<SystemTime> {
        child::start_time(self.pid).and_then(sys::started_at)
    }

    /// Since when it has the box, where it is a PRISM of this user's: One
    /// that waited its turn started long before.
    pub fn since(&self) -> Option<SystemTime> {
        journal::box_since(self.pid, child::start_time(self.pid)?)
    }

    /// The holder as a line names it: Its name and pid, the command it runs
    /// and since when it has the box, or when it started where that is all
    /// there is to know, the day too where that is not today.
    pub fn said(&self) -> String {
        if self.name.is_empty() {
            return format!("a process that has exited (pid {}), its lock left with one that is not this user's to see", self.pid);
        }
        let mut said = format!("{} (pid {})", self.name, self.pid);
        let command = self.command();
        if !command.is_empty() {
            said.push_str(&format!(", {command}"));
        }
        let since = self.since().map(|at| ("with the box since", at));
        if let Some((what, at)) = since.or_else(|| Some(("started", self.started()?))) {
            let (t, now) = (sys::local_time(at), sys::local_time(SystemTime::now()));
            let day = match (t.year, t.month, t.day) == (now.year, now.month, now.day) {
                true => String::new(),
                false => format!("{:02}-{:02} ", t.month, t.day),
            };
            said.push_str(&format!(", {what} {day}{:02}:{:02}:{:02}", t.hour, t.minute, t.second));
        }
        said
    }
}

/// How a run stands to the box.
pub enum Hold {
    /// The lock is the run's own.
    Own(BoxLock),
    /// The run goes under the hold of a process it descends from.
    Under(Holder),
    /// What it was to go after did not pass, so it never has the box.
    Never(String),
}

impl Hold {
    /// The lock, where it is the run's own.
    pub fn own(self) -> Option<BoxLock> {
        match self {
            Hold::Own(lock) => Some(lock),
            Hold::Under(_) | Hold::Never(_) => None,
        }
    }
}

impl BoxLock {
    /// The lock if it is free now, None while another run holds it.
    pub fn try_take(path: &Path, owner: Option<&User>) -> io::Result<Option<BoxLock>> {
        let file = open(path, owner)?;
        match file.try_lock() {
            Ok(()) => {
                journal::note_box();
                journal::settle();
                Ok(Some(BoxLock { file, path: path.to_path_buf(), place: None }))
            }
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// The lock in this run's turn, a place in the line taken for it as the
    /// run asked. Where the holder is this process or one it descends from,
    /// the run goes under that hold and takes no place.
    pub fn take(path: &Path, owner: Option<&User>) -> io::Result<Hold> {
        match Self::nested(path, owner)? {
            Some(holder) => Ok(Hold::Under(holder)),
            None => Self::take_from(&Own::join(path, owner, &line::asked(), Vec::new())?, path, owner),
        }
    }

    /// The process that started this run and holds the lock, itself among
    /// them: The run goes under that hold, one line said.
    pub fn nested(path: &Path, owner: Option<&User>) -> io::Result<Option<Holder>> {
        let Some(holder) = above(&open(path, owner)?) else {
            return Ok(None);
        };
        log::info(match holder.pid == std::process::id() {
            true => format!("this run was started holding the box ({}): it goes under that hold", path.display()),
            false => format!("{} (pid {}) started this run and holds the box: the run goes under that hold", holder.name, holder.pid),
        });
        journal::settle();
        Ok(Some(holder))
    }

    /// The lock in the turn of `own`, this run's place, waiting with one line
    /// said for the run that holds it and those that go ahead.
    pub fn take_from(own: &Own, path: &Path, owner: Option<&User>) -> io::Result<Hold> {
        let file = open(path, owner)?;
        let mut waited = false;
        let never = own.turn(&file, |ahead| {
            waited = true;
            let who = holder(path).map_or_else(|| "another run".to_string(), |by| by.said());
            let ahead = if ahead == 0 { String::new() } else { format!(", with {ahead} ahead of this run in the line") };
            log::info(format!("the box ({}) is held by {who}: waiting for it to finish{ahead}", path.display()));
        })?;
        if let Some(name) = never {
            return Ok(Hold::Never(name));
        }
        journal::note_box();
        journal::settle();
        if waited {
            log::info("the box is free; starting");
        }
        Ok(Hold::Own(BoxLock { file, path: path.to_path_buf(), place: Some(own.clone()) }))
    }

    /// Another descriptor on the held lock. A process that keeps it holds the
    /// lock too, which is free again only once every descriptor on it is
    /// closed.
    pub fn share(&self) -> io::Result<OwnedFd> {
        Ok(self.file.try_clone()?.into())
    }

    /// The hold process `pid` has on the lock at `path`, taken beside it: A
    /// duplicate of that process's own descriptor on the lock, so the two
    /// are one hold, and the lock stays held when the process ends. None
    /// where the process holds no lock on the file through a descriptor of
    /// its own. The caller must be allowed to trace the process, as root is
    /// and as a process is over one it started.
    pub fn beside(path: &Path, pid: u32) -> io::Result<Option<BoxLock>> {
        let meta = match fs::metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let process = sys::process(pid)?;
        let Some(Some(fd)) = held_through(pid, meta.dev(), meta.ino()) else {
            return Ok(None);
        };
        let file = File::from(sys::descriptor_of(process.as_fd(), fd)?);
        // The number is read before the descriptor is taken, and the
        // process can have put another file on it since.
        let same = file.metadata().is_ok_and(|open| open.dev() == meta.dev() && open.ino() == meta.ino());
        Ok(same.then(|| BoxLock { file, path: path.to_path_buf(), place: None }))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The processes that wait for the lock now, as the kernel's table of
    /// locks lists them under its holder. The table says nothing when it
    /// changes, so this is asked: `waiting` says when.
    pub fn waiters(&self) -> Vec<u32> {
        let Ok(meta) = self.file.metadata() else {
            return Vec::new();
        };
        named(meta.dev(), meta.ino(), true)
    }

    /// Who waits on the lock, asked as the kernel tells of the lock's file.
    pub fn waiting(&self) -> Waiting<'_> {
        let opens = match Opens::of(self.file.as_fd()) {
            Ok(opens) => Some(opens),
            Err(e) => {
                log::warn(format!(
                    "the kernel's word of who opens {} could not be had, so who waits on it is asked every {} s: {e}",
                    self.path.display(),
                    ASK.as_secs()
                ));
                None
            }
        };
        Waiting { lock: self, opens, open: true, asked: None }
    }
}

/// Who waits on a lock, for its holder. The kernel's table of locks says
/// nothing when it changes, and a read of it is no small one: The kernel
/// takes the table from every process on the box and waits out a grace
/// period of its own for it. A process that waits has the lock's file open
/// though, and the kernel tells of each open and each close: The table is
/// read as the file is opened and then once a second for as long as an
/// open made since the watch began is held, and a holder nobody else comes
/// to sleeps on no clock.
pub struct Waiting<'a> {
    lock: &'a BoxLock,
    /// None where the kernel's word could not be had: The table is read
    /// every second.
    opens: Option<Opens>,
    /// Whether the lock's file was held open at the last look.
    open: bool,
    asked: Option<Instant>,
}

impl Waiting<'_> {
    /// What a wait watches: Nothing where the kernel's word could not be
    /// had.
    pub fn event(&self) -> Option<BorrowedFd<'_>> {
        self.opens.as_ref().map(Opens::event)
    }

    /// One of `inside` that waits on the lock, where it is time to read the
    /// table: None too while no other process has the lock's file open.
    /// `inside` is asked for only when the table is read.
    pub fn among(&mut self, inside: impl FnOnce() -> Vec<u32>) -> Option<u32> {
        self.open = self.opens.as_mut().is_none_or(Opens::held);
        if !self.open || self.asked.is_some_and(|at| at.elapsed() < ASK) {
            return None;
        }
        self.asked = Some(Instant::now());
        let waiters = self.lock.waiters();
        if waiters.is_empty() {
            return None;
        }
        let inside = inside();
        waiters.into_iter().find(|pid| inside.contains(pid))
    }

    /// How long a wait goes before `among` is due again: With no bound
    /// while no other process has the lock's file open.
    pub fn ask(&self) -> Duration {
        match (self.open, self.asked) {
            (false, _) => Duration::MAX,
            (true, Some(at)) => ASK.saturating_sub(at.elapsed()),
            (true, None) => Duration::ZERO,
        }
    }
}

/// How long after the lock's file is opened a process that means to wait on
/// the lock is looked for: It reads who holds it first.
const SETTLE: Duration = Duration::from_secs(3);

/// How long the processes of a child wait for a lock this process does not
/// hold, for a run that leaves the lock to them. A process in the line has
/// opened the lock's file, and the kernel tells of that: The line and the
/// table of locks are read once a second for a moment after an open, and for
/// as long as one of them stands there. An open made by anyone else costs
/// those few reads.
pub struct Queued {
    path: PathBuf,
    /// Open for as long as the watch is, so that its own close is no word
    /// of another's.
    file: File,
    /// None where the kernel's word could not be had: The table is read
    /// every second.
    opens: Option<Opens>,
    /// When the file was last opened.
    opened: Option<Instant>,
    asked: Option<Instant>,
    /// Since when one of them waits.
    since: Option<Instant>,
    waited: Duration,
}

impl Queued {
    /// A watch on the lock at `path`, whoever holds it.
    pub fn at(path: &Path, owner: Option<&User>) -> io::Result<Queued> {
        let file = open(path, owner)?;
        let opens = Opens::of(file.as_fd()).ok();
        Ok(Queued { path: path.to_path_buf(), file, opens, opened: None, asked: None, since: None, waited: Duration::ZERO })
    }

    /// What a wait watches: Nothing where the kernel's word could not be
    /// had.
    pub fn event(&self) -> Option<BorrowedFd<'_>> {
        self.opens.as_ref().map(Opens::event)
    }

    fn watching(&self) -> bool {
        self.since.is_some() || self.opens.is_none() || self.opened.is_some_and(|at| at.elapsed() < SETTLE)
    }

    /// Read whether one of `inside` waits for the lock, where that is due:
    /// True as one is first seen in the line, false as none is any longer
    /// and None where nothing changed. `inside` is asked for only where the
    /// table is read and lists a waiter.
    pub fn look(&mut self, inside: impl FnOnce() -> Vec<u32>) -> Option<bool> {
        if self.opens.as_mut().is_some_and(Opens::opened) {
            self.opened = Some(Instant::now());
        }
        if !self.watching() || self.asked.is_some_and(|at| at.elapsed() < ASK) {
            return None;
        }
        self.asked = Some(Instant::now());
        // One that is not next waits on its place alone, which the table of
        // locks does not know.
        let mut waiters = self.file.metadata().map(|meta| named(meta.dev(), meta.ino(), true)).unwrap_or_default();
        waiters.extend(line::places_of(&self.path).iter().filter(|place| place.stands == Stands::Waits).map(|place| place.id.pid));
        let inside = if waiters.is_empty() { Vec::new() } else { inside() };
        match (waiters.iter().any(|pid| inside.contains(pid)), self.since) {
            (true, None) => {
                self.since = self.opened.or(self.asked);
                Some(true)
            }
            (false, Some(since)) => {
                self.waited += since.elapsed();
                self.since = None;
                Some(false)
            }
            _ => None,
        }
    }

    /// How long a wait goes before `look` is due again.
    pub fn ask(&self) -> Duration {
        match (self.watching(), self.asked) {
            (false, _) => Duration::MAX,
            (true, Some(at)) => ASK.saturating_sub(at.elapsed()),
            (true, None) => Duration::ZERO,
        }
    }

    /// How long they have waited in all, up to now.
    pub fn waited(&self) -> Duration {
        self.waited + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }
}

/// The processes that wait for the lock at `path` now, whether they know the
/// line or not.
pub fn waiters(path: &Path) -> Vec<u32> {
    fs::metadata(path).map(|meta| named(meta.dev(), meta.ino(), true)).unwrap_or_default()
}

/// The process that holds the lock at `path` and started this one, itself
/// among them.
pub fn under(path: &Path) -> Option<Holder> {
    above(&File::open(path).ok()?)
}

/// Who holds the lock on the file at `path`, read from the kernel: None
/// where the file is not there or no lock on it is held. The table of locks
/// names the process that took the lock, which is the holder while it runs.
/// Once it has exited, the lock is held by whoever still has a descriptor on
/// it, as a shell has after its flock and a scheduler has the share a load
/// handed it, and the first such process found is named. Where that one is
/// not this user's to see, the taker's pid is given, with no name to it.
pub fn holder(path: &Path) -> Option<Holder> {
    let meta = fs::metadata(path).ok()?;
    let (dev, ino) = (meta.dev(), meta.ino());
    let taker = named(dev, ino, false).into_iter().next()?;
    let holds = match held_by(taker, dev, ino) {
        // It runs, its descriptors its own or another user's to read.
        Some(true) | None => Some(taker),
        Some(false) => processes().into_iter().find(|pid| held_by(*pid, dev, ino) == Some(true)),
    };
    Some(match holds {
        Some(pid) => Holder::of(pid),
        None => Holder { pid: taker, name: String::new() },
    })
}

/// Every process /proc lists.
fn processes() -> Vec<u32> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

/// The kernel's table of locks, read for the locks on `file`. The kernel
/// hands out a page of it a read, and a lock let go of between two reads
/// moves each one after it up a place, past the reader: A table of several
/// pages that does not name the file is read again.
fn table(file: &str) -> String {
    let mut table = String::new();
    for _ in 0..TABLE_READS {
        let pages = pages();
        table = pages.concat();
        if pages.len() < 2 || table.contains(file) {
            break;
        }
    }
    table
}

fn pages() -> Vec<String> {
    let Ok(mut locks) = File::open("/proc/locks") else {
        return Vec::new();
    };
    let mut page = vec![0; ROOM];
    std::iter::from_fn(|| match locks.read(&mut page) {
        Ok(0) | Err(_) => None,
        Ok(n) => Some(String::from_utf8_lossy(&page[..n]).into_owned()),
    })
    .collect()
}

pub(crate) fn name_of(pid: u32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_string()
}

/// The nearest process that holds a lock on `file`, of this one and those it
/// descends from.
fn above(file: &File) -> Option<Holder> {
    let meta = file.metadata().ok()?;
    let (dev, ino) = (meta.dev(), meta.ino());
    let mut takers = None;
    let mut pid = std::process::id();
    loop {
        let holds = match held_by(pid, dev, ino) {
            Some(holds) => holds,
            None => takers.get_or_insert_with(|| named(dev, ino, false)).contains(&pid),
        };
        if holds {
            return Some(Holder::of(pid));
        }
        pid = parent(pid)?;
    }
}

/// The process that started `pid`: None at the top of the tree, or where
/// `pid` has ended.
pub(crate) fn parent(pid: u32) -> Option<u32> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let ppid: u32 = status.lines().find_map(|line| line.strip_prefix("PPid:"))?.trim().parse().ok()?;
    (ppid != 0).then_some(ppid)
}

/// Whether `pid` holds a lock on the file `dev` and `ino` name through a
/// descriptor of its own: None where its descriptors are not this process's
/// to read.
fn held_by(pid: u32, dev: u64, ino: u64) -> Option<bool> {
    held_through(pid, dev, ino).map(|fd| fd.is_some())
}

/// The descriptor of its own through which `pid` holds a lock on the file
/// `dev` and `ino` name, where it holds one: None where its descriptors are
/// not this process's to read.
fn held_through(pid: u32, dev: u64, ino: u64) -> Option<Option<i32>> {
    let denied = |e: &io::Error| e.kind() == io::ErrorKind::PermissionDenied;
    let entries = match fs::read_dir(format!("/proc/{pid}/fd")) {
        Ok(entries) => entries,
        Err(e) if denied(&e) => return None,
        Err(_) => return Some(None),
    };
    for entry in entries.flatten() {
        // The link is followed, so this is the open file's own device and
        // inode. From a user namespace the kernel lists the descriptors of a
        // process outside it and refuses each.
        match fs::metadata(entry.path()) {
            Ok(open) if open.dev() == dev && open.ino() == ino => {}
            Err(e) if denied(&e) => return None,
            _ => continue,
        }
        let info = Path::new("/proc").join(pid.to_string()).join("fdinfo").join(entry.file_name());
        let locked = fs::read_to_string(info).is_ok_and(|text| text.lines().any(|line| line.starts_with("lock:") && line.contains("FLOCK")));
        if let Some(fd) = entry.file_name().to_str().and_then(|name| name.parse().ok()).filter(|_| locked) {
            return Some(Some(fd));
        }
    }
    Some(None)
}

/// The processes the kernel's table of locks names on the file `dev` and
/// `ino` name: Those that took a flock on it, or with `waiting` those that
/// wait for one, which the table lists under the holder with an arrow.
fn named(dev: u64, ino: u64, waiting: bool) -> Vec<u32> {
    // The device as the table writes it, major and minor in hex.
    let major = ((dev >> 32) & 0xffff_f000) | ((dev >> 8) & 0xfff);
    let minor = ((dev >> 12) & 0xffff_ff00) | (dev & 0xff);
    let file = format!("{major:02x}:{minor:02x}:{ino}");
    table(&format!(" {file} "))
        .lines()
        .filter_map(|line| {
            // The line's number, an arrow on a waiter's, then the kind, two
            // words on how it is held, the pid and the file.
            let mut fields = line.split_whitespace().skip(1).peekable();
            if fields.next_if_eq(&"->").is_some() != waiting || fields.next()? != "FLOCK" {
                return None;
            }
            let pid = fields.nth(2)?.parse().ok()?;
            (fields.next()? == file).then_some(pid)
        })
        .collect()
}

fn open(path: &Path, owner: Option<&User>) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        user::make_dirs(dir, owner)?;
    }
    match OpenOptions::new().write(true).create_new(true).mode(0o644).open(path) {
        Ok(_) => user::give(path, owner)?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    File::open(path)
}
