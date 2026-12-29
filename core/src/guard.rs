//! The one exit path. Whatever a run changes on the box registers its undo
//! here, and every way out runs each undo once: A normal end, `exit`, a
//! panic that unwinds through the guard, and SIGINT, SIGTERM, SIGHUP or
//! SIGQUIT, after which the process dies by that signal. Undos run by stage:
//! Every child process first, then a scheduler the run loaded, then the
//! host's settings, then what must go last. Within a stage the newest runs
//! first. An undo may come with a first
//! step that waits on nothing, as a child's stop signal is: An exit takes
//! every first step of a stage ahead of that stage's undos, so everything
//! the stage ends is told to end at once and each undo waits on an end
//! already under way. A way out that runs nothing, SIGKILL or a crash, is
//! the journal's: An undo registered with what replays it is done by the
//! watcher the guard starts.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::process::CommandExt;
use std::panic::{self, AssertUnwindSafe};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::thread;
use std::time::Duration;

use crate::cgroup;
use crate::journal;
use crate::log;
use crate::sys::{self, SIGHUP, SIGINT, SIGQUIT, SIGTERM};

pub use crate::journal::Replay;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Processes a run started: Ended first, so nothing runs on a box being
    /// put back.
    Children,
    /// A sched_ext scheduler a run loaded: Unloaded once the run's processes
    /// are gone and ahead of the host's settings, as a bench unloads an arm
    /// before its width comes back. Its disable and CPU hotplug serialize on
    /// cpu_hotplug_lock, and the two together deadlocked 7.1.1 and later. A
    /// loaded scheduler can start out by itself at any moment and one that
    /// is gone cannot, so the stage ends only once the scheduler's cgroup
    /// holds nothing, however long that takes, and no CPU comes back while
    /// a disable runs. vm-matrix's narrow and flap phases run both cases in
    /// a guest, where a freeze costs nothing. On 7.3.9 under scx_panda an
    /// unload with half the CPUs offline ended clean and every CPU came
    /// back, and so did a disable with 132 writes to a CPU's online file
    /// run across it, one run of each. One run does not clear a race, so
    /// the order stays.
    Scheduler,
    /// Host settings a run changed, such as a CPU taken offline.
    Host,
    /// What may go only once the host is back as it was, such as the start
    /// of the scheduler the box ran before the run.
    Final,
}

pub(crate) const ORDER: [Stage; 4] = [Stage::Children, Stage::Scheduler, Stage::Host, Stage::Final];

impl Stage {
    /// The stage as the journal writes it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Stage::Children => "children",
            Stage::Scheduler => "scheduler",
            Stage::Host => "host",
            Stage::Final => "final",
        }
    }

    pub(crate) fn parse(name: &str) -> Option<Stage> {
        ORDER.into_iter().find(|stage| stage.name() == name)
    }
}

pub type Undo = Box<dyn FnOnce() + Send>;

/// What an exit does for an undo ahead of every undo of its stage, and
/// waits on nothing: The undo ends what this began. An undo taken back or
/// run by itself never had its first step run, and does the whole of it.
pub(crate) type First = Box<dyn FnOnce() + Send>;

struct Entry {
    id: u64,
    stage: Stage,
    label: String,
    first: Option<First>,
    undo: Undo,
}

struct State {
    exiting: bool,
    next: u64,
    entries: Vec<Entry>,
}

static STATE: Mutex<State> = Mutex::new(State { exiting: false, next: 1, entries: Vec::new() });
static RUNNING: Mutex<()> = Mutex::new(());
static INSTALLED: Once = Once::new();
static SIGNAL_WRITER: OnceLock<io::PipeWriter> = OnceLock::new();
/// A pipe that holds a byte from the moment an exit begins, and is never
/// read: Its read end is ready for every wait from then on.
static EXIT: OnceLock<Option<(io::PipeReader, io::PipeWriter)>> = OnceLock::new();
static ANNOUNCED: AtomicBool = AtomicBool::new(false);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A registered undo. Dropping the handle leaves the undo registered.
#[derive(Debug)]
pub struct Cleanup {
    id: u64,
}

/// Held by `main`: Dropping it runs every undo still registered.
pub struct Guard {
    _private: (),
}

impl Drop for Guard {
    fn drop(&mut self) {
        run_all();
    }
}

/// The oldest kernel PRISM runs on, 6.9: The first whose pidfd_send_signal
/// takes a process group, which every stop of a child's group goes through.
pub const KERNEL_FLOOR: (u32, u32) = (6, 9);

/// Whether PRISM runs on a kernel of `release`, as uname names it: One at
/// the floor or later. A release that names no version is refused with the
/// older ones.
pub fn kernel_supported(release: &str) -> Result<(), String> {
    let (major, minor) = KERNEL_FLOOR;
    let version = release.split_once('.').and_then(|(first, rest)| {
        let second: String = rest.chars().take_while(char::is_ascii_digit).collect();
        Some((first.parse::<u32>().ok()?, second.parse::<u32>().ok()?))
    });
    match version {
        Some(v) if v >= KERNEL_FLOOR => Ok(()),
        Some(_) => Err(format!(
            "PRISM supports Linux {major}.{minor} and later, and this kernel is {release}: A stop signals a child's group through the child's own descriptor, which it does not take"
        )),
        None => Err(format!("PRISM supports Linux {major}.{minor} and later, and this kernel's release, '{release}', names no version")),
    }
}

/// Open the journal, start its watcher and catch SIGINT, SIGTERM, SIGHUP and
/// SIGQUIT for the process. On the first signal, the interrupt line is
/// logged, every undo runs and the process dies by the signal. Later calls
/// install nothing more. A process on a kernel below the floor, one that
/// can make no cgroup where it stands and take no scope to make them in, or
/// one that can start no watcher, runs nothing and exits 2. A process
/// without root where its user owns no cgroup runs again from the start in
/// a scope of its own, so this is called before anything is started or
/// written. The watcher is this program started again, so its entry calls
/// `journal::stand_watch` before anything else.
pub fn install() -> Guard {
    INSTALLED.call_once(|| {
        let kernel = sys::kernel_release().map_err(|e| format!("the kernel names no release: {e}")).and_then(|r| kernel_supported(&r));
        if let Err(e) = kernel {
            log::error(e);
            std::process::exit(2);
        }
        if let Err(e) = cgroup::stand() {
            log::error(e);
            std::process::exit(2);
        }
        if let Err(e) = journal::start() {
            log::error(format!("PRISM runs nothing without its journal and watcher: {e}"));
            std::process::exit(2);
        }
        let (reader, writer) = match io::pipe() {
            Ok(pipe) => pipe,
            Err(e) => return log::warn(format!("the exit guard catches no signal: {e}")),
        };
        let fd = writer.as_raw_fd();
        if SIGNAL_WRITER.set(writer).is_err() {
            return;
        }
        match thread::Builder::new().name("prism-guard".into()).spawn(move || watch(reader)) {
            Ok(_) => sys::catch_into(fd, &[SIGINT, SIGTERM, SIGHUP, SIGQUIT]),
            Err(e) => log::warn(format!("the exit guard catches no signal: {e}")),
        }
    });
    Guard { _private: () }
}

fn watch(mut reader: io::PipeReader) {
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(1) => break,
            Ok(_) => return,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
    log::interrupted();
    run_all();
    sys::die_by(i32::from(byte[0]))
}

/// Make a change and register its undo as one step: `act` runs only while the
/// guard is not exiting, and an undo it returns is registered before any exit
/// can run. `act` must not call into the guard.
pub fn hold<T>(
    stage: Stage,
    label: &str,
    act: impl FnOnce() -> io::Result<(T, Undo)>,
) -> io::Result<(T, Cleanup)> {
    hold_with(stage, label, &[], act)
}

/// `hold`, for a change a PRISM that is killed would leave: `replay` is what
/// undoes it then, written to the journal before `act` runs and marked done
/// once the undo has run, or once an undo taken back is dropped. A change the
/// journal takes no record of is not made.
pub fn hold_with<T>(
    stage: Stage,
    label: &str,
    replay: &[Replay],
    act: impl FnOnce() -> io::Result<(T, Undo)>,
) -> io::Result<(T, Cleanup)> {
    enter(stage, label, replay, || act().map(|(value, undo)| (value, None, undo)))
}

/// `hold`, for a change whose undo comes with a first step.
pub(crate) fn hold_first<T>(
    stage: Stage,
    label: &str,
    act: impl FnOnce() -> io::Result<(T, First, Undo)>,
) -> io::Result<(T, Cleanup)> {
    enter(stage, label, &[], || act().map(|(value, first, undo)| (value, Some(first), undo)))
}

fn enter<T>(
    stage: Stage,
    label: &str,
    replay: &[Replay],
    act: impl FnOnce() -> io::Result<(T, Option<First>, Undo)>,
) -> io::Result<(T, Cleanup)> {
    let mut st = state();
    if st.exiting {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "PRISM is exiting"));
    }
    let record = journal::open(stage, label, replay)?;
    let (value, first, undo) = act()?;
    let undo: Undo = Box::new(move || {
        undo();
        drop(record);
    });
    let id = st.next;
    st.next += 1;
    st.entries.push(Entry { id, stage, label: label.to_string(), first, undo });
    Ok((value, Cleanup { id }))
}

pub fn register(stage: Stage, label: &str, undo: impl FnOnce() + Send + 'static) -> io::Result<Cleanup> {
    hold(stage, label, || Ok(((), Box::new(undo) as Undo))).map(|(_, c)| c)
}

/// `register`, with what undoes the change once PRISM is gone.
pub fn register_with(
    stage: Stage,
    label: &str,
    replay: &[Replay],
    undo: impl FnOnce() + Send + 'static,
) -> io::Result<Cleanup> {
    hold_with(stage, label, replay, || Ok(((), Box::new(undo) as Undo))).map(|(_, c)| c)
}

/// Take an undo back without running it: The caller undoes the change, and
/// the journal's record of it closes when the undo returned is dropped.
pub fn take(cleanup: Cleanup) -> Option<Undo> {
    let mut st = state();
    let at = st.entries.iter().position(|e| e.id == cleanup.id)?;
    Some(st.entries.remove(at).undo)
}

/// Run one undo now and drop it from the guard.
pub fn run(cleanup: Cleanup) {
    if let Some(undo) = take(cleanup) {
        undo();
    }
}

/// True once an exit has begun: A wait gives up and a new change is refused.
pub fn exiting() -> bool {
    state().exiting
}

/// Put the byte in the exit's pipe, once, where the pipe is made.
fn announce() {
    if let Some(Some((_, writer))) = EXIT.get()
        && !ANNOUNCED.swap(true, Ordering::SeqCst)
    {
        let _ = (&*writer).write(&[0]);
    }
}

/// A descriptor that reads ready from the moment an exit begins, for a wait
/// to watch beside whatever else it waits on, so the exit wakes it: None
/// where the process could make no pipe, and a wait then looks at `exiting`
/// between its own events.
pub fn exit_event() -> Option<BorrowedFd<'static>> {
    let event = EXIT.get_or_init(|| io::pipe().ok());
    // An exit that began before the pipe was made found none to write to.
    if exiting() {
        announce();
    }
    event.as_ref().map(|(reader, _)| reader.as_fd())
}

/// Wait out `length`, or until an exit begins: Whether the whole of it
/// passed.
pub fn pause(length: Duration) -> bool {
    let woken = exit_event().and_then(|event| sys::wait_on(&mut [sys::Watched::readable(event)], Some(length)).ok());
    match woken {
        Some(exit) => !exit,
        None => {
            thread::sleep(length);
            !exiting()
        }
    }
}

/// The registered undos, by stage and label, in the order an exit runs them.
pub fn pending() -> Vec<(Stage, String)> {
    let st = state();
    ORDER
        .iter()
        .flat_map(|&stage| {
            st.entries.iter().rev().filter(move |e| e.stage == stage).map(|e| (e.stage, e.label.clone()))
        })
        .collect()
}

fn run_all() {
    let _running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    let entries = {
        let mut st = state();
        st.exiting = true;
        std::mem::take(&mut st.entries)
    };
    announce();
    let mut entries: Vec<Option<Entry>> = entries.into_iter().map(Some).collect();
    for stage in ORDER {
        for entry in entries.iter_mut().rev().flatten().filter(|e| e.stage == stage) {
            if let Some(first) = entry.first.take()
                && panic::catch_unwind(AssertUnwindSafe(first)).is_err()
            {
                log::error(format!("cleanup '{}' panicked as it began", entry.label));
            }
        }
        for slot in entries.iter_mut().rev() {
            if slot.as_ref().is_some_and(|e| e.stage == stage) {
                let Entry { label, undo, .. } = slot.take().expect("checked above");
                if panic::catch_unwind(AssertUnwindSafe(undo)).is_err() {
                    log::error(format!("cleanup '{label}' panicked"));
                }
            }
        }
    }
    journal::finish();
}

/// The code an exit was given.
static CODE: OnceLock<i32> = OnceLock::new();

/// The code PRISM is ending with: None where it was not given one, as on a
/// signal.
pub(crate) fn code() -> Option<i32> {
    CODE.get().copied()
}

/// Run every undo, then exit with `code`.
pub fn exit(code: i32) -> ! {
    let _ = CODE.set(code);
    run_all();
    std::process::exit(code)
}

/// Become another program: Every undo runs and the journal closes with its
/// watcher waited for, as at an exit, and `cmd` then takes this process's
/// place, so nothing of this PRISM's is left under the program it became.
/// Returns only when `cmd` did not start.
pub fn exec(cmd: &mut Command) -> io::Error {
    run_all();
    cmd.exec()
}

/// Stop the calling thread for good: For a thread that finds PRISM exiting,
/// so it acts on nothing the guard is putting back. The guard ends the
/// process.
pub fn halt() -> ! {
    loop {
        thread::park();
    }
}

/// `halt`, where PRISM is exiting.
pub fn halt_if_exiting() {
    if exiting() {
        halt();
    }
}

/// Have the kernel end PRISM with SIGTERM when the process that started it
/// ends, so stopping a launcher stops the run under it.
pub fn stop_with_parent() -> io::Result<()> {
    let parent = std::os::unix::process::parent_id();
    sys::die_with_parent(SIGTERM)?;
    if std::os::unix::process::parent_id() != parent {
        sys::signal_self(SIGTERM);
    }
    Ok(())
}
