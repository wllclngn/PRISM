use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use prism_core::SIGINT;
use prism_core::boxlock::{self, BoxLock, Holder};
use prism_core::child::{self, Child, Ended, NotReady, Output, Spawn};
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::log;
use prism_core::tools;
use prism_core::user::{self, User};

use crate::sysfs::SchedExt;
use crate::unit::{self, Aside};

/// What to load and how long each step of a load may take.
pub struct LoadSpec {
    pub argv: Vec<OsString>,
    /// The arm's mode, kept beside the scheduler's name.
    pub mode: Option<String>,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
    /// Whose tree the stdout and stderr files sit in.
    pub owner: Option<User>,
    /// How long the scheduler gets to become sched_ext's.
    pub activate: Duration,
    /// How long a scheduler left loaded gets to unregister first.
    pub stale: Duration,
    /// How long to wait once it is loaded, before the arm runs.
    pub settle: Duration,
    /// The signal a stop sends the scheduler's group.
    pub stop_signal: i32,
    /// How long a stop waits on its signal before SIGKILL.
    pub stop_bound: Duration,
    /// A descriptor the scheduler keeps open for as long as it runs.
    pub keep: Option<OwnedFd>,
    /// The lock a run holds for as long as its scheduler is loaded: sched_ext
    /// runs one scheduler, so a load that finds it held is refused.
    pub one: Option<PathBuf>,
    /// What the load is for, where it sets aside the unit that runs the
    /// box's own scheduler and starts it again at its end. With None a
    /// scheduler found loaded is waited for through `stale`, as a bench's
    /// arm waits for the arm before it.
    pub aside: Option<unit::For>,
}

impl LoadSpec {
    pub fn new(argv: Vec<OsString>, stdout: PathBuf, stderr: PathBuf) -> LoadSpec {
        LoadSpec {
            argv,
            mode: None,
            stdout,
            stderr,
            owner: None,
            activate: Duration::from_secs(10),
            stale: Duration::from_secs(15),
            settle: Duration::from_secs(2),
            stop_signal: SIGINT,
            stop_bound: Duration::from_secs(3),
            keep: None,
            one: None,
            aside: None,
        }
    }
}

#[derive(Debug)]
pub enum LoadError {
    /// A scheduler stayed loaded past the wait for it to unregister.
    Busy(String),
    /// Another run holds sched_ext for its own arm: Who the kernel names as
    /// holding the lock that says so.
    Taken(Option<Holder>),
    /// The scheduler the box runs could not be set aside, and why.
    Unit(String),
    Spawn(io::Error),
    /// The scheduler never became sched_ext's: It exited or its bound passed.
    Failed { why: String, tail: String },
    Interrupted,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            LoadError::Busy(ops) => write!(f, "{ops} is still loaded and did not unregister"),
            LoadError::Taken(by) => {
                let who = by.as_ref().map(|by| format!(" (pid {})", by.pid)).unwrap_or_default();
                write!(f, "another PRISM run{who} holds sched_ext for its own arm, a scheduler it loaded or EEVDF: Two runs cannot each choose what sched_ext runs")
            }
            LoadError::Unit(why) => write!(f, "{why}"),
            LoadError::Spawn(e) => write!(f, "the scheduler did not start: {e}"),
            LoadError::Failed { why, .. } => write!(f, "the scheduler did not load: It {why}"),
            LoadError::Interrupted => write!(f, "interrupted while the scheduler loaded"),
        }
    }
}

/// A scheduler this process loaded. Dropping it stops it; `detach` leaves it
/// loaded past this process.
pub struct Loaded {
    child: Child,
    /// When its process started, before sched_ext named it.
    started: Instant,
    argv: Vec<OsString>,
    ops: String,
    mode: Option<String>,
    stdout: PathBuf,
    stderr: PathBuf,
    /// The unit that ran the box's own scheduler, started again at its stop.
    aside: Option<Aside>,
    /// Held until it is stopped or left for a later process.
    _one: Option<BoxLock>,
    /// Its stderr file, where that is not its stdout's too.
    scrap: Option<Scrap>,
}

/// A scheduler's stderr file, read for a load that failed and by nothing
/// after: It goes with the load however that ends, on a stop, on an exit of
/// PRISM's and after a kill, where its stdout is kept. A scheduler left
/// loaded past this process keeps it for the unload to remove.
struct Scrap(Option<Cleanup>);

impl Scrap {
    fn of(path: &Path) -> io::Result<Scrap> {
        let gone = path.to_path_buf();
        let cleanup = guard::register_with(Stage::Final, "scheduler stderr", &[Replay::Remove { path: gone.clone() }], move || {
            let _ = fs::remove_file(gone);
        })?;
        Ok(Scrap(Some(cleanup)))
    }

    fn keep(mut self) {
        if let Some(cleanup) = self.0.take() {
            drop(guard::take(cleanup));
        }
    }
}

impl Drop for Scrap {
    fn drop(&mut self) {
        if let Some(cleanup) = self.0.take() {
            guard::run(cleanup);
        }
    }
}

/// The lock a run holds while what sched_ext runs is its own choice, taken
/// without waiting: Held by another run, it refuses this one.
fn take_one(path: Option<&Path>) -> Result<Option<BoxLock>, LoadError> {
    let Some(path) = path else {
        return Ok(None);
    };
    match BoxLock::try_take(path, None) {
        Ok(Some(lock)) => Ok(Some(lock)),
        Ok(None) => Err(LoadError::Taken(boxlock::holder(path))),
        Err(e) => Err(LoadError::Spawn(io::Error::new(e.kind(), format!("the lock {}: {e}", path.display())))),
    }
}

fn shown(argv: &[OsString]) -> String {
    argv.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
}

fn describe(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited {code}"),
        (None, Some(sig)) => format!("ended by signal {sig}"),
        (None, None) => "ended".into(),
    }
}

/// What PRISM says of a scheduler's program another user could have changed.
const ONLY: &str = "PRISM loads a scheduler only from a file that no one but root or you could have changed";

/// The file a start of the command `argv` runs, where one is there to run:
/// The first word itself where it holds a slash, else the first of that
/// name that runs on PATH, as a start looks for it.
fn program_of<S: AsRef<OsStr>>(argv: &[S]) -> Option<PathBuf> {
    let named: &OsStr = argv.first()?.as_ref();
    let tried: Vec<PathBuf> = match named.as_encoded_bytes().contains(&b'/') {
        true => vec![PathBuf::from(named)],
        false => {
            let path = std::env::var_os("PATH").unwrap_or_else(|| "/bin:/usr/bin".into());
            std::env::split_paths(&path).map(|dir| dir.join(named)).collect()
        }
    };
    tried.into_iter().find(|file| tools::runs(file))
}

/// Why PRISM loads no scheduler from the command `argv`, for `owner`: None
/// where no one but root and that user could have changed what runs as its
/// program. A scheduler runs as root, so a file or a folder another user
/// can write is that user's way to it. A program that is nowhere is left
/// for the load to say.
pub fn program_refusal<S: AsRef<OsStr>>(argv: &[S], owner: Option<&User>) -> Option<String> {
    let why = user::changeable(&program_of(argv)?, owner)?;
    Some(format!("{why}: {ONLY}"))
}

/// Load the scheduler `spec` names: Set aside the unit that runs the box's
/// own or wait for one left loaded to unregister, as `spec` says, start it in
/// its own group under the exit guard's last stage, and wait for sched_ext to
/// name it. A scheduler that exits or never loads is stopped, and the error
/// carries the tail of its stderr. Where another run holds the lock `spec`
/// names, nothing is started, stopped or waited for: Its scheduler is not one
/// that will unregister, and the name sched_ext gives is not this load's.
/// Nothing is either where the command names no program that runs, or one
/// another user could have changed.
pub fn load(sx: &SchedExt, spec: LoadSpec) -> Result<Loaded, LoadError> {
    let Some(program) = program_of(&spec.argv) else {
        let named = spec.argv.first().map(|word| word.to_string_lossy()).unwrap_or_default();
        return Err(LoadError::Spawn(io::Error::new(io::ErrorKind::NotFound, format!("{named} names no program that runs"))));
    };
    if let Some(why) = user::changeable(&program, spec.owner.as_ref()) {
        return Err(LoadError::Spawn(io::Error::new(io::ErrorKind::PermissionDenied, format!("{why}: {ONLY}"))));
    }
    let one = take_one(spec.one.as_deref())?;
    let aside = match spec.aside {
        Some(what) => unit::set_aside(sx, what).map_err(LoadError::Unit)?,
        None => None,
    };
    if let Some(stale) = sx.ops() {
        log::warn(format!("{stale} is loaded; waiting for it to unregister"));
        if !sx.wait_unloaded(spec.stale) {
            return Err(LoadError::Busy(stale));
        }
        log::info(format!("{stale} unregistered"));
    }
    let owner = spec.owner.as_ref();
    let stdout = user::append_file(&spec.stdout, owner).map_err(LoadError::Spawn)?;
    let stderr = user::append_file(&spec.stderr, owner).map_err(LoadError::Spawn)?;
    let scrap = match spec.stderr != spec.stdout {
        true => Some(Scrap::of(&spec.stderr).map_err(LoadError::Spawn)?),
        false => None,
    };
    log::info(format!("starting: {}", shown(&spec.argv)));
    // The file that was asked after is the one that starts, whatever its
    // name would find by now.
    let words: Vec<OsString> = std::iter::once(program.into_os_string()).chain(spec.argv.iter().skip(1).cloned()).collect();
    let mut spawn = Spawn::new(&words)
        .stdout(Output::File(stdout))
        .stderr(Output::File(stderr))
        .stage(Stage::Scheduler)
        .stop_signal(spec.stop_signal)
        .stop_bound(spec.stop_bound);
    if let Some(fd) = spec.keep {
        spawn = spawn.keep(fd);
    }
    let mut child = spawn.start().map_err(LoadError::Spawn)?;
    let started = Instant::now();
    let mut ops = None;
    // The wait looks as sched_ext itself tells of a change.
    let ready = child.ready_as(&mut sx.changes(), spec.activate, || {
        ops = sx.ops();
        ops.is_some()
    });
    if let Err(not) = ready {
        let interrupted = matches!(not, NotReady::Interrupted);
        let why = not.to_string();
        child.stop();
        sx.wait_unloaded(Duration::from_secs(5));
        if interrupted {
            return Err(LoadError::Interrupted);
        }
        return Err(LoadError::Failed { why, tail: child::tail(&spec.stderr, 30) });
    }
    let ops = ops.unwrap_or_default();
    let mode = spec.mode.as_deref().map(|m| format!(" ({m})")).unwrap_or_default();
    log::info(format!("{ops} is loaded{mode}"));
    // An exit of PRISM's ends the settle, and whoever asked for the load
    // finds the exit at its next step.
    guard::pause(spec.settle);
    Ok(Loaded { child, started, argv: spec.argv, ops, mode: spec.mode, stdout: spec.stdout, stderr: spec.stderr, aside, _one: one, scrap })
}

/// The box held on EEVDF for a run's length: The lock a load takes, so no
/// other run loads a scheduler under it, and the unit that ran the box's own
/// scheduler set aside.
pub struct Eevdf {
    aside: Option<Aside>,
    _one: Option<BoxLock>,
}

/// Hold the box on EEVDF as an arm: Take the lock at `one`, as a load does,
/// and set aside the unit that runs the box's own scheduler. Nothing is
/// loaded.
pub fn eevdf(sx: &SchedExt, one: Option<&Path>) -> Result<Eevdf, LoadError> {
    let one = take_one(one)?;
    let aside = unit::set_aside(sx, unit::For::Arm).map_err(LoadError::Unit)?;
    Ok(Eevdf { aside, _one: one })
}

impl Eevdf {
    /// The unit set aside, where one ran the box's scheduler.
    pub fn unit(&self) -> Option<&str> {
        self.aside.as_ref().map(Aside::unit)
    }

    /// Start the unit again, then let the lock go: What dropping it does.
    pub fn end(self) {}
}

impl Loaded {
    pub fn ops(&self) -> &str {
        &self.ops
    }

    pub fn mode(&self) -> Option<&str> {
        self.mode.as_deref()
    }

    pub fn pid(&self) -> u32 {
        self.child.pid()
    }

    /// When its process started, before sched_ext named it.
    pub fn started(&self) -> Instant {
        self.started
    }

    pub fn stdout(&self) -> &Path {
        &self.stdout
    }


    /// The unit set aside for it, where one ran the box's scheduler.
    pub fn unit(&self) -> Option<&str> {
        self.aside.as_ref().map(Aside::unit)
    }

    /// What reads ready once its process has ended.
    pub fn end(&self) -> BorrowedFd<'_> {
        self.child.end()
    }

    /// Move its stdout file to `to` on the same filesystem: The scheduler
    /// keeps writing through the descriptor it holds.
    pub fn move_stdout(&mut self, to: &Path, owner: Option<&User>) -> io::Result<()> {
        if let Some(dir) = to.parent() {
            user::make_dirs(dir, owner)?;
        }
        fs::rename(&self.stdout, to)?;
        self.stdout = to.to_path_buf();
        Ok(())
    }

    /// Why it is no longer the scheduler it loaded as: None while it holds.
    /// Its process can live on after the kernel ejected it, so the kernel's
    /// own state is read, not only the process.
    pub fn ejected(&mut self, sx: &SchedExt) -> Option<String> {
        if let Some(status) = self.child.status() {
            return Some(format!("its process {}", describe(status)));
        }
        match sx.ops() {
            None => Some("fell through to EEVDF".into()),
            Some(name) if name != self.ops => {
                Some(format!("fell through to '{name}' (expected '{}')", self.ops))
            }
            Some(_) => None,
        }
    }

    /// Read the kernel's event counters while it is still loaded, stop it
    /// (its stop signal, then SIGKILL past its bound), give sched_ext
    /// `unload` to let it go and start the unit set aside for it.
    pub fn stop(mut self, sx: &SchedExt, unload: Duration) -> Unloaded {
        let events = if self.ejected(sx).is_none() { sx.events() } else { Vec::new() };
        let ended = self.child.stop();
        let ops = self.ops.clone();
        let unregistered = sx.wait_left(&ops, unload);
        if let Some(aside) = self.aside.take() {
            aside.back();
        }
        Unloaded { ops, sent: ended.sent, exit: Some(ended), events, unregistered }
    }

    /// The record that names it for an unload by a later process.
    pub fn record(&self) -> Record {
        let pid = self.child.pid();
        Record {
            pid,
            start: child::start_time(pid).unwrap_or(0),
            ops: self.ops.clone(),
            mode: self.mode.clone(),
            argv: self.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect(),
            stdout: self.stdout.clone(),
            stderr: self.stderr.clone(),
            unit: self.unit().map(String::from),
        }
    }

    /// Leave it loaded past this process, which no longer stops it: The
    /// unit set aside for it stays stopped, and the record names it for the
    /// unload to start.
    pub fn detach(mut self) -> Record {
        let record = self.record();
        if let Some(aside) = self.aside.take() {
            aside.leave();
        }
        if let Some(scrap) = self.scrap.take() {
            scrap.keep();
        }
        self.child.detach();
        record
    }
}

/// What taking a scheduler down did.
#[derive(Clone, Debug)]
pub struct Unloaded {
    pub ops: String,
    /// The last signal PRISM sent its group: None when it had ended first.
    pub sent: Option<i32>,
    /// How its process ended, when it was this process's child.
    pub exit: Option<Ended>,
    /// The kernel's event counters as they stood at the stop.
    pub events: Vec<(String, u64)>,
    /// Whether sched_ext let it go within the bound.
    pub unregistered: bool,
}

/// A scheduler loaded by one PRISM process and left for another to unload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Its pid, which is also its process group.
    pub pid: u32,
    /// Its start time in clock ticks since boot: A recycled pid shows another.
    pub start: u64,
    pub ops: String,
    pub mode: Option<String>,
    pub argv: Vec<String>,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
    /// The unit its load set aside, which its unload starts again.
    pub unit: Option<String>,
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

impl Record {
    /// One `key=value` line each, an argument per `arg` line.
    pub fn render(&self) -> String {
        let mut out = format!("pid={}\nstart={}\nops={}\n", self.pid, self.start, escape(&self.ops));
        if let Some(mode) = &self.mode {
            out.push_str(&format!("mode={}\n", escape(mode)));
        }
        out.push_str(&format!("stdout={}\n", escape(&self.stdout.to_string_lossy())));
        out.push_str(&format!("stderr={}\n", escape(&self.stderr.to_string_lossy())));
        if let Some(unit) = &self.unit {
            out.push_str(&format!("unit={}\n", escape(unit)));
        }
        for arg in &self.argv {
            out.push_str(&format!("arg={}\n", escape(arg)));
        }
        out
    }

    pub fn parse(text: &str) -> Option<Record> {
        let mut rec = Record {
            pid: 0,
            start: 0,
            ops: String::new(),
            mode: None,
            argv: Vec::new(),
            stdout: PathBuf::new(),
            stderr: PathBuf::new(),
            unit: None,
        };
        for line in text.lines() {
            let (key, value) = line.split_once('=')?;
            let value = unescape(value);
            match key {
                "pid" => rec.pid = value.parse().ok()?,
                "start" => rec.start = value.parse().ok()?,
                "ops" => rec.ops = value,
                "mode" => rec.mode = Some(value),
                "stdout" => rec.stdout = value.into(),
                "stderr" => rec.stderr = value.into(),
                "unit" => rec.unit = Some(value),
                "arg" => rec.argv.push(value),
                _ => return None,
            }
        }
        (rec.pid > 1 && !rec.ops.is_empty()).then_some(rec)
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, self.render())?;
        fs::rename(&tmp, path)
    }

    /// The record at `path`, None when there is none.
    pub fn read(path: &Path) -> io::Result<Option<Record>> {
        match fs::read_to_string(path) {
            Ok(text) => Record::parse(&text).map(Some).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a PRISM record", path.display()))
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether its pid is still the process PRISM loaded.
    pub fn alive(&self) -> bool {
        child::start_time(self.pid).is_some_and(|start| start == self.start)
    }
}

/// Take down the scheduler a record names: Its group gets SIGINT, then
/// SIGKILL past `stop_bound`, and sched_ext gets `unload` to let it go. A
/// record whose pid is gone, or is another process now, has no group
/// signalled. The unit its load set aside is started last, whether the
/// scheduler was still there to take down or had ended by itself.
pub fn unload(sx: &SchedExt, rec: &Record, stop_bound: Duration, unload: Duration) -> Unloaded {
    let alive = rec.alive();
    let holds = sx.ops().as_deref() == Some(rec.ops.as_str());
    let events = if alive && holds { sx.events() } else { Vec::new() };
    let sent = if alive { child::end_group(rec.pid, SIGINT, stop_bound).sent } else { None };
    let unregistered = sx.wait_left(&rec.ops, unload);
    if let Some(unit) = &rec.unit {
        unit::start(sx, unit, false);
    }
    Unloaded { ops: rec.ops.clone(), sent, exit: None, events, unregistered }
}
