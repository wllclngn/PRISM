//! One step run to its end, and what its end says. A step is a child like
//! any other of PRISM's: In a process group and a cgroup of its own, so its
//! limit ends it and all it started, and so does any way out of PRISM's
//! own. What it prints goes to a file of its own that opens with the
//! command, and no line of it is read: The exit code is the whole answer.

use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use prism_core::boxlock::{self, BoxLock, Queued};
use prism_core::child::{self, Ended, Laid, Output, Spawn};
use prism_core::guard;
use prism_core::log;
use prism_core::tools::quote;
use prism_core::user::{self, User};

use crate::file::{Project, Scratch, Step, timed};

/// How long a step told to stop has to put back what it changed, a guest or
/// a scheduler of its own among it, ahead of SIGKILL.
const STOP: Duration = Duration::from_secs(30);

/// What a step's end says of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// It passed with something to look at.
    Warn,
    /// It did not run: By its own word, for a lack of the box's or since a
    /// step it is after did not pass.
    Skip,
    /// It ran and said no: The project's to read.
    Fail,
    /// It never got to answer, its time run out, ended by a signal or not
    /// started: The box's or the file's to read.
    Error,
    /// A bench or a held step, which runs only where it is named.
    Held,
}

impl Verdict {
    /// Whether what is after the step can run.
    pub fn passed(self) -> bool {
        matches!(self, Verdict::Pass | Verdict::Warn)
    }

    /// Whether the run fails for it.
    pub fn failed(self) -> bool {
        matches!(self, Verdict::Fail | Verdict::Error)
    }

    /// The step ran, whatever it said.
    pub fn ran(self) -> bool {
        self.passed() || self.failed()
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(match self {
            Verdict::Pass => "PASS",
            Verdict::Warn => "WARN",
            Verdict::Skip => "SKIP",
            Verdict::Fail => "FAIL",
            Verdict::Error => "ERROR",
            Verdict::Held => "HELD",
        })
    }
}

/// How a step's run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Exited(Ended),
    /// Its limit passed, and PRISM ended it.
    TimedOut(Ended),
    /// It did not start, or PRISM stopped it, and why.
    Unanswered(String),
}

/// A step's run: How it ended, how long it took, and how long it stood in
/// the line for the box beside that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    pub end: End,
    pub took: Duration,
    pub waited: Duration,
}

/// How the run stands to the box as a step starts.
#[derive(Clone, Copy)]
pub enum Stand<'a> {
    /// The run holds it for the step: A process of the step's that waits on
    /// that hold would wait with no end. The step is stopped, and its end
    /// says which word of the file leaves the box to it.
    Holds(&'a BoxLock),
    /// The step takes it itself, by the lock at this path: What it waits for
    /// it is no part of its limit.
    Leaves(&'a Path),
}

/// What `ran` says of `step`, and why where that is no plain pass.
pub fn verdict(step: &Step, ran: &Ran) -> (Verdict, String) {
    let ended = match &ran.end {
        End::Exited(ended) => ended,
        End::TimedOut(_) => return (Verdict::Error, format!("past its limit of {}", timed(step.limit))),
        End::Unanswered(why) => return (Verdict::Error, why.clone()),
    };
    match ended.code {
        Some(0) => (Verdict::Pass, String::new()),
        Some(code) if step.warn.contains(&code) => (Verdict::Warn, format!("exited {code}")),
        Some(code) if step.skip.contains(&code) => (Verdict::Skip, format!("exited {code}, its own word that it did not run")),
        Some(code) => (Verdict::Fail, format!("exited {code}")),
        None => (Verdict::Error, ended.to_string()),
    }
}

/// The command as a person types it in the project's folder, each word
/// quoted where a shell would read it.
pub fn typed(project: &Project, step: &Step) -> String {
    let env = project.env.iter().filter(|(name, _)| !step.env.iter().any(|(own, _)| own == name)).chain(&step.env);
    env.map(|(name, value)| format!("{name}={}", quote(value))).chain(step.run.iter().map(|word| quote(word))).collect::<Vec<_>>().join(" ")
}

/// What a run hands a step beside its own words.
#[derive(Clone, Copy, Default)]
pub struct Given<'a> {
    /// What it has of its own, each variable with the folder it names.
    pub own: &'a [(&'static str, PathBuf)],
    /// What it finds laid over the box's own files.
    pub laid: &'a [Laid],
    /// How the run stands to the box, where the step has to do with it.
    pub stand: Option<Stand<'a>>,
    /// What it starts through: A program that becomes the words after its
    /// own.
    pub through: Option<&'a Path>,
}

/// Run `step` of `project` as `me` to its end or its limit, what it prints
/// going to `log`.
pub fn run_step(project: &Project, step: &Step, me: &User, log: &Path, given: &Given) -> Ran {
    let start = Instant::now();
    let mut waited = Duration::ZERO;
    let end = begun(project, step, me, log, given).and_then(|spawn| ended(spawn, step, me, given.stand, start, &mut waited)).unwrap_or_else(|e| {
        // A start refused since PRISM is on its way out is no word on the
        // step: The guard ends the process.
        guard::halt_if_exiting();
        End::Unanswered(format!("did not start: {e}"))
    });
    Ran { end, took: start.elapsed().saturating_sub(waited), waited }
}

/// The step's command as it starts, its file open with the command in it.
fn begun(project: &Project, step: &Step, me: &User, log: &Path, given: &Given) -> io::Result<Spawn> {
    let mut file = user::new_file(log, Some(me))?;
    writeln!(file, "$ cd {} && {}\n", quote(&project.root.to_string_lossy()), typed(project, step))?;
    let words = given.through.map(Path::as_os_str).into_iter().chain(step.run.iter().map(OsStr::new));
    let mut spawn = Spawn::new(words).as_user(me).cwd(&project.root).laid(given.laid).stop_bound(STOP);
    if step.scratch == Scratch::All {
        spawn = spawn.bare();
    }
    for (name, value) in project.env.iter().chain(&step.env) {
        spawn = spawn.env(name, value);
    }
    for (name, dir) in given.own {
        spawn = spawn.env(name, dir);
    }
    Ok(spawn.stdout(Output::File(file.try_clone()?)).stderr(Output::File(file)))
}

/// The step's end, what it stood in the line for the box laid in `waited`.
fn ended(spawn: Spawn, step: &Step, me: &User, stand: Option<Stand>, start: Instant, waited: &mut Duration) -> io::Result<End> {
    // The lock's file is watched from ahead of the step's start, so no open
    // the step makes of it goes untold.
    let (mut waiting, mut queued) = match stand {
        Some(Stand::Holds(lock)) => (Some(lock.waiting()), None),
        Some(Stand::Leaves(path)) => (None, Some((Queued::at(path, Some(me))?, path))),
        None => (None, None),
    };
    let mut child = spawn.start()?;
    while child.running() {
        guard::halt_if_exiting();
        if let Some((queued, path)) = queued.as_mut() {
            match queued.look(|| child.members()) {
                Some(true) => log::info(format!("the step waits for the box, held by {}", boxlock::holder(path).map_or_else(|| "another run".into(), |by| by.said()))),
                Some(false) => log::info(format!("the step has the box after {:.0} s in the line", queued.waited().as_secs_f64())),
                None => {}
            }
            *waited = queued.waited();
        }
        let Some(mut wait) = step.limit.checked_sub(start.elapsed().saturating_sub(*waited)).filter(|left| !left.is_zero()) else {
            return Ok(End::TimedOut(child.stop()));
        };
        if let Some(waiting) = waiting.as_mut() {
            if let Some(pid) = waiting.among(|| child.members()) {
                let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                child.stop();
                return Ok(End::Unanswered(format!(
                    "stopped, since {} (pid {pid}), which it started, waits on the box this run holds for the step and would with no end: box = \"wait\" leaves the box to the step",
                    name.trim()
                )));
            }
            wait = wait.min(waiting.ask());
        }
        wait = queued.as_ref().map_or(wait, |(queued, _)| wait.min(queued.ask()));
        let event = waiting.as_ref().and_then(|waiting| waiting.event()).or_else(|| queued.as_ref().and_then(|(queued, _)| queued.event()));
        child::wait_any([&child], event.as_slice(), wait);
    }
    guard::halt_if_exiting();
    child.wait().map(End::Exited)
}
