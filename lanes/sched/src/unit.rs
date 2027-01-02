//! The systemd unit that runs the box's own scheduler: Set aside for a run
//! that brings an arm of its own, and started again after it.

use std::ffi::OsString;
use std::time::Duration;

use prism_core::child::{Output, Spawn};
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::log;

use crate::sysfs::SchedExt;

/// How long a unit's scheduler gets to unregister after the unit's stop, and
/// to load after its start.
pub const UNIT_WAIT: Duration = Duration::from_secs(10);

/// What sets a unit aside, for the words of its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum For {
    Bench,
    Arm,
    Load,
}

impl For {
    /// When the unit starts again.
    fn back(self) -> &'static str {
        match self {
            For::Bench => "when the bench ends",
            For::Arm => "when the arm ends",
            For::Load => "at the unload",
        }
    }

    /// What to do once a scheduler no unit runs is stopped by hand.
    fn again(self) -> &'static str {
        match self {
            For::Bench => "run the bench",
            For::Arm => "run the arm",
            For::Load => "load",
        }
    }
}

/// A unit set aside, its start owed: Dropping it starts the unit, so the
/// unit is back before whatever its holder took first is let go, a lock
/// among it. Where the run ends still holding it, however it ends, the guard
/// starts the unit, and `leave` hands the start to a later process.
#[derive(Debug)]
pub struct Aside {
    unit: String,
    /// The start the guard holds, until this starts the unit or hands it on.
    cleanup: Option<Cleanup>,
}

impl Aside {
    pub fn unit(&self) -> &str {
        &self.unit
    }

    /// Start the unit now: What dropping it does.
    pub fn back(self) {}

    /// Leave the unit stopped past this process: Nothing here starts it, and
    /// its name is what a later process starts.
    pub fn leave(mut self) -> String {
        if let Some(cleanup) = self.cleanup.take() {
            drop(guard::take(cleanup));
        }
        std::mem::take(&mut self.unit)
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            guard::undo_now(cleanup);
        }
    }
}

/// `systemctl VERB UNIT`, logged. An undo's may run once PRISM is exiting;
/// any other halts the thread then.
fn systemctl(verb: &str, unit: &str, undo: bool) {
    let spawn = Spawn::new(["systemctl", verb, unit]).stdout(Output::Null).stderr(Output::Null);
    match if undo { spawn.run_in_undo() } else { spawn.run() } {
        Ok(ended) if ended.code == Some(0) => log::info(format!("systemctl {verb} {unit}: done")),
        Ok(ended) => log::warn(format!("systemctl {verb} {unit} {ended}")),
        Err(_) if !undo && guard::exiting() => guard::halt(),
        Err(e) => log::warn(format!("systemctl {verb} {unit} did not run: {e}")),
    }
}

fn unit_property(unit: &str, property: &str) -> String {
    let out = Spawn::new(["systemctl", "show", "-p", property, "--value", unit]).answer();
    out.map_or_else(|_| String::new(), |out| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Start `unit` and wait for sched_ext to name the scheduler it is named
/// after. Another scheduler on its way out is waited for first, since a unit
/// started while sched_ext still holds one cannot load its own.
pub fn put_back(sx: &SchedExt, unit: &str, undo: bool) {
    let ops = unit.strip_suffix(".service").unwrap_or(unit);
    if let Some(other) = sx.ops().filter(|now| now != ops)
        && !sx.wait_unloaded(UNIT_WAIT)
    {
        log::warn(format!("{other} is still loaded as {unit} starts"));
    }
    systemctl("start", unit, undo);
    if !sx.wait_loaded(ops, UNIT_WAIT) {
        log::warn(format!("{unit} started and {ops} is not loaded {}s on", UNIT_WAIT.as_secs()));
    }
}

/// Stop a scheduler PRISM did not load through the systemd unit named after
/// it, its start owed by what is handed back. The start waits for sched_ext
/// to name the scheduler again, so the run leaves the box as it found it and
/// a run after it finds the scheduler there to stop. None where sched_ext
/// holds no scheduler; a scheduler no running unit is named after is
/// refused, since nothing here could start it again.
pub fn set_aside(sx: &SchedExt, what: For) -> Result<Option<Aside>, String> {
    let Some(ops) = sx.ops() else {
        return Ok(None);
    };
    let unit = format!("{ops}.service");
    if unit_property(&unit, "LoadState") != "loaded" {
        return Err(format!("{ops} is loaded and no systemd unit {unit} runs it: stop it, then {}", what.again()));
    }
    if unit_property(&unit, "ActiveState") != "active" {
        return Err(format!("{ops} is loaded and {unit} is not what runs it: stop it, then {}", what.again()));
    }
    let (again, back) = (unit.clone(), sx.clone());
    // systemctl ends before the unit's scheduler has loaded, and the start
    // PRISM makes itself waits for sched_ext to name it: So does a replay's.
    let replay = [
        Replay::Run { argv: ["systemctl", "start", unit.as_str()].map(OsString::from).to_vec(), bound: UNIT_WAIT },
        Replay::Await { path: sx.ops_file(), value: ops.clone(), bound: UNIT_WAIT },
    ];
    let cleanup = guard::register_with(Stage::Final, &format!("start {unit}"), &replay, move || put_back(&back, &again, true))
        .map_err(|e| format!("{unit}: {e}"))?;
    let aside = Aside { unit, cleanup: Some(cleanup) };
    log::info(format!("{ops} is loaded: stopping {}, which starts again {}", aside.unit, what.back()));
    systemctl("stop", &aside.unit, false);
    if !sx.wait_unloaded(UNIT_WAIT) {
        // Dropped here, the unit is started again before the refusal is told.
        return Err(format!("{} stopped and {ops} is still loaded", aside.unit));
    }
    Ok(Some(aside))
}
