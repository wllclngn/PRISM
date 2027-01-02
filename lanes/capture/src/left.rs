//! What a run left behind, by two of montauk's readings of what is alive:
//! One as the run began and one as it ended. A process of the second that
//! the first does not hold began under the run. One of those that answers
//! to the box's first process or to a systemd answers to no program that
//! started it: It is a unit or a container the run asked a daemon for, or
//! it outlived a parent outside the group the run's command ran in, whose
//! members the command's stop ends. What a program that stood before the
//! run started is that program's, what PRISM started is PRISM's, and a unit
//! that stood before and stands again was started again and not left.
//!
//! What of a run crashed is the journal's to say: systemd keeps a record of
//! each process the kernel dumps core for, with the cgroup it ran in, which
//! for a run's is one of PRISM's own.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::time::{SystemTime, UNIX_EPOCH};

use prism_core::child::Spawn;
use prism_core::montauk::Words;
use serde::Deserialize;

/// The name of the program a box's first process is and a user's units run
/// under, which takes in what outlives its parent.
const MANAGER: &str = "systemd";
/// The process every kernel thread answers to.
const KTHREADD: u32 = 2;
/// The state of a process that has exited and whose end no parent has read.
const EXITED: &str = "Z";
/// What every record of a crash is filed under in the journal.
const CRASHED: &str = "MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1";

/// One process montauk reads alive.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Alive {
    pub pid: u32,
    /// The process it answers to.
    pub ppid: u32,
    /// The kernel's letter for what it does.
    pub state: String,
    /// Seconds since it started.
    pub age_s: f64,
    pub name: String,
    pub cmd: String,
}

#[derive(Deserialize)]
struct Listing {
    processes: Vec<Alive>,
}

/// Every process montauk reads alive now, but for the montauk that reads
/// them. A thread that finds PRISM exiting halts.
pub fn alive_now(montauk: &OsStr) -> Result<Vec<Alive>, String> {
    let out = Words::processes(montauk).answer(&[])?;
    let listing = serde_json::from_slice::<Listing>(&out.stdout).map_err(|e| format!("montauk --processes: {e}"))?;
    Ok(listing.processes.into_iter().filter(|p| p.pid != out.pid).collect())
}

/// One process a run left behind.
#[derive(Clone, Debug, PartialEq)]
pub struct LeftBehind {
    pub process: Alive,
    /// The name of what it answers to: None where that is not alive.
    pub under: Option<String>,
    /// How many more that began under the run stand below it.
    pub below: usize,
}

fn by_pid(rows: &[Alive]) -> BTreeMap<u32, &Alive> {
    rows.iter().map(|p| (p.pid, p)).collect()
}

/// Whether `pid` takes in what outlives its parent, among `rows`.
fn manages(rows: &BTreeMap<u32, &Alive>, pid: u32) -> bool {
    pid == 1 || rows.get(&pid).is_some_and(|p| p.name == MANAGER)
}

/// `of` and each process above it among `rows`, the nearest first. No chain
/// is longer than the rows are many, so one that a misread row closes on
/// itself ends.
fn above<'a>(rows: &'a BTreeMap<u32, &'a Alive>, of: &'a Alive) -> impl Iterator<Item = &'a Alive> {
    std::iter::successors(Some(of), move |p| rows.get(&p.ppid).copied()).take(rows.len())
}

/// What `after` holds that a run left behind, `before` read as it began:
/// Each process that began under the run and answers to the box's first
/// process, to a systemd or to nothing alive, in the order of their pids,
/// with how many more that began under the run stand below it. Left out
/// are a kernel thread, one that has exited, what stands below the process
/// `own`, which is PRISM's, what holds one of `waiting`, a run in the line
/// for the box, and one for each process like it, by name and command line,
/// that answered to such a manager before the run and is gone.
pub fn left_behind(before: &[Alive], after: &[Alive], own: u32, waiting: &[u32]) -> Vec<LeftBehind> {
    let (stood, stands) = (by_pid(before), by_pid(after));
    // A pid both readings hold is one process where it has aged.
    let began = |p: &Alive| stood.get(&p.pid).is_none_or(|was| p.age_s < was.age_s);
    // The highest process over one that began under the run as it did.
    let top = |p: &Alive| above(&stands, stands[&p.pid]).take_while(|p| began(p)).last();
    let mut tops: BTreeMap<u32, usize> = BTreeMap::new();
    for top in after.iter().filter_map(top) {
        *tops.entry(top.pid).or_default() += 1;
    }
    let waits: Vec<u32> = waiting.iter().filter_map(|pid| stands.get(pid)).filter_map(|p| top(p)).map(|top| top.pid).collect();
    let mut back: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for was in before.iter().filter(|was| manages(&stood, was.ppid) && stands.get(&was.pid).is_none_or(|now| began(now))) {
        *back.entry((was.name.as_str(), was.cmd.as_str())).or_default() += 1;
    }
    let mut left = Vec::new();
    for (pid, many) in tops {
        let top = stands[&pid];
        let parent = stands.get(&top.ppid).copied();
        let kernel = top.pid == KTHREADD || top.ppid == KTHREADD;
        let started = parent.is_some() && !manages(&stands, top.ppid);
        let ours = above(&stands, top).any(|p| p.pid == own);
        if kernel || top.state == EXITED || started || ours || waits.contains(&pid) {
            continue;
        }
        if let Some(like) = back.get_mut(&(top.name.as_str(), top.cmd.as_str())).filter(|like| **like > 0) {
            *like -= 1;
            continue;
        }
        left.push(LeftBehind { process: top.clone(), under: parent.map(|p| p.name.clone()), below: many - 1 });
    }
    left
}

/// One program a run started that ended by a signal the kernel dumps core
/// for.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Crash {
    #[serde(rename = "COREDUMP_PID")]
    pub pid: String,
    #[serde(rename = "COREDUMP_COMM")]
    pub name: String,
    #[serde(rename = "COREDUMP_SIGNAL_NAME")]
    pub signal: String,
    #[serde(rename = "COREDUMP_CGROUP")]
    cgroup: String,
}

/// What of the run whose PRISM is the process `own` crashed since `began`, by
/// the journal. A thread that finds PRISM exiting halts.
pub fn crashes(began: SystemTime, own: u32) -> Result<Vec<Crash>, String> {
    let since = began.duration_since(UNIX_EPOCH).map_or(0.0, |at| at.as_secs_f64());
    let words = ["journalctl", "--quiet", &format!("--since=@{since:.6}"), CRASHED, "--output=json", "--output-fields=COREDUMP_PID,COREDUMP_COMM,COREDUMP_SIGNAL_NAME,COREDUMP_CGROUP"];
    let out = Spawn::new(words).answer().map_err(|e| format!("journalctl did not run: {e}"))?;
    Ok(crashes_in(&String::from_utf8_lossy(&out.stdout), own))
}

/// The crashes of the run `own` among `records`, one a line as journalctl
/// writes them: Each ran in a cgroup PRISM made for that run.
pub fn crashes_in(records: &str, own: u32) -> Vec<Crash> {
    let of = format!("prism-{own}-");
    let crashes = records.lines().filter_map(|line| serde_json::from_str::<Crash>(line).ok());
    crashes.filter(|crash| crash.cgroup.split('/').any(|name| name.starts_with(&of))).collect()
}
