//! A kernel's boot: A guest whose file names a kernel is started as it is,
//! and nothing reaches into it. QEMU starts stopped with its monitor on a
//! socket PRISM holds, each vCPU is held on a host CPU of its own where the
//! file asks, and the guest runs until QEMU ends, the file's bound passes or
//! no port's file has grown for the seconds the file names. Each of those is
//! an event the wait is woken by: QEMU's end, the monitor's word and the
//! kernel's word of a write, with no clock asked between them. How the boot
//! ended is one word, and clean-exit alone holds: QEMU exits 0 for a guest
//! that panicked and reset as for one that powered itself off, and its
//! monitor's word tells the two apart.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use prism_core::child::{Child, Ended, NotReady, Output, Spawn};
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::user::{self, User};
use prism_core::{Writes, affinity, log};
use serde_json::Value;

use crate::boot::{self, Fault, GIB, Places, STOP};
use crate::guest::{self, Guest, Kernel, KernelBoot};
use crate::reason;

/// How long QEMU's monitor gets to say one thing.
const ANSWER: Duration = Duration::from_secs(20);

/// The word for a guest that powered itself off: The one end that holds.
pub const CLEAN: &str = "clean-exit";
/// The word for a guest stopped past the file's bound.
pub const TIMEOUT: &str = "timeout";
/// The word for a guest stopped as frozen: No port's file grew for the
/// seconds the file names, its console having started.
pub const STALL: &str = "stall";

/// How a kernel's boot ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Reaped {
    /// The one word for its end. clean-exit: The guest powered itself off.
    /// A word of QEMU's own, such as guest-reset or guest-panic: QEMU
    /// exited 0 on that, and not on a power-off. qemu-rcN: QEMU exited N,
    /// or died by the signal N names where it is negative. timeout and
    /// stall: PRISM stopped it.
    pub reason: String,
    /// Seconds from QEMU's launch to that end.
    pub seconds: f64,
    /// The run's folder: The console, each port, QEMU's own output and the
    /// word.
    pub folder: PathBuf,
    /// QEMU's command line, as it was started.
    pub qemu: Vec<String>,
}

impl Reaped {
    /// The guest powered itself off within its bound.
    pub fn held(&self) -> bool {
        self.reason == CLEAN
    }
}

/// What this box lacks to boot `g`'s kernel, each lack with its fix, so one
/// pass says all of them: Empty where it lacks nothing, and for a guest that
/// boots an image.
pub fn lacks(g: &Guest, places: &Places, me: &User) -> Vec<String> {
    lacks_of(g, places, me, true)
}

/// As lacks, for a guest whose kernel and initramfs are still to be built:
/// What the box lacks for its machine, its disks and its tools alone.
pub fn lacks_unbuilt(g: &Guest, places: &Places, me: &User) -> Vec<String> {
    lacks_of(g, places, me, false)
}

fn lacks_of(g: &Guest, places: &Places, me: &User, built: bool) -> Vec<String> {
    let Some(kernel) = &g.kernel else { return Vec::new() };
    let mut tools = vec![("qemu-system-x86_64", "qemu-system-x86")];
    tools.extend((!g.disks.is_empty()).then_some(("qemu-img", "qemu-img")));
    for made in g.disks.iter().filter_map(|disk| guest::mkfs(&disk.fs)) {
        if !tools.contains(&(made.tool, made.package)) {
            tools.push((made.tool, made.package));
        }
    }
    let mut lacks: Vec<String> = tools.into_iter().filter_map(|(tool, package)| boot::off_path(tool, package)).collect();
    lacks.extend(boot::machine_lacks(g, me));
    for (what, path) in [("kernel", Some(&kernel.image)), ("initramfs", kernel.initramfs.as_ref())].into_iter().filter(|_| built) {
        // Opened, as QEMU will open it: A file under a folder the user does
        // not enter is as far away as one that is not there.
        match path.map(|path| (path, fs::File::open(path).and_then(|file| file.metadata()))) {
            Some((path, Ok(meta))) if !meta.is_file() => lacks.push(format!("the {what} {} is no file", path.display())),
            Some((path, Err(e))) => lacks.push(format!("the {what} {} cannot be read: {}", path.display(), reason(&e))),
            _ => {}
        }
    }
    let wanted = g.disks.iter().fold(0u64, |sum, disk| sum.saturating_add(guest::memory_bytes(&disk.size)));
    if wanted > 0
        && let Some(free) = boot::free_under(&places.cache, me).filter(|free| *free < wanted)
    {
        lacks.push(format!(
            "{:.1} GiB is free under {}, and the run's disks take {:.1}: Free the rest",
            free as f64 / GIB as f64,
            places.cache.display(),
            wanted as f64 / GIB as f64
        ));
    }
    if g.machine.pin {
        let cpus = usize::try_from(g.machine.cpus).unwrap_or(usize::MAX);
        match affinity::own_cpus() {
            Ok(own) if own.len() < cpus => lacks.push(format!(
                "[machine] pin holds each of the guest's {cpus} CPUs on a host CPU of its own, and PRISM may run on {}: Give the guest that many or fewer",
                own.len()
            )),
            Ok(_) => {}
            Err(e) => lacks.push(format!("[machine] pin holds each of the guest's CPUs on one PRISM may run on, and those are not read: {}", reason(&e))),
        }
    }
    lacks
}

/// The box held to what a boot of `g`'s kernel asks of it, before anything
/// is made or started.
pub fn able(g: &Guest, places: &Places, me: &User) -> Result<(), Fault> {
    let lacks = lacks(g, places, me);
    match lacks.is_empty() {
        true => Ok(()),
        false => Err(Fault::Setup(format!("this box cannot boot {}:\n{}", g.name, lacks.join("\n")))),
    }
}

/// QEMU's monitor, in QMP: One JSON document a line, each way, over a socket
/// that is never waited on by a read of its own.
struct Monitor {
    stream: UnixStream,
    unread: Vec<u8>,
    /// Why the guest shut down, as the last SHUTDOWN event says.
    shutdown: Option<String>,
    /// QEMU still holds its end.
    open: bool,
}

impl Monitor {
    fn over(stream: UnixStream) -> io::Result<Monitor> {
        stream.set_nonblocking(true)?;
        Ok(Monitor { stream, unread: Vec::new(), shutdown: None, open: true })
    }

    /// Take in what QEMU has written so far.
    fn take(&mut self) {
        let mut chunk = [0u8; 4096];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => self.open = false,
                Ok(n) => {
                    self.unread.extend_from_slice(&chunk[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => self.open = false,
            }
            return;
        }
    }

    /// The next whole document taken in, a shutdown's reason noted as it
    /// passes.
    fn document(&mut self) -> Option<Value> {
        loop {
            let end = self.unread.iter().position(|byte| *byte == b'\n')?;
            let line: Vec<u8> = self.unread.drain(..=end).collect();
            let Ok(document) = serde_json::from_slice::<Value>(&line) else { continue };
            if document.get("event").and_then(Value::as_str) == Some("SHUTDOWN") {
                self.shutdown = document.pointer("/data/reason").and_then(Value::as_str).map(String::from);
            }
            return Some(document);
        }
    }

    /// Note every event QEMU has written so far.
    fn noted(&mut self) {
        self.take();
        while self.document().is_some() {}
    }

    /// The next document, `awaited` being what it is waited for as: QEMU's
    /// end first, or nothing said within the monitor's bound, is why the
    /// guest never ran.
    fn next(&mut self, qemu: &mut Child, awaited: &str) -> Result<Value, Fault> {
        let start = Instant::now();
        loop {
            if let Some(document) = self.document() {
                return Ok(document);
            }
            if !self.open {
                // The monitor closed with nothing said on it: QEMU is ending,
                // and gets the moment its own end takes, so that end is not
                // told as a stop.
                qemu.ended_within(STOP);
                let tail = qemu.tail(30);
                let ended = qemu.stop();
                guard::halt_if_exiting();
                return Err(Fault::Failed(format!("QEMU {ended} before the guest ran{}", boot::last(&tail))));
            }
            match qemu.ready_on(self.stream.as_fd(), ANSWER.saturating_sub(start.elapsed())) {
                Ok(()) => self.take(),
                Err(NotReady::Interrupted) => guard::halt(),
                Err(NotReady::Exited { ended, tail }) => return Err(Fault::Failed(format!("QEMU {ended} before the guest ran{}", boot::last(&tail)))),
                Err(NotReady::Timeout { .. }) => return Err(Fault::Failed(format!("QEMU's monitor gave no {awaited} within {} s", ANSWER.as_secs()))),
            }
        }
    }

    /// What QEMU answers `command` with, the events ahead of the answer
    /// noted.
    fn ask(&mut self, qemu: &mut Child, command: &str) -> Result<Value, Fault> {
        let line = format!("{}\n", serde_json::json!({ "execute": command }));
        self.stream.write_all(line.as_bytes()).map_err(|e| Fault::Failed(format!("QEMU's monitor did not take {command}: {}", reason(&e))))?;
        loop {
            let mut document = self.next(qemu, &format!("answer to {command}"))?;
            if let Some(answer) = document.get_mut("return") {
                return Ok(answer.take());
            }
            if let Some(error) = document.get("error") {
                let why = error.get("desc").and_then(Value::as_str).unwrap_or("with no reason given");
                return Err(Fault::Failed(format!("QEMU's monitor refused {command}: {why}")));
            }
        }
    }
}

/// The machine QEMU holds stopped, set running: Its monitor greeted, each
/// vCPU's thread held on a host CPU of its own where `g` asks, in the order
/// of the CPUs PRISM may run on, and only then the guest's first instruction.
fn started(qemu: &mut Child, monitor: &mut Monitor, g: &Guest) -> Result<(), Fault> {
    let greeting = monitor.next(qemu, "greeting")?;
    if greeting.get("QMP").is_none() {
        return Err(Fault::Failed(format!("QEMU's monitor opened with {greeting}, which is no greeting")));
    }
    monitor.ask(qemu, "qmp_capabilities")?;
    if g.machine.pin {
        let said = monitor.ask(qemu, "query-cpus-fast")?;
        let thread = |cpu: &Value| Some((cpu.get("cpu-index")?.as_u64()?, u32::try_from(cpu.get("thread-id")?.as_u64()?).ok()?));
        let threads: Vec<(u64, u32)> = said.as_array().into_iter().flatten().filter_map(thread).collect();
        if i64::try_from(threads.len()).ok() != Some(g.machine.cpus) {
            return Err(Fault::Failed(format!("QEMU's monitor names {} vCPU threads, and the guest has {} CPUs", threads.len(), g.machine.cpus)));
        }
        let own = affinity::own_cpus().map_err(|e| Fault::Failed(format!("the CPUs PRISM may run on are not read: {}", reason(&e))))?;
        let mut held = Vec::with_capacity(threads.len());
        for (index, tid) in threads {
            let cpu = usize::try_from(index).ok().and_then(|at| own.get(at)).copied();
            let cpu = cpu.ok_or_else(|| Fault::Failed(format!("vCPU {index} has no host CPU of its own: PRISM may run on {}", own.len())))?;
            affinity::hold(tid, cpu).map_err(|e| Fault::Failed(format!("vCPU {index} is not held on CPU {cpu}: {}", reason(&e))))?;
            held.push(format!("{index} on {cpu}"));
        }
        log::info(format!("each vCPU held on a host CPU of its own: {}", held.join(", ")));
    }
    monitor.ask(qemu, "cont").map(|_| ())
}

/// The word for an end of QEMU's own: `shutdown` is why the guest shut down,
/// where its monitor said.
fn word(ended: &Ended, shutdown: Option<&str>) -> String {
    match (ended.code, shutdown) {
        (Some(0), Some("guest-shutdown")) => CLEAN.into(),
        (Some(0), Some(other)) => other.into(),
        (Some(code), _) => format!("qemu-rc{code}"),
        (None, _) => format!("qemu-rc-{}", ended.signal.unwrap_or(0)),
    }
}

/// The disks a run of `g` is given, each made afresh beside the guest's
/// provisions with the file system its file names, and what removes them.
fn disks(g: &Guest, places: &Places, me: &User) -> Result<(Vec<PathBuf>, Option<Cleanup>), Fault> {
    if g.disks.is_empty() {
        return Ok((Vec::new(), None));
    }
    let dir = places.of(g);
    user::make_dirs(&dir, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", dir.display(), reason(&e))))?;
    let files: Vec<PathBuf> = g.disks.iter().map(|disk| dir.join(format!("{}.raw", disk.name))).collect();
    let mut remove: Vec<OsString> = vec!["rm".into(), "-f".into()];
    remove.extend(files.iter().map(|file| file.clone().into_os_string()));
    let gone = files.clone();
    let undo = move || {
        for file in &gone {
            let _ = fs::remove_file(file);
        }
    };
    let cleanup = guard::register_with(Stage::Host, "the run's disks", &[Replay::Run { argv: remove, bound: STOP }], undo)
        .map_err(|e| boot::unstarted("the run", &e))?;
    let made = g.disks.iter().zip(&files).try_for_each(|(disk, file)| {
        let _ = fs::remove_file(file);
        let create: [&OsStr; 9] = [
            "qemu-img".as_ref(),
            "create".as_ref(),
            "-q".as_ref(),
            "-f".as_ref(),
            "raw".as_ref(),
            "-o".as_ref(),
            "preallocation=falloc".as_ref(),
            file.as_os_str(),
            disk.size.as_ref(),
        ];
        boot::host(&create, me)?;
        match guest::mkfs(&disk.fs) {
            Some(made) => {
                let words: Vec<&OsStr> = std::iter::once(made.tool).chain(made.words.iter().copied()).map(OsStr::new).chain([file.as_os_str()]).collect();
                boot::host(&words, me)
            }
            None => Ok(()),
        }
    });
    match made {
        Ok(()) => Ok((files, Some(cleanup))),
        Err(e) => {
            guard::undo_now(cleanup);
            Err(e)
        }
    }
}

/// When the guest last wrote to one of its streams, where that is within
/// `stall` of now. A stream takes a write for every buffer of a capture, so
/// no watch stands on its file: Its last write is read at the one moment it
/// matters, as a guest quiet everywhere else would be called frozen.
fn streamed(g: &Guest, stall: Duration) -> Option<Instant> {
    let last = g.machine.streams.iter().filter_map(|(_, file)| fs::metadata(file).ok()?.modified().ok()).max()?;
    let ago = last.elapsed().unwrap_or_default();
    if ago < stall { Instant::now().checked_sub(ago) } else { None }
}

/// QEMU started on `g`'s kernel and waited out: How its run ended, the
/// seconds from its launch and the words it was started with.
fn booted(g: &Guest, kernel: &Kernel, me: &User, disks: &[PathBuf], folder: &Path, mut writes: Writes) -> Result<(String, f64, Vec<String>), Fault> {
    let unheard = |e: io::Error| Fault::Setup(format!("no socket for QEMU's monitor: {e}"));
    let (ours, theirs) = UnixStream::pair().map_err(unheard)?;
    let theirs = OwnedFd::from(theirs);
    let mut monitor = Monitor::over(ours).map_err(unheard)?;
    let argv = g.kernel_qemu(kernel, &KernelBoot { disks, folder, monitor_fd: theirs.as_raw_fd() });
    let words: Vec<String> = argv.iter().map(|word| word.to_string_lossy().into_owned()).collect();
    log::debug(words.join(" "));
    let own = folder.join(guest::QEMU_LOG);
    let start = Instant::now();
    let mut qemu = Spawn::new(&argv)
        .as_user(me)
        .keep(theirs)
        .stdout(Output::Path(own.clone()))
        .stderr(Output::Path(own))
        .stop_bound(STOP)
        .start()
        .map_err(|e| boot::unstarted("QEMU", &e))?;
    if let Err(e) = started(&mut qemu, &mut monitor, g) {
        qemu.stop();
        guard::halt_if_exiting();
        return Err(e);
    }
    let console = folder.join(guest::CONSOLE);
    log::info(format!("the guest runs, its console {}", console.display()));
    let bound = Duration::from_secs(g.run.bound.unsigned_abs());
    let stall = (g.run.stall > 0).then(|| Duration::from_secs(g.run.stall.unsigned_abs()));
    let mut wrote = Instant::now();
    let mut speaks = false;
    let stopped = loop {
        // A guest is frozen only once its console has started: Until then
        // the bound alone ends the wait.
        let left = bound.saturating_sub(start.elapsed());
        let quiet = stall.filter(|_| speaks).map(|stall| stall.saturating_sub(wrote.elapsed())).filter(|quiet| *quiet < left);
        let woke = {
            let mut events = vec![writes.event()];
            events.extend(monitor.open.then(|| monitor.stream.as_fd()));
            qemu.ready_on_any(&events, quiet.unwrap_or(left))
        };
        match woke {
            Ok(ready) => {
                if ready[0] && writes.take() {
                    wrote = Instant::now();
                    speaks = speaks || fs::metadata(&console).is_ok_and(|meta| meta.len() > 0);
                }
                if ready.get(1) == Some(&true) {
                    monitor.noted();
                }
            }
            Err(NotReady::Interrupted) => guard::halt(),
            Err(NotReady::Exited { .. }) => break None,
            // A write the kernel told of as the clock ran out is a write.
            Err(NotReady::Timeout { .. }) if quiet.is_some() && writes.take() => wrote = Instant::now(),
            Err(NotReady::Timeout { .. }) => match stall.filter(|_| quiet.is_some()).and_then(|stall| streamed(g, stall)) {
                Some(last) => wrote = last,
                None => break Some(if quiet.is_some() { STALL } else { TIMEOUT }),
            },
        }
    };
    let seconds = start.elapsed().as_secs_f64();
    let reason = match stopped {
        Some(word) => {
            qemu.stop();
            guard::halt_if_exiting();
            word.to_string()
        }
        None => {
            let ended = qemu.stop();
            // QEMU has ended, so what it wrote is all there to read.
            monitor.noted();
            word(&ended, monitor.shutdown.as_deref())
        }
    };
    Ok((reason, seconds, words))
}

/// Boot `g`'s kernel and wait its run out. The console, each port and each
/// channel is a file of the run's folder, there and empty before QEMU
/// starts; each disk is made for the run and removed with it; and the word
/// for how the boot ended is written beside them, with the seconds it took.
/// An error is a boot whose guest never ran.
pub fn run(g: &Guest, places: &Places, me: &User, out: Option<&Path>) -> Result<Reaped, Fault> {
    let Some(kernel) = &g.kernel else {
        return Err(Fault::Setup(format!("{} boots an image, and this is the boot of a kernel", g.name)));
    };
    able(g, places, me)?;
    log::info(format!("GUEST: {}, kernel {}", g.name, kernel.image.display()));
    let unmade = |path: &Path, e: &io::Error| Fault::Setup(format!("{}: {}", path.display(), reason(e)));
    let folder = out.map_or_else(|| places.tmp.join(&g.name).join(log::stamp()), Path::to_path_buf);
    user::make_dirs(&folder, Some(me)).map_err(|e| unmade(&folder, &e))?;
    let folder = fs::canonicalize(&folder).unwrap_or(folder);
    log::info(format!("FOLDER: {}", folder.display()));
    for own in [guest::QEMU_LOG, guest::REAP] {
        let _ = fs::remove_file(folder.join(own));
    }
    // Each file the guest is heard on is there and empty ahead of QEMU, so
    // the watch on it stands before a word is written.
    let heard: Vec<PathBuf> = g.written().into_iter().map(|file| folder.join(file)).collect();
    for file in &heard {
        let _ = fs::remove_file(file);
        user::new_file(file, Some(me)).map_err(|e| unmade(file, &e))?;
    }
    let paths: Vec<&Path> = heard.iter().map(PathBuf::as_path).collect();
    let writes = Writes::to(&paths).map_err(|e| Fault::Setup(format!("no watch on what the guest writes: {e}")))?;
    let (disks, cleanup) = disks(g, places, me)?;
    log::section(&g.name, "boot");
    let ended = booted(g, kernel, me, &disks, &folder, writes);
    if let Some(cleanup) = cleanup {
        guard::undo_now(cleanup);
    }
    let (reason_word, seconds, qemu) = ended?;
    let said = folder.join(guest::REAP);
    if let Err(e) = fs::write(&said, format!("{reason_word} {seconds:.1}\n")).and_then(|()| user::give(&said, Some(me))) {
        log::warn(format!("{} is not written: {}", said.display(), reason(&e)));
    }
    Ok(Reaped { reason: reason_word, seconds, folder, qemu })
}
