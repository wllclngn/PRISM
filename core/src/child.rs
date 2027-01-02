//! The child lifecycle. A child runs in a process group of its own, so a stop
//! reaches everything it started, in a cgroup of its own, so what leaves that
//! group is still held, and registers with the exit guard and its journal, so
//! no way out leaves it running. A start can wait on the caller's readiness
//! test, and reports an early exit with the tail of the child's log. A stop
//! sends the child's stop signal to its group, SIGKILL past its bound, and
//! says which signal ended it; then whatever is left in the cgroup is named
//! and killed. A child PRISM can make no cgroup for is not started. PRISM
//! starts each child itself, through the kernel's clone3, where the standard
//! library's command would start it in PRISM's cgroup and have it move. The
//! start hands back a descriptor on the child, held for its whole life.
//! Every wait here is on that descriptor, which the kernel makes ready at
//! the child's end: Nothing is asked again and again, an end is seen as it
//! happens, and several children are waited on in one wait. A stop's signal
//! goes to the group by the descriptor and goes once, so children told to
//! stop together end together, and no number is taken for a process that
//! had it before.

use std::collections::BTreeMap;
use std::ffi::{CString, OsStr, OsString};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, PipeReader, Read, Seek, SeekFrom};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::carry;
use crate::changes::Changes;
use crate::cgroup::Cgroup;
pub use crate::cgroup::Left;
use crate::guard::{self, Cleanup, First, Stage, Undo};
use crate::journal::{self, Replay};
use crate::log;
use crate::sys::{self, SIGKILL, SIGTERM};
use crate::user::{self, User};

/// PRISM's own program, for a child that is a PRISM again: The file this
/// process runs from, whatever an install has put at its path since.
pub const OWN: &str = "/proc/self/exe";

const KILL_BOUND: Duration = Duration::from_secs(5);
/// How long a wait over descriptors pauses where the kernel refused it.
const REFUSED: Duration = Duration::from_millis(100);
/// The longest a stop's bound is held for a file that still grows.
const GROWING_CAP: Duration = Duration::from_secs(60);

/// How long a stop waits: Its bound, counted from the last time the file the
/// child is writing out grew, where the stop waits on one.
pub(crate) struct Patience {
    bound: Duration,
    growing: Option<PathBuf>,
    size: u64,
    start: Instant,
    /// What the bound counts from: The start, or the file's last write.
    quiet: Instant,
}

/// The size of the file at `path`, and how long ago it was last written.
fn written(path: &Path) -> (u64, Duration) {
    match std::fs::metadata(path) {
        Ok(meta) => (meta.len(), meta.modified().ok().and_then(|at| at.elapsed().ok()).unwrap_or_default()),
        Err(_) => (0, Duration::ZERO),
    }
}

impl Patience {
    pub(crate) fn new(bound: Duration, growing: Option<PathBuf>) -> Patience {
        let now = Instant::now();
        let size = growing.as_deref().map_or(0, |path| written(path).0);
        Patience { bound, growing, size, start: now, quiet: now }
    }

    /// How long is left to wait: None once the bound has passed. The file is
    /// looked at only then, and where it grew meanwhile the bound counts
    /// again from its last write: A wait sleeps a whole bound at a time, and
    /// still ends one bound after the file went quiet.
    pub(crate) fn left(&mut self) -> Option<Duration> {
        loop {
            let now = Instant::now();
            let waited = now.duration_since(self.quiet);
            if waited < self.bound {
                return Some(self.bound - waited);
            }
            let path = self.growing.as_deref().filter(|_| now.duration_since(self.start) < GROWING_CAP)?;
            let (size, ago) = written(path);
            if size <= self.size {
                return None;
            }
            self.size = size;
            self.quiet = now.checked_sub(ago).map_or(self.quiet, |at| at.max(self.quiet));
        }
    }
}

/// Removes a cgroup made for a child unless the child starts in it.
struct Unstarted(Option<Cgroup>);

impl Drop for Unstarted {
    fn drop(&mut self) {
        if let Some(cgroup) = &self.0 {
            cgroup.discard();
        }
    }
}

/// Where a child's stdout or stderr goes. A path is created, or appended to,
/// owned by the user the child runs as.
pub enum Output {
    Inherit,
    Null,
    Path(PathBuf),
    File(File),
}

/// A file or folder laid over another for a child, which finds `from` at
/// `at`'s path. No other process finds it there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Laid {
    pub from: PathBuf,
    pub at: PathBuf,
    pub writes: Writes,
}

/// Where what a child writes to something laid for it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Writes {
    /// To `from` itself.
    There,
    /// Nowhere: The child only reads it, and a write is refused.
    Nowhere,
    /// To this folder, which tree::aside makes, with `from`, a folder, left
    /// as it is.
    Aside(PathBuf),
}

/// The two folders of what is written aside: What an overlay shows over the
/// folder it stands for, and the one it works in.
pub(crate) const WRITTEN: &str = "written";
pub(crate) const WORK: &str = "work";

pub struct Spawn {
    argv: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    cwd: Option<PathBuf>,
    user: Option<User>,
    /// What it reads: /dev/null unset.
    stdin: Option<File>,
    stdout: Output,
    stderr: Output,
    /// Pipe stdout and stderr back to PRISM, for `output`.
    capture: bool,
    stage: Stage,
    stop_signal: i32,
    stop_bound: Duration,
    /// The file a stop waits on while it grows.
    growing: Option<PathBuf>,
    keep: Option<OwnedFd>,
    cpus: Option<Vec<u32>>,
    unset: Vec<OsString>,
    terminal: bool,
    /// The bytes of memory it is let lock.
    locked: Option<u64>,
    /// What it finds laid over the box's own files.
    laid: Vec<Laid>,
    bare: bool,
}

/// The limit on the memory PRISM locks, soft then hard, in bytes, which a
/// child starts under unless it is let lock more: u64::MAX is no limit.
pub fn locked_limit() -> io::Result<(u64, u64)> {
    sys::locked_limit()
}

/// Say whether what PRISM starts from here on may leave a core file where a
/// signal ends it, as far as PRISM's own hard limit allows one. Without one
/// the kernel still hands the crash to what keeps the journal's record of it.
pub fn core_files(kept: bool) -> io::Result<()> {
    sys::core_files(kept)
}

/// What a child printed, and how it ended.
#[derive(Debug)]
pub struct Captured {
    /// The pid it ran as.
    pub pid: u32,
    pub ended: Ended,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Spawn {
    pub fn new<I, S>(argv: I) -> Spawn
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Spawn {
            argv: argv.into_iter().map(|s| s.as_ref().to_os_string()).collect(),
            env: Vec::new(),
            cwd: None,
            user: None,
            stdin: None,
            stdout: Output::Inherit,
            stderr: Output::Inherit,
            capture: false,
            stage: Stage::Children,
            stop_signal: SIGTERM,
            stop_bound: Duration::from_secs(3),
            growing: None,
            keep: None,
            cpus: None,
            unset: Vec::new(),
            terminal: false,
            locked: None,
            laid: Vec::new(),
            bare: false,
        }
    }

    pub fn env(mut self, key: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Spawn {
        self.env.push((key.as_ref().to_os_string(), value.as_ref().to_os_string()));
        self
    }

    /// Leave `key` out of the child's environment, though PRISM's holds it.
    pub fn env_remove(mut self, key: impl AsRef<OsStr>) -> Spawn {
        self.unset.push(key.as_ref().to_os_string());
        self
    }

    /// Start it with no more of PRISM's environment than says where programs
    /// are, who runs it and how it speaks: Nothing of the session PRISM was
    /// started in, or of its caller's settings.
    pub fn bare(mut self) -> Spawn {
        self.bare = true;
        self
    }

    /// Run it on `cpus` alone: Its affinity, which what it starts inherits.
    pub fn cpus(mut self, cpus: &[u32]) -> Spawn {
        self.cpus = Some(cpus.to_vec());
        self
    }

    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Spawn {
        self.cwd = Some(dir.into());
        self
    }

    /// Run as `user`, the invoking user: With its uid, gid and groups when
    /// PRISM is root, and in its caller's environment. That is PRISM's own
    /// without root, and what a PRISM that elevated itself carried across
    /// sudo, with the user's HOME, USER, LOGNAME and XDG_RUNTIME_DIR from the
    /// passwd database wherever one is not set. Under a sudo the caller typed
    /// nothing of the caller's is left, and those four are the passwd
    /// database's over root's.
    pub fn as_user(mut self, user: &User) -> Spawn {
        self.user = Some(user.clone());
        self
    }

    pub fn stdin(mut self, file: File) -> Spawn {
        self.stdin = Some(file);
        self
    }

    pub fn stdout(mut self, out: Output) -> Spawn {
        self.stdout = out;
        self
    }

    pub fn stderr(mut self, out: Output) -> Spawn {
        self.stderr = out;
        self
    }

    /// The exit guard's stage for this child: Children unless it is set.
    pub fn stage(mut self, stage: Stage) -> Spawn {
        self.stage = stage;
        self
    }

    /// The signal a stop sends first: SIGTERM unless it is set.
    pub fn stop_signal(mut self, sig: i32) -> Spawn {
        self.stop_signal = sig;
        self
    }

    /// How long a stop waits on the first signal before SIGKILL: 3s unless
    /// it is set.
    pub fn stop_bound(mut self, bound: Duration) -> Spawn {
        self.stop_bound = bound;
        self
    }

    /// Count a stop's bound from the last time the file at `path` grew: A
    /// child writing out what it gathered is not killed while it writes.
    pub fn stop_waits_on(mut self, path: impl Into<PathBuf>) -> Spawn {
        self.growing = Some(path.into());
        self
    }

    /// Leave `fd` open in the child past its exec, where every other
    /// descriptor PRISM holds closes: What it refers to stays open as long
    /// as the child or anything it starts does.
    pub fn keep(mut self, fd: OwnedFd) -> Spawn {
        self.keep = Some(fd);
        self
    }

    /// Give it the terminal for its run, as a shell gives its foreground job:
    /// It reads PRISM's stdin unless one is set, and when PRISM holds the
    /// terminal there, its group holds it until it ends, so it can ask the
    /// user something, as sudo asks for a password, and a Ctrl+C there ends
    /// it alone. PRISM takes the terminal back as the child's group ends.
    pub fn terminal(mut self) -> Spawn {
        self.terminal = true;
        self
    }

    /// Let it lock `bytes` of memory: Its soft limit is raised to that where
    /// it is lower, and its hard limit with it where that is lower too,
    /// which root alone does. A child whose limit cannot be raised does not
    /// start.
    pub fn locked(mut self, bytes: u64) -> Spawn {
        self.locked = Some(bytes);
        self
    }

    /// Lay each of `laid` in turn for it and what it starts, one laid inside
    /// another showing there. Where PRISM is not root that takes a user
    /// namespace, in which its user is the one user there is: sudo and a
    /// file's own capabilities give nothing there.
    pub fn laid(mut self, laid: &[Laid]) -> Spawn {
        if laid.is_empty() {
            return self;
        }
        self.laid.extend_from_slice(laid);
        // A folder laid over its own path is a mount, and git looks no
        // further up than one for the repository the folder stands in.
        self.env("GIT_DISCOVERY_ACROSS_FILESYSTEM", "1")
    }

    /// Start it under the exit guard, in a process group and a cgroup of its
    /// own.
    pub fn start(self) -> io::Result<Child> {
        self.launch(true)
    }

    /// Start it and wait for it to end. Refused once PRISM is exiting, as
    /// start is: The caller halts, and the guard puts the box back.
    pub fn run(self) -> io::Result<Ended> {
        self.launch(true)?.wait()
    }

    /// Start it and wait for it to end, from an undo: Once PRISM is exiting
    /// it runs outside the guard, so the undo can put something back.
    pub fn run_in_undo(self) -> io::Result<Ended> {
        self.launch(false)?.wait()
    }

    /// Start it, gather what it prints and wait for it to end. Its stdout and
    /// stderr come back to PRISM whatever they were set to. Refused once
    /// PRISM is exiting, as start is.
    pub fn output(mut self) -> io::Result<Captured> {
        self.capture = true;
        let mut child = self.launch(true)?;
        let pid = child.pid();
        let errors = child.errors.take();
        let reader = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = errors {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });
        let mut stdout = Vec::new();
        if let Some(mut pipe) = child.printed.take() {
            pipe.read_to_end(&mut stdout)?;
        }
        let stderr = reader.join().unwrap_or_default();
        let ended = child.wait()?;
        Ok(Captured { pid, ended, stdout, stderr })
    }

    /// What `output` gives, for a thread with nothing of its own to put
    /// back: It halts where PRISM is exiting, so an answer the exit cut
    /// short is never read as a whole one.
    pub fn answer(self) -> io::Result<Captured> {
        let out = self.output();
        guard::halt_if_exiting();
        out
    }

    /// `strict`: Refuse to start once PRISM is exiting, rather than start
    /// outside the guard.
    fn launch(self, strict: bool) -> io::Result<Child> {
        let Spawn {
            argv,
            env,
            cwd,
            user,
            stdin,
            stdout,
            stderr,
            capture,
            stage,
            stop_signal,
            stop_bound,
            growing,
            keep,
            cpus,
            unset,
            terminal,
            locked,
            laid,
            bare,
        } = self;
        let Some(program) = argv.first() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "an empty command"));
        };
        if strict && guard::exiting() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "PRISM is exiting"));
        }
        let label = program.to_string_lossy().into_owned();
        let uncontained = |e: io::Error| io::Error::new(e.kind(), format!("no cgroup to hold {label} in: {e}"));
        let cgroup = Cgroup::plan().map_err(uncontained)?.of(stage);
        let replay = [Replay::Kill {
            cgroup: cgroup.path().to_path_buf(),
            signal: stop_signal,
            bound: stop_bound,
            growing: growing.clone(),
        }];
        let mut record = Some(journal::open(stage, &label, &replay)?);
        cgroup.make(user.as_ref()).map_err(uncontained)?;
        let mut unstarted = Unstarted(Some(cgroup.clone()));
        let born_in = cgroup.open().map_err(uncontained)?;
        let reads_ours = terminal && stdin.is_none();
        let read = match stdin {
            Some(file) => Some(source(file)?),
            None if reads_ours => None,
            None => Some(source(File::open("/dev/null")?)?),
        };
        // The environment the child starts from, less what is unset, under
        // what PRISM and the caller of `start` each set, the later over the
        // earlier. A child that runs as the invoking user starts from what a
        // PRISM that elevated itself carried here, and any other from
        // PRISM's own. Its user's four go beneath what that environment
        // holds, and over it under a sudo the caller typed, where it is
        // root's.
        let carried = user.as_ref().and_then(|_| carry::environment());
        let mut vars: BTreeMap<OsString, OsString> = match carried {
            Some(carried) => carried.clone(),
            None => std::env::vars_os().collect(),
        };
        vars.remove(OsStr::new(journal::WATCH_ENV));
        for key in &unset {
            vars.remove(key);
        }
        vars.retain(|key, _| !bare || key.to_str().is_some_and(|key| BARE.contains(&key) || key.starts_with("LC_")));
        let typed_sudo = carried.is_none() && user::is_root();
        for (key, value) in user.iter().flat_map(User::env) {
            if typed_sudo {
                vars.insert(OsString::from(key), value);
            } else {
                vars.entry(OsString::from(key)).or_insert(value);
            }
        }
        vars.extend(log::child_env().into_iter().map(|(key, value)| (OsString::from(key), value)));
        vars.extend(env);
        let ids = match &user {
            Some(user) if user::is_root() && user.uid != 0 => Some((user.uid, user.gid, user.groups()?)),
            _ => None,
        };
        let files = tries(program, vars.get(OsStr::new("PATH")).map(OsString::as_os_str))?;
        let words = argv.iter().map(|word| c_string(word)).collect::<io::Result<Vec<_>>>()?;
        let pairs = vars
            .iter()
            .map(|(key, value)| {
                let mut pair = key.clone();
                pair.push("=");
                pair.push(value);
                c_string(&pair)
            })
            .collect::<io::Result<Vec<_>>>()?;
        // The folder PRISM stands in is the one under what is laid there, so
        // a child that finds something laid goes to it again by its path.
        let cwd = if laid.is_empty() { cwd } else { Some(cwd.map_or_else(std::env::current_dir, Ok)?) };
        let dir = cwd.as_deref().map(|dir| c_string(dir.as_os_str())).transpose()?;
        let handed = reads_ours && sys::holds_terminal();
        let stderr_path = match &stderr {
            Output::Path(p) => Some(p.clone()),
            _ => None,
        };
        let (mut printed, mut errors) = (None, None);
        let (out, err) = if capture {
            let ((from_out, to_out), (from_err, to_err)) = (io::pipe()?, io::pipe()?);
            (printed, errors) = (Some(from_out), Some(from_err));
            (Some(source(to_out)?), Some(source(to_err)?))
        } else {
            (sink(stdout, user.as_ref())?, sink(stderr, user.as_ref())?)
        };
        let locked = match locked {
            Some(bytes) => {
                let (soft, hard) = sys::locked_limit()?;
                (soft < bytes).then_some((bytes, hard.max(bytes)))
            }
            None => None,
        };
        let view = (!laid.is_empty()).then(|| view(&laid)).transpose()?;
        let fd = |held: &Option<OwnedFd>| held.as_ref().map(AsRawFd::as_raw_fd);
        let start = sys::Start {
            tries: &files,
            argv: &words,
            env: &pairs,
            cwd: dir.as_deref(),
            stdio: [fd(&read), fd(&out), fd(&err)],
            cgroup: born_in.as_raw_fd(),
            locked,
            ids: ids.as_ref().map(|(uid, gid, groups)| (*uid, *gid, groups.as_slice())),
            keep: fd(&keep),
            cpus: cpus.as_deref(),
            terminal: handed,
            view: view.as_ref(),
        };
        let begin = || {
            let (pid, process) = sys::start(&start)?;
            Ok::<_, io::Error>(Arc::new(Held::new(pid, process, stop_signal, stop_bound, growing.clone())))
        };
        // The exit guard's two steps for it: Its stop signal, which an exit
        // sends every child of the stage before it waits on any, and the
        // rest of its stop.
        let held = guard::hold_first(stage, &label, || {
            let held = begin()?;
            let (begins, ends) = (held.clone(), held.clone());
            let (inside, open, name) = (cgroup.clone(), record.take(), label.clone());
            let first: First = Box::new(move || begins.begin());
            let undo: Undo = Box::new(move || {
                ends.stop();
                ends.end_rest();
                inside.end(&name);
                if handed {
                    sys::take_terminal();
                }
                drop(open);
            });
            Ok((held, first, undo))
        });
        let (held, cleanup) = match held {
            Ok((held, cleanup)) => (held, Some(cleanup)),
            Err(e) if !strict && e.kind() == io::ErrorKind::Interrupted && guard::exiting() => (begin()?, None),
            Err(e) => return Err(e),
        };
        unstarted.0 = None;
        Ok(Child {
            held,
            printed,
            errors,
            label,
            cleanup,
            stderr_path,
            terminal: handed,
            cgroup,
            record,
            left: Vec::new(),
            used: None,
        })
    }
}

/// One word the kernel is handed. A NUL inside would end it there, so a word
/// that holds one is refused.
fn c_string(word: &OsStr) -> io::Result<CString> {
    CString::new(word.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("{} holds a NUL", word.to_string_lossy())))
}

/// What a child started bare keeps of the environment, with every LC_ beside
/// it.
const BARE: [&str; 8] = ["PATH", "USER", "LOGNAME", "SHELL", "TERM", "TZ", "LANG", "LANGUAGE"];

/// `laid` as the kernel takes it, with the user and the group a PRISM that
/// is not root has to map to make a mount at all.
fn view(laid: &[Laid]) -> io::Result<sys::View> {
    let own = || -> io::Result<[CString; 2]> {
        let mapped = |id: u32| c_string(OsStr::new(&format!("{id} {id} 1")));
        Ok([mapped(sys::euid())?, mapped(sys::egid())?])
    };
    let each = |laid: &Laid| -> io::Result<sys::Mount> {
        let how = match &laid.writes {
            Writes::There => sys::How::Itself,
            Writes::Nowhere => sys::How::Sealed,
            Writes::Aside(folder) => sys::How::Overlay(overlay(&laid.from, folder)?),
        };
        Ok(sys::Mount { from: c_string(laid.from.as_os_str())?, at: c_string(laid.at.as_os_str())?, how })
    };
    Ok(sys::View { own: (!user::is_root()).then(own).transpose()?, laid: laid.iter().map(each).collect::<io::Result<_>>()? })
}

/// An overlay's options that show `from` with what is written kept in
/// `aside`, by the names tree::aside gives its two folders. A user who is not
/// root marks there what was removed by attributes of their own.
fn overlay(from: &Path, aside: &Path) -> io::Result<CString> {
    let mut options = b"userxattr".to_vec();
    for (name, path) in [("lowerdir", from.to_path_buf()), ("upperdir", aside.join(WRITTEN)), ("workdir", aside.join(WORK))] {
        options.extend_from_slice(format!(",{name}=").as_bytes());
        // The kernel ends an option at a comma and a folder at a colon.
        options.extend(path.as_os_str().as_bytes().iter().flat_map(|byte| if b",:\\".contains(byte) { vec![b'\\', *byte] } else { vec![*byte] }));
    }
    c_string(OsStr::from_bytes(&options))
}

/// The files a child's start tries for `program`, as execvp does: The
/// program itself where its name holds a slash, else that name under each
/// directory of `path`, the child's PATH, an empty one being the directory
/// the child starts in.
fn tries(program: &OsStr, path: Option<&OsStr>) -> io::Result<Vec<CString>> {
    let name = program.as_bytes();
    if name.is_empty() {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    }
    if name.contains(&b'/') {
        return Ok(vec![c_string(program)?]);
    }
    path.map_or(&b"/bin:/usr/bin"[..], OsStr::as_bytes)
        .split(|&b| b == b':')
        .map(|dir| {
            let mut file = dir.to_vec();
            if !file.is_empty() {
                file.push(b'/');
            }
            file.extend_from_slice(name);
            c_string(OsStr::from_bytes(&file))
        })
        .collect()
}

/// What a child's stdin, stdout or stderr is made from, held above those
/// three: Making one of them then closes no other's source.
fn source(fd: impl Into<OwnedFd>) -> io::Result<OwnedFd> {
    let fd = fd.into();
    if fd.as_raw_fd() > 2 { Ok(fd) } else { fd.try_clone() }
}

/// Where a child's stdout or stderr goes: None leaves PRISM's own.
fn sink(out: Output, owner: Option<&User>) -> io::Result<Option<OwnedFd>> {
    Ok(match out {
        Output::Inherit => None,
        Output::Null => Some(source(OpenOptions::new().write(true).open("/dev/null")?)?),
        Output::Path(path) => Some(source(user::append_file(&path, owner)?)?),
        Output::File(file) => Some(source(file)?),
    })
}

/// How a child ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended {
    /// Its exit code, when it exited rather than died by a signal.
    pub code: Option<i32>,
    /// The signal it died by.
    pub signal: Option<i32>,
    /// The last signal PRISM sent its group: None when it had ended first.
    pub sent: Option<i32>,
}

impl Ended {
    /// From an end as wait(2) packs it, None for a child whose end was not
    /// taken, and the last signal PRISM sent.
    fn of(end: Option<i32>, sent: Option<i32>) -> Ended {
        let status = end.map(ExitStatus::from_raw);
        Ended { code: status.and_then(|s| s.code()), signal: status.and_then(|s| s.signal()), sent }
    }

    pub fn killed(&self) -> bool {
        self.sent == Some(SIGKILL)
    }
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match (self.code, self.signal) {
            (Some(code), _) => write!(f, "exited {code}")?,
            (None, Some(sig)) => write!(f, "ended by signal {sig}")?,
            (None, None) => write!(f, "did not end")?,
        }
        if let Some(sent) = self.sent {
            write!(f, " (PRISM sent signal {sent})")?;
        }
        Ok(())
    }
}

/// Why a child never became ready.
#[derive(Debug)]
pub enum NotReady {
    Exited { ended: Ended, tail: String },
    Timeout { tail: String },
    Interrupted,
}

impl fmt::Display for NotReady {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            NotReady::Exited { ended, .. } => write!(f, "{ended} before it was ready"),
            NotReady::Timeout { .. } => write!(f, "not ready within its bound"),
            NotReady::Interrupted => write!(f, "interrupted before it was ready"),
        }
    }
}

impl NotReady {
    /// The tail of the child's stderr, when it went to a file.
    pub fn tail(&self) -> &str {
        match self {
            NotReady::Exited { tail, .. } | NotReady::Timeout { tail } => tail,
            NotReady::Interrupted => "",
        }
    }
}

/// A child's process as its start made it and the one stop it is given: What
/// the child and the exit guard's two steps for it share.
struct Held {
    pid: u32,
    /// The process itself, held from its birth: It reads ready once the
    /// process has ended, and names its group whoever has its number since.
    process: OwnedFd,
    signal: i32,
    bound: Duration,
    /// The file a stop waits on while it grows.
    growing: Option<PathBuf>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Set once the leader has ended: How, as wait(2) packs it, or None
    /// where something else waited for it first.
    ended: Option<Option<i32>>,
    /// The stop under way: Its patience counts from its signal.
    stop: Option<Patience>,
    /// The last signal sent the group while its leader ran.
    sent: Option<i32>,
}

impl Held {
    fn new(pid: u32, process: OwnedFd, signal: i32, bound: Duration, growing: Option<PathBuf>) -> Held {
        Held { pid, process, signal, bound, growing, state: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Take the leader's end where it has ended: The one wait it is given,
    /// under the state's lock, so whoever looks next finds what this found.
    fn look(&self, st: &mut State) {
        if st.ended.is_none() {
            match sys::ended(self.process.as_fd()) {
                Ok(None) => {}
                Ok(status) => st.ended = Some(status),
                Err(_) => st.ended = Some(None),
            }
        }
    }

    /// Whether the leader has ended, and how where its end was taken here.
    fn ended(&self) -> Option<Option<i32>> {
        let mut st = self.state();
        self.look(&mut st);
        st.ended
    }

    /// Wait for the leader up to `timeout`, with no bound where there is
    /// none: Whether it has ended. Its descriptor reads ready at its end and
    /// stays so, so an end between a look and the wait is not missed.
    fn wait(&self, timeout: Option<Duration>) -> io::Result<bool> {
        if self.ended().is_some() {
            return Ok(true);
        }
        sys::wait_on(&mut [sys::Watched::readable(self.process.as_fd())], timeout)?;
        Ok(self.ended().is_some())
    }

    /// Wait out `length`, the leader's end or the start of PRISM's exit,
    /// whichever comes first.
    fn pause(&self, length: Duration) {
        let exit = guard::exit_event().map_or_else(sys::Watched::nothing, sys::Watched::readable);
        if sys::wait_on(&mut [sys::Watched::readable(self.process.as_fd()), exit], Some(length)).is_err() {
            thread::sleep(length);
        }
    }

    /// Send the group its stop signal. It goes out once, whoever asks and
    /// however often, and every wait on the stop counts from it.
    fn begin(&self) {
        let mut st = self.state();
        if st.stop.is_some() {
            return;
        }
        self.look(&mut st);
        if st.ended.is_none() {
            st.sent = Some(self.signal);
        }
        let _ = sys::signal_group_of(self.process.as_fd(), self.signal);
        st.stop = Some(Patience::new(self.bound, self.growing.clone()));
    }

    /// How long the stop's bound has left to run: None once it has passed,
    /// and the whole of it before the stop begins.
    fn left(&self) -> Option<Duration> {
        match self.state().stop.as_mut() {
            Some(patience) => patience.left(),
            None => Some(self.bound),
        }
    }

    /// Stop the leader: Its signal, the wait its bound allows, then SIGKILL.
    /// The last signal sent while it ran, None where it had ended first.
    fn stop(&self) -> Option<i32> {
        self.begin();
        while self.ended().is_none() {
            let waited = match self.left() {
                Some(left) => self.wait(Some(left)).is_ok(),
                None => false,
            };
            if !waited {
                self.kill();
                break;
            }
        }
        self.state().sent
    }

    /// SIGKILL to the group, and the wait for its leader.
    fn kill(&self) {
        {
            let mut st = self.state();
            self.look(&mut st);
            if st.ended.is_some() {
                return;
            }
            st.sent = Some(SIGKILL);
        }
        let _ = sys::signal_group_of(self.process.as_fd(), SIGKILL);
        let _ = self.wait(Some(KILL_BOUND));
    }

    /// End what the group still holds once its leader has ended. It had the
    /// leader's stop signal, or has it now, and what is left of the stop's
    /// bound; then SIGKILL.
    fn end_rest(&self) {
        let exists = || sys::group_of_exists(self.process.as_fd());
        if !exists() {
            return;
        }
        self.begin();
        if wait_group(exists, self.pid, || self.left()) {
            return;
        }
        let _ = sys::signal_group_of(self.process.as_fd(), SIGKILL);
        let mut patience = Patience::new(KILL_BOUND, None);
        wait_group(exists, self.pid, || patience.left());
    }
}

/// A running child. Dropping it stops it; `detach` leaves it running.
pub struct Child {
    held: Arc<Held>,
    /// What it prints, where its start piped that back to PRISM.
    printed: Option<PipeReader>,
    errors: Option<PipeReader>,
    /// What the log calls it: The program it runs.
    label: String,
    cleanup: Option<Cleanup>,
    stderr_path: Option<PathBuf>,
    /// Whether its group holds the terminal PRISM handed it.
    terminal: bool,
    cgroup: Cgroup,
    /// The journal's record of it, where no undo of the guard's holds that.
    record: Option<journal::Entry>,
    left: Vec<Left>,
    /// What its cgroup had taken of the CPUs as it was ended.
    used: Option<Duration>,
}

impl Child {
    pub fn pid(&self) -> u32 {
        self.held.pid
    }

    /// Its exit status, once it has ended.
    pub fn status(&mut self) -> Option<ExitStatus> {
        self.held.ended().flatten().map(ExitStatus::from_raw)
    }

    pub fn running(&mut self) -> bool {
        self.held.ended().is_none()
    }

    /// What reads ready once it has ended, and stays so: For a wait over
    /// descriptors that its holder lends to another.
    pub fn end(&self) -> BorrowedFd<'_> {
        self.held.process.as_fd()
    }

    /// Wait until `ready` holds, asking it every `step`. Its exit first, the
    /// bound passing or an exit of PRISM's own ends the wait, either exit as
    /// it happens and not at the next step.
    pub fn ready(
        &mut self,
        timeout: Duration,
        step: Duration,
        mut ready: impl FnMut() -> bool,
    ) -> Result<(), NotReady> {
        let start = Instant::now();
        loop {
            if ready() {
                return Ok(());
            }
            if let Some(end) = self.held.ended() {
                return Err(NotReady::Exited { ended: Ended::of(end, None), tail: self.tail(30) });
            }
            if guard::exiting() {
                return Err(NotReady::Interrupted);
            }
            let elapsed = start.elapsed();
            if elapsed >= timeout {
                return Err(NotReady::Timeout { tail: self.tail(30) });
            }
            self.held.pause(step.min(timeout - elapsed));
        }
    }

    /// Wait until `ready` holds, asking it at the start, each time `changes`
    /// tells of one and once more at the bound: For a readiness the kernel
    /// tells of, a file the child makes or an object it registers. Its exit
    /// first, the bound passing or an exit of PRISM's own ends the wait as
    /// it happens.
    pub fn ready_as(&mut self, changes: &mut Changes, timeout: Duration, mut ready: impl FnMut() -> bool) -> Result<(), NotReady> {
        let deadline = Instant::now().checked_add(timeout);
        loop {
            changes.take();
            if ready() {
                return Ok(());
            }
            if let Some(end) = self.held.ended() {
                return Err(NotReady::Exited { ended: Ended::of(end, None), tail: self.tail(30) });
            }
            if guard::exiting() {
                return Err(NotReady::Interrupted);
            }
            let left = deadline.map_or(timeout, |at| at.saturating_duration_since(Instant::now()));
            if left.is_zero() {
                return Err(NotReady::Timeout { tail: self.tail(30) });
            }
            wait_any([&*self], changes.event().as_slice(), changes.ask(left));
        }
    }

    /// Wait until `event` reads ready, a descriptor whose other end the
    /// child or something it runs holds: Ready is something to read there,
    /// or that end gone. Its exit first, the bound passing or an exit of
    /// PRISM's own ends the wait. The kernel wakes the wait at each of them,
    /// so nothing is asked in between.
    pub fn ready_on(&mut self, event: BorrowedFd<'_>, timeout: Duration) -> Result<(), NotReady> {
        self.ready_on_any(&[event], timeout).map(|_| ())
    }

    /// As ready_on, over each of `events`: Which of them read ready, one or
    /// more, in their order.
    pub fn ready_on_any(&mut self, events: &[BorrowedFd<'_>], timeout: Duration) -> Result<Vec<bool>, NotReady> {
        let deadline = Instant::now().checked_add(timeout);
        loop {
            if let Some(end) = self.held.ended() {
                return Err(NotReady::Exited { ended: Ended::of(end, None), tail: self.tail(30) });
            }
            if guard::exiting() {
                return Err(NotReady::Interrupted);
            }
            let left = deadline.map_or(timeout, |at| at.saturating_duration_since(Instant::now()));
            let exit = guard::exit_event().map_or_else(sys::Watched::nothing, sys::Watched::readable);
            let mut set: Vec<sys::Watched> = events.iter().map(|event| sys::Watched::readable(*event)).collect();
            set.extend([sys::Watched::readable(self.held.process.as_fd()), exit]);
            let woke = sys::wait_on(&mut set, Some(left));
            let (theirs, own) = set.split_at(events.len());
            match woke {
                // The top of the loop says which of the two it was.
                Ok(true) if own.iter().any(sys::Watched::ready) => {}
                Ok(true) => return Ok(theirs.iter().map(sys::Watched::ready).collect()),
                Ok(false) | Err(_) => return Err(NotReady::Timeout { tail: self.tail(30) }),
            }
        }
    }

    /// What it left running outside its group, which its stop or its wait
    /// ended: Empty until one of them has run.
    pub fn left(&self) -> &[Left] {
        &self.left
    }

    /// The processes in its cgroup now, at any depth: Itself and whatever it
    /// started, one that left its group among them.
    pub fn members(&self) -> Vec<u32> {
        self.cgroup.members()
    }

    /// The CPU time it and whatever it started have taken, up to now, or to
    /// its end once its stop or its wait has run: None where the kernel gives
    /// none.
    pub fn cpu(&self) -> Option<Duration> {
        self.used.or_else(|| self.cgroup.cpu())
    }

    /// The last `lines` lines of its stderr, when that went to a file.
    pub fn tail(&self, lines: usize) -> String {
        self.stderr_path.as_deref().map(|p| tail(p, lines)).unwrap_or_default()
    }

    /// Wait up to `bound` for it to end on its own: Whether it has.
    pub fn ended_within(&mut self, bound: Duration) -> bool {
        self.held.wait(Some(bound)).unwrap_or(false)
    }

    /// Wait for it to end on its own, then end anything it left in its group
    /// or its cgroup.
    pub fn wait(&mut self) -> io::Result<Ended> {
        while !self.held.wait(None)? {}
        let Some(Some(status)) = self.held.ended() else {
            return Err(io::Error::other(format!("{} ended, and something else waited for it first", self.label)));
        };
        self.release();
        Ok(Ended::of(Some(status), self.held.state().sent))
    }

    /// Send its group the stop signal and return at once: The first half of
    /// a stop, for children that are to end together. Each is then stopped
    /// as any child is, and waits only on what is left of its own bound,
    /// which counts from here. The signal goes out once, however often this
    /// or a stop is asked for.
    pub fn stop_begin(&mut self) {
        self.held.begin();
    }

    /// How long its stop's bound has left to run: None once it has passed,
    /// and the whole of it before a stop begins.
    pub fn stop_left(&mut self) -> Option<Duration> {
        self.held.left()
    }

    /// Send the stop signal to its group, SIGKILL past the bound, and end
    /// whatever else is left in the group or the cgroup.
    pub fn stop(&mut self) -> Ended {
        let sent = self.held.stop();
        self.release();
        Ended::of(self.held.ended().flatten(), sent)
    }

    /// Leave it running past PRISM: The guard no longer ends it, and what
    /// its cgroup holds moves out to the cgroup PRISM runs in.
    pub fn detach(mut self) -> u32 {
        let undo = self.cleanup.take().and_then(guard::take);
        self.cgroup.release(&self.label);
        drop(undo);
        self.record = None;
        self.held.pid
    }

    /// End what is left of its group, then of its cgroup. The undo taken
    /// back from the guard is dropped last, which closes the journal's
    /// record only once both are gone.
    fn release(&mut self) {
        let undo = self.cleanup.take().and_then(guard::take);
        self.held.end_rest();
        self.used = self.cpu();
        self.left.extend(self.cgroup.end(&self.label));
        if std::mem::take(&mut self.terminal) {
            sys::take_terminal();
        }
        drop(undo);
        self.record = None;
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.cleanup.is_some() || self.record.is_some() {
            self.stop();
        }
    }
}

/// Wait until one of `children` has ended, one of `events` reads ready,
/// PRISM's exit begins or `timeout` passes: The one wait for a caller that
/// runs several children and acts at each one's end, and for one that waits
/// on descriptors of its own. An exit already under way ends no wait, so
/// the wait an undo makes runs its course.
pub fn wait_any<'a>(children: impl IntoIterator<Item = &'a Child>, events: &[BorrowedFd<'_>], timeout: Duration) {
    let mut set: Vec<sys::Watched<'_>> =
        children.into_iter().map(|child| sys::Watched::readable(child.held.process.as_fd())).collect();
    set.extend(events.iter().map(|event| sys::Watched::readable(*event)));
    if !guard::exiting() {
        set.extend(guard::exit_event().map(sys::Watched::readable));
    }
    // A wait the kernel refused is one its caller makes again after a look,
    // so the pause in its place is short whatever the bound was.
    if sys::wait_on(&mut set, Some(timeout)).is_err() {
        thread::sleep(timeout.min(REFUSED));
    }
}

/// What ending a group did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupEnd {
    /// The last signal sent: None when the group was already gone.
    pub sent: Option<i32>,
    /// Whether the group is gone.
    pub gone: bool,
}

/// End every process left in group `pgid`, a group known by its number
/// alone: `first` to the group, then SIGKILL past `bound`. Children of
/// PRISM's in the group are reaped.
pub fn end_group(pgid: u32, first: i32, bound: Duration) -> GroupEnd {
    let end = end_numbered(pgid, first, bound);
    // A child of PRISM's that ended in the last of the waits is waited for
    // here, so the group leaves PRISM no zombie.
    sys::reap_group(pgid);
    end
}

fn end_numbered(pgid: u32, first: i32, bound: Duration) -> GroupEnd {
    let exists = || {
        sys::reap_group(pgid);
        sys::group_exists(pgid)
    };
    if !exists() || live_members(pgid).is_empty() {
        return GroupEnd { sent: None, gone: true };
    }
    let _ = sys::signal_group(pgid, first);
    let mut patience = Patience::new(bound, None);
    if wait_group(exists, pgid, || patience.left()) {
        return GroupEnd { sent: Some(first), gone: true };
    }
    let _ = sys::signal_group(pgid, SIGKILL);
    let mut patience = Patience::new(KILL_BOUND, None);
    GroupEnd { sent: Some(SIGKILL), gone: wait_group(exists, pgid, || patience.left()) }
}

/// Wait until no process of group `pgid` still runs, or `left` says the wait
/// is over: Whether none does. `exists` is the exact test of whether the
/// group holds anything at all, and all that is asked of a group that holds
/// nothing. Otherwise each process of the group is held by a descriptor and
/// waited on to its end, and the group is read again once they have ended,
/// since one may have started another first. A process that has ended and
/// that its parent has not waited for yet is not running.
fn wait_group(exists: impl Fn() -> bool, pgid: u32, mut left: impl FnMut() -> Option<Duration>) -> bool {
    loop {
        if !exists() {
            return true;
        }
        let mut running = live_members(pgid);
        if running.is_empty() {
            return true;
        }
        while !running.is_empty() {
            let Some(left) = left() else {
                return false;
            };
            if drop_ended(&mut running, left).is_err() {
                return false;
            }
        }
    }
}

/// Wait up to `timeout` for one of `running` to end, and drop each that has.
fn drop_ended(running: &mut Vec<OwnedFd>, timeout: Duration) -> io::Result<()> {
    let ended: Vec<bool> = {
        let mut set: Vec<sys::Watched<'_>> =
            running.iter().map(|process| sys::Watched::readable(process.as_fd())).collect();
        sys::wait_on(&mut set, Some(timeout))?;
        set.iter().map(sys::Watched::ready).collect()
    };
    let mut ended = ended.into_iter();
    running.retain(|_| !ended.next().unwrap_or(false));
    Ok(())
}

/// A descriptor on each process of group `pgid` that still runs.
fn live_members(pgid: u32) -> Vec<OwnedFd> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut members: Vec<OwnedFd> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|&pid| group_of(pid) == Some(pgid))
        // The number is read again once the process is held: The descriptor
        // is of the process seen only where that still shows the group.
        .filter_map(|pid| sys::process(pid).ok().filter(|_| group_of(pid) == Some(pgid)))
        .collect();
    // One that has ended, waited for or not, reads ready at once.
    let _ = drop_ended(&mut members, Duration::ZERO);
    members
}

/// The process group of process `pid`.
fn group_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(2)?.parse().ok()
}


/// When process `pid` started, in clock ticks since boot: A pid that still
/// shows the same start is still the same process.
pub fn start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// The last `lines` lines of the file at `path`, read from at most its last
/// MiB: A verifier's verdict ends a log thousands of lines long.
pub fn tail(path: &Path, lines: usize) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf = Vec::new();
    if file.seek(SeekFrom::Start(len.saturating_sub(1 << 20))).is_err() || file.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let all: Vec<&str> = text.trim_end().lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}
