//! A cell of a ticket: One of its kernels booted with one of its schedulers
//! in the image, on the guest every kernel of PRISM's boots on, and what
//! came back over its ports turned into a run's folder.
//!
//!   tickets/<ticket>/runs/<kernel>__<scheduler>/<stamp>-rep<N>/
//!     ticket.toml    the effective ticket
//!     cell.json      identities, the run's parameters, the kernel's words,
//!                    QEMU's command line, how the boot ended
//!     console.log    ttyS0
//!     results.bin    the record stream, whichever port carried it
//!     reap-reason    the word for how the boot ended and its seconds
//!     qemu.log       QEMU's own output
//!     files/         every file the guest sent
//!     analyze.json   this box's montauk's analysis of the guest montauk's
//!                    capture
//!     bench.toml     the bench file a ticket's bench gave the guest
//!
//! The capture is no part of the folder. The guest's montauk streams it
//! over a virtio port as it writes it, so none of it is held in the guest's
//! memory and what a guest wrote before it hung is already out. It lands
//! where PRISM's heavy captures do, is analyzed once the boot ends and is
//! removed, however the run ends.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prism_core::child::Output;
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::montauk::Words;
use prism_core::user::{self, User};
use prism_core::{log, tools};
use serde_json::{Map, Value, json};

use crate::boot::{self, Fault, Places};
use crate::guest::{self, Disk, Guest, Image, Machine, Run};
use crate::records::{self, Records};
use crate::rig::{self, Rig};
use crate::{Ticket, cpio, kernel, kernels, reason, schedulers, slug, to_toml};

/// What every workload's process in the guest is named by, which the
/// guest's montauk traces.
pub const TRACED: &str = "pand-";
/// The kernel's words ahead of the guest's own. log_buf_len: The first
/// process drains the kernel's log after every phase, and a lockdep or a
/// verifier splat inside one can outrun a defconfig's 256 KiB ring.
const WORDS: &str = "loglevel=6 panic=5 printk.devkmsg=on log_buf_len=16M";
/// The scratch disk each cell is given, the guest's /dev/vda, with the
/// ticket's file system on it.
const SCRATCH: &str = "2G";
/// The analysis of a run's capture in its folder: montauk's envelope as
/// this box's montauk printed it.
pub const ANALYSIS: &str = "analyze.json";
/// How long montauk gets to analyze one capture.
const ANALYZE: Duration = Duration::from_secs(900);
/// The records, whichever port carried them.
pub const RESULTS: &str = "results.bin";
/// The virtio port the first process writes its records to where the
/// kernel has virtio_console, at memory's speed.
const CHANNEL: &str = "vmm.results";
/// The serial port it writes them to without it, at an emulated 16550's 50
/// KB a second.
const TTY: &str = "results-tty.bin";
/// The virtio port the guest's montauk streams its capture to.
pub const CAPTURE: &str = "vmm.capture";
/// The word for a cell whose guest never ran.
pub const UNSTARTED: &str = "unstarted";
/// The virtio port a pass's draw streams its capture to, the draw's number
/// from 0 after it.
pub const DRAW: &str = "vmm.draw.";
/// A ticket's bench in a cell's image: Its file, and the words PRISM's
/// binary there is started with, one a line.
pub const BENCH_FILE: &str = "etc/vmm/bench.toml";
pub const BENCH_WORDS: &str = "etc/vmm/bench.words";

/// A ticket's bench as each cell's guest takes it, given beside the ticket
/// by whoever runs it: The lane reads no bench file.
#[derive(Clone, Debug)]
pub struct Inside {
    /// The bench file's text.
    pub text: String,
    /// The words PRISM's binary in the guest is started with after the
    /// file and the folder its pass is kept in.
    pub words: Vec<String>,
    /// The draws a pass records at most, each one's capture leaving the
    /// guest by a port of its own.
    pub draws: usize,
    /// Where each cell's pass is laid once its boot ends, in a folder
    /// named as the cell is.
    pub passes: PathBuf,
}

impl Inside {
    /// Where the pass of the cell `id` is laid: What the guest kept, each
    /// file at its path.
    pub fn pass(&self, id: &str) -> PathBuf {
        self.passes.join(slug(id))
    }
}

/// Where the capture of a pass's draw `n` lies beside what the guest kept.
pub fn draw_capture(pass: &Path, n: usize) -> PathBuf {
    pass.join(format!("capture-{n}.bin"))
}

/// What one cell boots.
pub struct Cell<'a> {
    pub kernel: &'a kernels::Built,
    pub scheduler: &'a schedulers::Built,
    pub initrd: &'a Path,
    pub initrd_identity: &'a Map<String, Value>,
    pub rep: i64,
    /// The ticket's bench, where it names one.
    pub inside: Option<&'a Inside>,
}

/// One run of a cell, as its folder holds it.
#[derive(Clone, Debug)]
pub struct CellRun {
    pub ticket: String,
    pub kernel: String,
    pub scheduler: String,
    pub rep: i64,
    pub dir: PathBuf,
    /// How the boot ended, in the kernel guest's word.
    pub reason: String,
    pub seconds: f64,
    pub records: Records,
    /// cell.json.
    pub cell: Map<String, Value>,
}

/// The rep a run's folder is named for: 0 where its name carries none.
pub fn rep_named(dir: &Path) -> i64 {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let digits = name.rsplit_once("-rep").map(|(_, rep)| rep).filter(|rep| !rep.is_empty() && rep.bytes().all(|b| b.is_ascii_digit()));
    digits.and_then(|rep| rep.parse().ok()).unwrap_or(0)
}

pub fn cell_id(kernel: &str, scheduler: &str, rep: i64) -> String {
    format!("{}__{}__rep{rep}", slug(kernel), slug(scheduler))
}

/// The words of the kernel's command line the guest's first process reads:
/// The scratch disk's file system among them where it is not the ext4 that
/// process takes it for, and the hold on a scheduler's load where there is
/// one.
pub fn words(t: &Ticket, id: &str) -> String {
    let r = &t.run;
    let scratch = if r.scratch_fs == "ext4" { String::new() } else { format!(" vmm.scratch={}", r.scratch_fs) };
    let hold = if r.attach_hold_s > 0 { format!(" vmm.attach_hold={}", r.attach_hold_s) } else { String::new() };
    format!("vmm.cell={} vmm.duration={} vmm.phases={} vmm.trace={TRACED}{scratch}{hold}", slug(id), r.duration, r.phases.join(","))
}

/// Where the guest montauk's capture of the cell `id` is written while its
/// run lasts: With PRISM's heavy captures, one file a cell, and in no run's
/// folder.
pub fn capture_file(t: &Ticket, rig: &Rig, id: &str) -> PathBuf {
    rig.logs.join("captures").join(slug(&t.id)).join(format!("{}.bin", slug(id)))
}

/// The machine a cell of `t` boots, as a guest: The ticket's CPUs in its
/// sockets, one a NUMA node where it names none, each node's sockets and
/// an equal share of the memory one node where there are several; the
/// records on a virtio port and on a serial port; a further virtio port
/// whose file is `capture`; a scratch disk made for the run; and the
/// ticket's bound and stall.
pub fn guest(t: &Ticket, kernel: &Path, initramfs: &Path, id: &str, capture: &Path) -> Result<Guest, Fault> {
    let r = &t.run;
    let mib = guest::memory_bytes(&r.mem) >> 20;
    let nodes = u64::try_from(r.numa).unwrap_or(1).max(1);
    if mib < nodes {
        return Err(Fault::Setup(format!("{}: [run] mem {} cannot be split over {nodes} NUMA nodes", t.id, r.mem)));
    }
    let (sockets, threads) = (r.socket_count(), r.threads.max(1));
    let mut qemu = Vec::new();
    if nodes > 1 {
        let share = mib / nodes;
        let a_node = sockets.unsigned_abs() / nodes;
        for node in 0..nodes {
            let size = if node == nodes - 1 { mib - share * (nodes - 1) } else { share };
            qemu.extend(["-object".to_string(), format!("memory-backend-ram,id=mem{node},size={size}M"), "-numa".into(), format!("node,nodeid={node},memdev=mem{node}")]);
            for socket in node * a_node..(node + 1) * a_node {
                qemu.extend(["-numa".to_string(), format!("cpu,node-id={node},socket-id={socket}")]);
            }
        }
    }
    Ok(Guest {
        name: id.to_string(),
        file: PathBuf::from(&t.source),
        image: Image::default(),
        kernel: Some(guest::Kernel { image: kernel.to_path_buf(), initramfs: Some(initramfs.to_path_buf()), append: format!("{WORDS} {} {}", words(t, id), r.append).trim_end().to_string() }),
        machine: Machine {
            memory: format!("{mib}M"),
            cpus: r.smp,
            sockets,
            cores: r.smp / (sockets * threads),
            threads,
            ports: vec![TTY.into()],
            channels: vec![CHANNEL.into()],
            streams: vec![(CAPTURE.into(), capture.to_path_buf())],
            pin: r.pin_vcpus,
            qemu,
        },
        disks: vec![Disk { name: "scratch".into(), size: SCRATCH.into(), fresh: true, fs: r.scratch_fs.clone(), iops: r.scratch_iops }],
        run: Run {
            root: false,
            network: false,
            bound: r.timeout,
            stall: r.stall_s,
            env: Vec::new(),
            into: String::new(),
            push: Vec::new(),
            pull: Vec::new(),
            qemu: Vec::new(),
            given: Vec::new(),
        },
    })
}

/// Where a cell's guest makes what its run needs: The scratch disk, on the
/// disk the rig's cache is on, which QEMU opens past the host's cache.
pub fn places(rig: &Rig) -> Places {
    Places { cache: rig.cache.clone(), tmp: rig.logs.clone() }
}

/// Where `t` keeps its runs and its reports.
pub fn ticket_dir(t: &Ticket, rig: &Rig) -> PathBuf {
    rig.tickets().join(slug(&t.id))
}

/// Where the runs of one cell of `t` are kept.
pub fn root(t: &Ticket, kernel: &str, scheduler: &str, rig: &Rig) -> PathBuf {
    ticket_dir(t, rig).join("runs").join(format!("{}__{}", slug(kernel), slug(scheduler)))
}

/// A new folder for a run of `rep` under `root`, named by the second it
/// was made in and then by its rep, so the names' order is the runs': A
/// second that holds a run this one's name would not sort after is waited
/// out, a batch before this one's later rep among them.
fn new_dir(root: &Path, rep: i64, me: &User) -> Result<PathBuf, Fault> {
    let unmade = |path: &Path, e: &io::Error| Fault::Setup(format!("{}: {}", path.display(), reason(e)));
    user::make_dirs(root, Some(me)).map_err(|e| unmade(root, &e))?;
    loop {
        let now = SystemTime::now();
        let stamp = log::stamp_utc(now);
        let dir = root.join(format!("{stamp}-rep{rep}"));
        let of_this_second = |held: &PathBuf| held.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&stamp));
        let behind = fs::read_dir(root).into_iter().flatten().flatten().map(|entry| entry.path()).any(|held| held >= dir && of_this_second(&held));
        let made = if behind { Err(io::ErrorKind::AlreadyExists.into()) } else { fs::create_dir(&dir) };
        match made {
            Ok(()) => return user::give(&dir, Some(me)).map(|()| dir.clone()).map_err(|e| unmade(&dir, &e)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let into = now.duration_since(UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
                std::thread::sleep(Duration::from_secs(1).saturating_sub(Duration::from_nanos(into.into())));
            }
            Err(e) => return Err(unmade(&dir, &e)),
        }
    }
}

/// The records under one name, whichever port carried them: The other
/// port's file goes where it is empty and stays beside them where it is
/// not, since the first process writes to one. The port's name.
fn settled(dir: &Path) -> &'static str {
    let size = |name: &str| fs::metadata(dir.join(name)).map_or(0, |meta| meta.len());
    let (pick, other, word) = if size(CHANNEL) > 0 || size(TTY) == 0 { (CHANNEL, TTY, "virtio") } else { (TTY, CHANNEL, "ttyS1") };
    let _ = fs::rename(dir.join(pick), dir.join(RESULTS));
    if size(other) == 0 {
        let _ = fs::remove_file(dir.join(other));
    }
    word
}

/// montauk's analysis of `capture`, written at `out` as montauk printed
/// it and never read here: What ran, and why it did not hold.
fn analyzed(montauk: &Path, capture: &Path, out: &Path, me: &User) -> (Value, String) {
    let asked = Words::analyze(montauk.as_os_str(), [capture]).json();
    let words: Vec<String> = asked.argv().iter().map(|word| word.to_string_lossy().into_owned()).collect();
    let (printed, said) = (out.with_extension("json.part"), out.with_extension("err"));
    for file in [&printed, &said] {
        let _ = fs::remove_file(file);
    }
    let start = Instant::now();
    let spawn = asked.spawn().as_user(me).stdout(Output::Path(printed.clone())).stderr(Output::Path(said.clone()));
    let mut child = match spawn.start() {
        Ok(child) => child,
        Err(e) => return (json!({ "argv": words }), format!("montauk did not start: {}", reason(&e))),
    };
    let timed_out = !child.ended_within(ANALYZE);
    let ended = if timed_out { child.stop() } else { child.wait().unwrap_or_else(|_| child.stop()) };
    guard::halt_if_exiting();
    let seconds = (start.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    let ran = json!({ "argv": words, "rc": ended.code, "seconds": seconds });
    let err = fs::read(&said).map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string()).unwrap_or_default();
    let err: String = err.chars().skip(err.chars().count().saturating_sub(4000)).collect();
    let _ = fs::remove_file(&said);
    let whole = !timed_out && fs::read(&printed).is_ok_and(|bytes| serde_json::from_slice::<Value>(&bytes).is_ok());
    if !whole {
        let _ = fs::remove_file(&printed);
        let why = if timed_out { format!("ran past {} s and was stopped", ANALYZE.as_secs()) } else { format!("{ended}, no JSON on stdout") };
        return (ran, if err.is_empty() { why } else { err });
    }
    if let Err(e) = fs::rename(&printed, out).and_then(|()| user::give(out, Some(me))) {
        return (ran, format!("{}: {}", out.display(), reason(&e)));
    }
    let failed = ended.code != Some(0);
    (ran, if !failed { String::new() } else if err.is_empty() { ended.to_string() } else { err })
}

fn last_line(text: &str) -> &str {
    text.lines().next_back().unwrap_or(text)
}

/// The files a run writes outside its folder, the guest montauk's capture
/// first: Each clear of what an earlier run left in its place and held to
/// be removed however this run ends.
fn captures_held(files: &[PathBuf], me: &User) -> Result<Cleanup, Fault> {
    for file in files {
        if let Some(held) = file.parent() {
            user::make_dirs(held, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", held.display(), reason(&e))))?;
        }
        let _ = fs::remove_file(file);
    }
    let remove: Vec<OsString> = ["rm".into(), "-f".into()].into_iter().chain(files.iter().map(|file| file.as_os_str().to_os_string())).collect();
    let gone = files.to_vec();
    let undo = move || {
        for file in &gone {
            let _ = fs::remove_file(file);
        }
    };
    guard::register_with(Stage::Host, "the cell's capture", &[Replay::Run { argv: remove, bound: boot::STOP }], undo).map_err(|e| boot::unstarted("the cell", &e))
}

/// The cell's image with the ticket's bench laid after it, at `to`: The
/// kernel takes the two as one, and the bench's file and words land in
/// folders the image holds.
fn with_bench(initrd: &Path, inside: &Inside, to: &Path, me: &User) -> Result<(), Fault> {
    if let Some(word) = inside.words.iter().find(|word| word.is_empty() || word.contains(['\n', '\r', '\0'])) {
        return Err(Fault::Setup(format!("the bench's word {word:?} is no one line to start PRISM with in the guest")));
    }
    let words: String = inside.words.iter().map(|word| format!("{word}\n")).collect();
    let made = File::create(to).and_then(|mut whole| {
        let image = io::copy(&mut File::open(initrd)?, &mut whole)?;
        // The kernel reads a further archive from a 4-byte boundary, the
        // NULs before it passed over.
        whole.write_all(&[0; 3][..((4 - image % 4) % 4) as usize])?;
        cpio::files(&[(BENCH_FILE, inside.text.as_bytes()), (BENCH_WORDS, words.as_bytes())], &mut whole)
    });
    made.and_then(|()| user::give(to, Some(me))).map_err(|e| Fault::Setup(format!("{}: {}", to.display(), reason(&e))))
}

/// The pass a ticket's bench kept, laid where its reader looks: What the
/// guest sent of it, each file at its path, and each draw's capture beside
/// them. What came short is said and kept in the cell's record.
fn laid(inside: &Inside, rec: &Records, draws: &[PathBuf], id: &str, me: &User) -> Value {
    let pass = inside.pass(id);
    let (files, unlaid) = match user::make_dirs(&pass, Some(me)).and_then(|()| records::extract_tree(rec, &pass)) {
        Ok(laid) => laid,
        Err(e) => {
            log::warn(format!("{id}: the bench's pass is not laid in {}: {}", pass.display(), reason(&e)));
            return json!({ "pass": pass, "error": reason(&e) });
        }
    };
    for name in &unlaid.tails {
        log::warn(format!("{id}: the guest sent the end alone of {name}, a file past its cap, and it is no part of the pass"));
    }
    for name in &unlaid.outside {
        log::warn(format!("{id}: {name} names no file of the pass, and is written nowhere"));
    }
    let mut captures = Vec::new();
    for (n, file) in draws.iter().enumerate() {
        let bytes = fs::metadata(file).map_or(0, |meta| meta.len());
        if bytes == 0 {
            continue;
        }
        match fs::rename(file, draw_capture(&pass, n)) {
            Ok(()) => captures.push(json!({ "draw": n, "bytes": bytes })),
            Err(e) => log::warn(format!("{id}: the capture of draw {} is not kept: {}", n + 1, reason(&e))),
        }
    }
    if let Err(e) = user::give_tree(&pass, Some(me)) {
        log::warn(format!("{}: {}", pass.display(), reason(&e)));
    }
    log::info(format!("{id}: the bench's pass, {files} files and {} captures, {}", captures.len(), pass.display()));
    json!({ "pass": pass, "files": files, "captures": captures, "tails": unlaid.tails, "outside": unlaid.outside })
}

/// What the run's capture shows, by this box's montauk: The file the
/// guest's montauk streamed to, read where it lies, with its size kept
/// beside what ran since the capture itself is not.
fn analysis(cell: &mut Map<String, Value>, capture: &Path, dir: &Path, id: &str, me: &User) {
    let bytes = fs::metadata(capture).map_or(0, |meta| meta.len());
    if bytes == 0 {
        return;
    }
    let montauk = match tools::montauk("The box's own reads a guest's capture") {
        Ok(montauk) => montauk,
        Err(why) => {
            cell.insert("analyze_error".into(), why.into());
            return;
        }
    };
    let (mut ran, err) = analyzed(&montauk, capture, &dir.join(ANALYSIS), me);
    ran["capture_bytes"] = bytes.into();
    log::info(format!("{id}: a capture of {} MiB, read in {} s", bytes >> 20, ran["seconds"]));
    cell.insert("analyze".into(), ran);
    if !err.is_empty() {
        log::warn(format!("{id}: montauk --analyze failed: {}", last_line(&err)));
        cell.insert("analyze_error".into(), err.into());
    }
}

/// Boot one cell and keep what it said. cell.json is written before the
/// boot, so a run the host never finished still names what went into it,
/// and again once the boot is reaped. An error is a cell whose guest never
/// ran, which its folder records as it records any other end.
pub fn run(t: &Ticket, c: &Cell, rig: &Rig, me: &User) -> Result<CellRun, Fault> {
    let (k, b) = (c.kernel, c.scheduler);
    let id = cell_id(&k.label, &b.label, c.rep);
    let capture = capture_file(t, rig, &id);
    // A bench's file and words go in an image of the run's own, and each
    // draw it records streams to a port and a file of its own.
    let draws: Vec<PathBuf> = c.inside.map_or_else(Vec::new, |inside| (0..inside.draws).map(|n| capture.with_extension(format!("draw{n}.bin"))).collect());
    let image = c.inside.map(|_| capture.with_extension("initrd.cpio"));
    let mut g = guest(t, &k.image, image.as_deref().unwrap_or(c.initrd), &id, &capture)?;
    g.machine.streams.extend(draws.iter().enumerate().map(|(n, file)| (format!("{DRAW}{n}"), file.clone())));
    let dir = new_dir(&root(t, &k.label, &b.label, rig), c.rep, me)?;
    let unwritten = |what: &str, e: &io::Error| Fault::Setup(format!("{}: {}", dir.join(what).display(), reason(e)));
    rig::write_whole(&dir.join("ticket.toml"), to_toml(t).as_bytes(), me).map_err(|e| unwritten("ticket.toml", &e))?;
    if let Some(inside) = c.inside {
        rig::write_whole(&dir.join("bench.toml"), inside.text.as_bytes(), me).map_err(|e| unwritten("bench.toml", &e))?;
    }
    let r = &t.run;
    let mut kernel_identity = rig::object(json!({ "image": k.image, "release": k.release }));
    kernel_identity.extend(k.identity.clone());
    let mut scheduler_identity = rig::object(json!({ "kind": b.kind, "binary": b.binary, "objects": b.objects, "args": b.args, "ops": b.ops }));
    scheduler_identity.extend(b.identity.clone());
    let montauk = tools::on_path(tools::MONTAUK);
    let mut cell = rig::object(json!({
        "ticket": t.id,
        "cell": id,
        "kernel": k.label,
        "scheduler": b.label,
        "rep": c.rep,
        "started": log::stamp_utc(SystemTime::now()),
        "cmdline": words(t, &id),
        "run": {
            "smp": r.smp, "threads": r.threads, "sockets": r.socket_count(), "numa": r.numa, "mem": r.mem, "duration": r.duration, "reps": r.reps, "phases": r.phases,
            "attach_hold_s": r.attach_hold_s, "timeout": r.timeout, "stall_s": r.stall_s, "pin_vcpus": r.pin_vcpus,
            "append": r.append, "scratch": {"fs": r.scratch_fs, "iops": r.scratch_iops},
        },
        "kernel_identity": kernel_identity,
        "scheduler_identity": scheduler_identity,
        "initrd": c.initrd,
        "initrd_identity": c.initrd_identity,
        "analyzer": { "path": montauk, "sha256": montauk.as_ref().and_then(|path| crate::sha256::hex_of_file(path).ok()) },
        "reason": "running",
        "seconds": 0.0,
    }));
    let kept = |cell: &Map<String, Value>| rig::write_json(&dir.join("cell.json"), &Value::Object(cell.clone()), me).map_err(|e| unwritten("cell.json", &e));
    kept(&cell)?;
    let unstarted = |cell: &mut Map<String, Value>, fault: Fault, wall: f64| {
        cell.insert("reason".into(), UNSTARTED.into());
        cell.insert("error".into(), fault.to_string().into());
        cell.insert("wall_seconds".into(), wall.into());
        kept(cell).err().unwrap_or(fault)
    };

    log::info(format!("{id}: booting {} with {} CPUs, {}", if k.release.is_empty() { &k.label } else { &k.release }, r.smp, dir.display()));
    let places = places(rig);
    let start = Instant::now();
    let wall = || (start.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let outside: Vec<PathBuf> = std::iter::once(capture.clone()).chain(draws.iter().cloned()).chain(image.clone()).collect();
    let held = match captures_held(&outside, me) {
        Ok(held) => held,
        Err(fault) => return Err(unstarted(&mut cell, fault, wall())),
    };
    if let (Some(inside), Some(image)) = (c.inside, &image)
        && let Err(fault) = with_bench(c.initrd, inside, image, me)
    {
        guard::undo_now(held);
        return Err(unstarted(&mut cell, fault, wall()));
    }
    let booted = kernel::run(&g, &places, me, Some(&dir));
    let wall = wall();
    let _ = fs::remove_dir(places.of(&g));
    let channel = settled(&dir);
    let reaped = match booted {
        Ok(reaped) => reaped,
        Err(fault) => {
            guard::undo_now(held);
            return Err(unstarted(&mut cell, fault, wall));
        }
    };
    cell.insert("qemu".into(), json!({ "argv": reaped.qemu, "results_channel": channel }));

    let rec = records::records_of(&fs::read(dir.join(RESULTS)).unwrap_or_default());
    if let Err(e) = records::extract(&rec, &dir).and_then(|()| user::give_tree(&dir.join("files"), Some(me))) {
        log::warn(format!("{id}: the guest's files are not all written: {}", reason(&e)));
    }
    let said = format!(
        "{id}: {} after {:.0} s, {} ({} kv, {} files{})",
        reaped.reason,
        reaped.seconds,
        if rec.complete { "complete" } else { "INCOMPLETE" },
        rec.kvs,
        rec.files.len(),
        if rec.truncated { ", truncated" } else { "" }
    );
    match reaped.held() && rec.complete {
        true => log::info(said),
        false => log::warn(said),
    }
    analysis(&mut cell, &capture, &dir, &id, me);
    if let Some(inside) = c.inside {
        cell.insert("bench".into(), json!({ "words": inside.words, "laid": laid(inside, &rec, &draws, &id, me) }));
    }
    guard::undo_now(held);
    let seconds = (reaped.seconds * 10.0).round() / 10.0;
    let files: Map<String, Value> = rec.files.iter().map(|f| (f.name.clone(), json!({ "bytes": f.body.len(), "flag": if f.tail { "tail" } else { "full" } }))).collect();
    cell.insert("reason".into(), reaped.reason.clone().into());
    cell.insert("seconds".into(), seconds.into());
    cell.insert("wall_seconds".into(), wall.into());
    cell.insert("records".into(), json!({ "complete": rec.complete, "truncated": rec.truncated, "kv": rec.kvs, "files": files }));
    kept(&cell)?;
    Ok(CellRun { ticket: t.id.clone(), kernel: k.label.clone(), scheduler: b.label.clone(), rep: c.rep, dir, reason: reaped.reason, seconds, records: rec, cell })
}

/// A run that finished, or was left, read again from its folder. Its
/// records are read again from the stream, which is the ground truth.
pub fn read_run(dir: &Path) -> CellRun {
    let cell = rig::read_json(&dir.join("cell.json"));
    let records = records::records_of(&fs::read(dir.join(RESULTS)).unwrap_or_default());
    let text = |key: &str| cell.get(key).and_then(Value::as_str).map(String::from);
    let name = |path: Option<&Path>| path.and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let mut reason = text("reason").unwrap_or_default();
    let mut seconds = cell.get("seconds").and_then(Value::as_f64).unwrap_or(0.0);
    if reason.is_empty() || reason == "running" {
        // The boot's own word, where the host was stopped before it wrote
        // the cell's.
        let said = fs::read_to_string(dir.join(guest::REAP)).unwrap_or_default();
        let mut fields = said.split_whitespace();
        (reason, seconds) = match (fields.next(), fields.next().and_then(|secs| secs.parse().ok()), fields.next()) {
            (Some(word), Some(secs), None) => (word.to_string(), secs),
            _ => ("interrupted".into(), 0.0),
        };
    }
    let pairing = name(dir.parent());
    let (kernel, scheduler) = pairing.split_once("__").unwrap_or((&pairing, ""));
    CellRun {
        ticket: text("ticket").unwrap_or_else(|| name(dir.ancestors().nth(3))),
        kernel: text("kernel").unwrap_or_else(|| kernel.to_string()),
        scheduler: text("scheduler").unwrap_or_else(|| scheduler.to_string()),
        rep: cell.get("rep").and_then(Value::as_i64).unwrap_or_else(|| rep_named(dir)),
        dir: dir.to_path_buf(),
        reason,
        seconds,
        records,
        cell,
    }
}

/// Each cell's runs, oldest first: The stamp leads each folder's name, so
/// the names' order is the runs'.
pub fn dirs(t: &Ticket, rig: &Rig) -> Vec<Vec<PathBuf>> {
    let runs = |(k, s): (&crate::Kernel, &crate::Scheduler)| {
        let mut found: Vec<PathBuf> = fs::read_dir(root(t, &k.label, &s.label, rig)).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
        found.sort();
        found
    };
    t.cells().into_iter().map(runs).collect()
}
