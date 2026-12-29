//! The vm lane: vm-matrix's tickets. A ticket names the kernels to boot, the
//! schedulers to load on them and what each pairing should do, every cell of
//! the matrix one kernel and one scheduler. It is a TOML file or one the
//! command line assembles, and its effective form goes beside every result,
//! so a result carries the exact inputs that produced it.
#![forbid(unsafe_code)]

pub mod boot;
pub mod cells;
pub mod ci;
pub mod cpio;
pub mod guest;
pub mod image;
pub mod kernel;
pub mod kernels;
pub mod matrix;
pub mod presets;
pub mod recording;
pub mod records;
pub mod report;
pub mod rig;
pub mod schedulers;
pub use prism_core::sha256;
pub mod vfio;

use std::fs;
use std::path::Path;

use prism_core::log::reason;
use toml::{Table, Value};

use ci::Ci;

/// The guest's phases in run order. veristat and attach need a scheduler
/// with BPF; the load phases run under whatever scheduler the cell names,
/// the kernel's own included.
pub const PHASES: [&str; 9] = ["veristat", "attach", "strand", "ioflood", "idleping", "lockblock", "affinity", "mixed", "detach"];
pub const LOAD_PHASES: [&str; 6] = ["strand", "ioflood", "idleping", "lockblock", "affinity", "mixed"];
/// The phases a run has only where its ticket or --phases names them, each
/// a CPU hotplug beside a scheduler. narrow takes the upper half of the
/// guest's CPUs offline ahead of the attach, as a bench's narrow width
/// does. offline takes one down under every workload at once, for the
/// cell's duration and no less than 12 s, which is longer than a
/// scheduler's 10 s watchdog waits, and brings it back. flap takes one down
/// and back over and over while the detach runs. widen brings every CPU
/// back once the detach has ended. The guest runs them in that order:
/// narrow ahead of attach, offline after the load phases, flap around the
/// detach and widen after it.
pub const HOTPLUG_PHASES: [&str; 4] = ["narrow", "offline", "flap", "widen"];

/// The phases that end a cell's scheduler in detach's place, each run only
/// where its ticket or --phases names it. stall holds one CPU by a real-time
/// thread over a task of the scheduler's until the kernel's own watchdog
/// puts the scheduler out. sysrq has SysRq-S put it out, the clean way. Each
/// holds where the kernel gives that as its reason and the scheduler's
/// program then leaves by itself.
pub const ENDING_PHASES: [&str; 2] = ["stall", "sysrq"];

/// The phase a run has only where its ticket names a bench, in the load
/// phases' place: PRISM's own binary in the image runs the bench's cells
/// under the scheduler the cell attached.
pub const BENCH_PHASE: &str = "bench";

/// Whether a cell's phases expectation is held to `phase`: Each load phase,
/// each hotplug phase and each that ends a scheduler that ran, and a
/// bench's.
pub fn phase_counts(phase: &str) -> bool {
    LOAD_PHASES.contains(&phase) || HOTPLUG_PHASES.contains(&phase) || ENDING_PHASES.contains(&phase) || phase == BENCH_PHASE
}
/// The guest init's own bound on a load phase's seconds.
pub const MAX_DURATION: i64 = 86_400;
/// The guest prints a heartbeat every 30 s while it waits on a child, so a
/// stall window under two heartbeats would reap a healthy guest.
pub const MIN_STALL: i64 = 60;
/// What the rig sets in a kernel build's environment itself, which a
/// kernel's env may not replace.
const RIG_ENV: [&str; 4] = ["HOST_GID", "HOST_UID", "KCC", "KLOCALVERSION"];
/// The show table's columns, before the exit a ticket may name.
const SHOWN: [&str; 8] = ["kernel", "scheduler", "veristat", "fail_progs", "error", "attach", "phases", "detach"];

const KERNEL_KEYS: [&str; 12] = ["label", "kind", "url", "sha", "ref", "mirrors", "config", "cc", "env", "image", "modules", "note"];
const SCHEDULER_KEYS: [&str; 18] = [
    "label", "kind", "repo", "url", "mirrors", "ref", "commit", "worktree", "path", "package", "binary", "objects", "presets", "args", "ops", "sha256",
    "inputs", "note",
];
const EXPECT_KEYS: [&str; 9] = ["kernels", "schedulers", "veristat", "fail_progs", "error", "attach", "phases", "detach", "exit"];
const RUN_KEYS: [&str; 15] = [
    "smp", "threads", "sockets", "numa", "mem", "duration", "reps", "phases", "attach_hold_s", "timeout", "stall_s", "pin_vcpus", "kvm", "append", "scratch",
];
const BENCH_KEYS: [&str; 6] = ["name", "cells", "iterations", "probes", "maps", "trace"];
const SCRATCH_KEYS: [&str; 2] = ["fs", "iops"];
const CI_KEYS: [&str; 2] = ["workflow", "jobs"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kernel {
    pub label: String,
    /// git, built from a commit, or image, booted as it is: A ticket's
    /// running is the image of the kernel this box runs.
    pub kind: String,
    /// git: The canonical repository.
    pub url: String,
    /// git: The full 40-hex commit.
    pub sha: String,
    /// git: The branch carrying the commit, for a shallow fetch: The
    /// ticket's ref.
    pub branch: String,
    /// git: More remotes that serve a fetch by SHA.
    pub mirrors: Vec<String>,
    /// git: CONFIG_ lines laid over the rig's fragment.
    pub config: Vec<String>,
    /// git: gcc, or clang for LLVM=1.
    pub cc: String,
    /// git: More of the build's environment, each VAR=VALUE.
    pub env: Vec<String>,
    /// image: A bzImage or vmlinuz.
    pub image: String,
    /// image: Its /usr/lib/modules/<release>.
    pub modules: String,
    pub note: String,
}

impl Default for Kernel {
    fn default() -> Kernel {
        Kernel {
            label: String::new(),
            kind: String::new(),
            url: String::new(),
            sha: String::new(),
            branch: String::new(),
            mirrors: Vec::new(),
            config: Vec::new(),
            cc: "gcc".into(),
            env: Vec::new(),
            image: String::new(),
            modules: String::new(),
            note: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheduler {
    pub label: String,
    /// cargo, built from a commit or a worktree; binary, a file as it is; or
    /// none, the kernel's own.
    pub kind: String,
    /// cargo: A local git repository holding the commit.
    pub repo: String,
    /// cargo: The remote fetched from when the repository lacks it.
    pub url: String,
    /// cargo: More remotes that serve a fetch by SHA.
    pub mirrors: Vec<String>,
    /// cargo: The branch carrying the commit, for a shallow fetch: The
    /// ticket's ref.
    pub branch: String,
    /// cargo: The full commit exported and built.
    pub commit: String,
    /// cargo: A directory built as it stands.
    pub worktree: String,
    /// cargo: The project's directory under the repository's root.
    pub path: String,
    /// cargo: cargo build -p PACKAGE.
    pub package: String,
    /// cargo: The built binary's name; binary: its path.
    pub binary: String,
    /// binary: Its BPF objects, for veristat.
    pub objects: Vec<String>,
    /// The constants veristat verifies its objects under beside a bare pass:
    /// Files of bpftool's dumps and folders of them, under the crate for a
    /// cargo build.
    pub presets: Vec<String>,
    /// The words after the binary inside the guest.
    pub args: Vec<String>,
    /// The name /sys/kernel/sched_ext/root/ops should read: Any when empty.
    pub ops: String,
    /// Provenance pins, each a path under the tree and its SHA-256, in the
    /// paths' order.
    pub sha256: Vec<(String, String)>,
    /// cargo: Files of the host's the build reads undeclared.
    pub inputs: Vec<String>,
    pub note: String,
}

impl Default for Scheduler {
    fn default() -> Scheduler {
        Scheduler {
            label: String::new(),
            kind: String::new(),
            repo: String::new(),
            url: String::new(),
            mirrors: Vec::new(),
            branch: String::new(),
            commit: String::new(),
            worktree: String::new(),
            path: ".".into(),
            package: String::new(),
            binary: String::new(),
            objects: Vec::new(),
            presets: Vec::new(),
            args: Vec::new(),
            ops: String::new(),
            sha256: Vec::new(),
            inputs: Vec::new(),
            note: String::new(),
        }
    }
}

/// What the cells an expectation covers should do: An empty field asserts
/// nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expect {
    /// The kernels' labels it covers, * for every kernel.
    pub kernels: Vec<String>,
    pub schedulers: Vec<String>,
    /// success or failure.
    pub veristat: String,
    pub fail_progs: Vec<String>,
    /// Text the verifier's log must carry.
    pub error: String,
    /// ok or fail.
    pub attach: String,
    pub phases: String,
    pub detach: String,
    /// How the scheduler's program ends, however it was ended: A status,
    /// nonzero for any but 0, or a signal as the guest writes one, sig6.
    pub exit: String,
}

impl Default for Expect {
    fn default() -> Expect {
        Expect {
            kernels: vec!["*".into()],
            schedulers: vec!["*".into()],
            veristat: String::new(),
            fail_progs: Vec::new(),
            error: String::new(),
            attach: String::new(),
            phases: String::new(),
            detach: String::new(),
            exit: String::new(),
        }
    }
}

impl Expect {
    pub fn covers(&self, kernel: &str, scheduler: &str) -> bool {
        let names = |of: &[String], label: &str| of.iter().any(|x| x == "*" || x == label);
        names(&self.kernels, kernel) && names(&self.schedulers, scheduler)
    }

    /// Whether a program the guest says ended as `got` ended as expected. A
    /// signal is no status, so nonzero is not one.
    pub fn exited(&self, got: &str) -> bool {
        if self.exit == "nonzero" { got.parse::<u8>().is_ok_and(|status| status != 0) } else { got == self.exit }
    }
}

/// Whether `word` is one an expectation's exit may be.
fn exit_word(word: &str) -> bool {
    let number = |text: &str, least: u8| text.parse::<u8>().is_ok_and(|n| n >= least && n.to_string() == text);
    word == "nonzero" || number(word, 0) || word.strip_prefix("sig").is_some_and(|n| number(n, 1))
}

/// How every cell of a ticket boots and runs: The ticket's [run].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketRun {
    pub smp: i64,
    /// SMT threads a guest core.
    pub threads: i64,
    /// The guest's sockets, each with a last-level cache of its own: 0 for
    /// one a NUMA node.
    pub sockets: i64,
    /// The guest's NUMA nodes.
    pub numa: i64,
    /// qemu's -m size.
    pub mem: String,
    /// Seconds a load phase.
    pub duration: i64,
    pub reps: i64,
    pub phases: Vec<String>,
    /// Seconds the thread that loads a scheduler is held still in its load,
    /// every other thread of the program running on: 0 for not at all.
    pub attach_hold_s: i64,
    /// Wall seconds for one cell, its boot included.
    pub timeout: i64,
    /// Seconds with no output on any port that reap the guest: 0 never.
    pub stall_s: i64,
    pub pin_vcpus: bool,
    pub kvm: bool,
    /// The kernel's own words, after PRISM's on its command line.
    pub append: String,
    /// The scratch disk's file system, which the host makes, the guest's
    /// first process mounts and an image kernel's modules follow.
    pub scratch_fs: String,
    /// The operations a second the scratch disk is throttled to: 0 for no
    /// throttle.
    pub scratch_iops: i64,
}

impl Default for TicketRun {
    fn default() -> TicketRun {
        TicketRun {
            smp: 8,
            threads: 2,
            sockets: 0,
            numa: 1,
            mem: "4G".into(),
            duration: 20,
            reps: 1,
            phases: PHASES.iter().map(|p| p.to_string()).collect(),
            attach_hold_s: 0,
            timeout: 1800,
            stall_s: 180,
            pin_vcpus: false,
            kvm: true,
            append: String::new(),
            scratch_fs: "ext4".into(),
            scratch_iops: 0,
        }
    }
}

impl TicketRun {
    /// The sockets the guest has: The ticket's, or one a NUMA node where
    /// it names none.
    pub fn socket_count(&self) -> i64 {
        if self.sockets > 0 { self.sockets } else { self.numa.max(1) }
    }
}

/// A bench whose cells are the load of every cell's guest: The ticket's
/// [bench]. The lane reads no bench file, so each field is as the ticket
/// wrote it, and whoever runs the ticket answers for what they name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TicketBench {
    /// One of PRISM's benches by its name, or a bench file's path.
    pub name: String,
    /// The cells of it that run: Each the bench runs unasked where empty.
    pub cells: Vec<String>,
    /// Timed runs of each cell: The bench's own where 0.
    pub iterations: i64,
    /// montauk's probe sets each recorded draw arms beside its cell's own.
    pub probes: Vec<String>,
    /// The fields of the scheduler's BPF maps each run reads beside its
    /// cell's own, each MAP or MAP.FIELD.
    pub maps: Vec<String>,
    /// Whether a cell records its draw.
    pub trace: bool,
}

impl Default for TicketBench {
    fn default() -> TicketBench {
        TicketBench { name: String::new(), cells: Vec::new(), iterations: 0, probes: Vec::new(), maps: Vec::new(), trace: true }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub id: String,
    pub url: String,
    pub title: String,
    /// The CI jobs whose kernels are to be the ticket's.
    pub ci: Option<Ci>,
    pub kernels: Vec<Kernel>,
    pub schedulers: Vec<Scheduler>,
    pub expects: Vec<Expect>,
    pub run: TicketRun,
    /// The bench whose cells run in each cell's guest, where it names one.
    pub bench: Option<TicketBench>,
    /// The file it was read from, resolved, or cli for one the command line
    /// gave.
    pub source: String,
}

impl Ticket {
    /// A ticket the command line gives, with nothing in it but its id.
    pub fn new(id: &str) -> Ticket {
        Ticket {
            id: id.into(),
            url: String::new(),
            title: String::new(),
            ci: None,
            kernels: Vec::new(),
            schedulers: Vec::new(),
            expects: Vec::new(),
            run: TicketRun::default(),
            bench: None,
            source: "cli".into(),
        }
    }

    /// Every cell, kernel-major.
    pub fn cells(&self) -> Vec<(&Kernel, &Scheduler)> {
        self.kernels.iter().flat_map(|k| self.schedulers.iter().map(move |s| (k, s))).collect()
    }

    /// Whether an expectation says how a scheduler's program ends. A table
    /// has a column for it only where one does.
    pub fn names_exit(&self) -> bool {
        self.expects.iter().any(|e| !e.exit.is_empty())
    }

    /// Every expectation covering the cell, a later one replacing an earlier
    /// one field by field.
    pub fn expectation(&self, kernel: &str, scheduler: &str) -> Expect {
        let mut merged = Expect { kernels: vec![kernel.into()], schedulers: vec![scheduler.into()], ..Expect::default() };
        for e in self.expects.iter().filter(|e| e.covers(kernel, scheduler)) {
            let over = |field: &mut String, by: &String| {
                if !by.is_empty() {
                    field.clone_from(by);
                }
            };
            over(&mut merged.veristat, &e.veristat);
            if !e.fail_progs.is_empty() {
                merged.fail_progs.clone_from(&e.fail_progs);
            }
            over(&mut merged.error, &e.error);
            over(&mut merged.attach, &e.attach);
            over(&mut merged.phases, &e.phases);
            over(&mut merged.detach, &e.detach);
            over(&mut merged.exit, &e.exit);
        }
        merged
    }
}

/// What the command line lays over a ticket.
#[derive(Clone, Debug, Default)]
pub struct Overrides {
    /// Each replaces the ticket's of its label, or joins the matrix.
    pub kernels: Vec<Kernel>,
    pub schedulers: Vec<Scheduler>,
    /// The labels the matrix narrows to: None narrowing when empty.
    pub only_kernels: Vec<String>,
    pub only_schedulers: Vec<String>,
    pub reps: Option<i64>,
    pub duration: Option<i64>,
    pub smp: Option<i64>,
    pub threads: Option<i64>,
    pub sockets: Option<i64>,
    pub numa: Option<i64>,
    pub mem: Option<String>,
    pub phases: Option<Vec<String>>,
    pub timeout: Option<i64>,
    pub stall_s: Option<i64>,
    pub pin_vcpus: Option<bool>,
    /// The bench whose cells run in each cell's guest: The ticket's own
    /// where it names one, with this name.
    pub bench: Option<String>,
    /// Each replaces that field of the ticket's bench.
    pub bench_cells: Option<Vec<String>>,
    pub bench_iterations: Option<i64>,
    pub bench_probes: Option<Vec<String>>,
    pub bench_maps: Option<Vec<String>>,
    pub bench_trace: Option<bool>,
}

/// `s` as a run directory's name holds it: Each run of characters outside
/// letters, digits and ._- one -, the ends trimmed of -, x for nothing.
pub fn slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
            run = false;
        } else if !run {
            out.push('-');
            run = true;
        }
    }
    let out = out.trim_matches('-');
    if out.is_empty() { "x".into() } else { out.into() }
}

/// Python's repr of a string, as the ticket's refusals quote one.
fn quoted(s: &str) -> String {
    format!("'{s}'")
}

/// Python's repr of a list of strings.
fn listed<S: AsRef<str>>(items: &[S]) -> String {
    format!("[{}]", items.iter().map(|s| quoted(s.as_ref())).collect::<Vec<_>>().join(", "))
}

/// `p` with a leading ~ for `home`, written as a POSIX path writes it:
/// Repeated slashes and . components dropped.
fn expand(p: &str, home: &Path) -> String {
    if p.is_empty() {
        return String::new();
    }
    let full = match p.strip_prefix('~') {
        Some("") => home.display().to_string(),
        Some(rest) if rest.starts_with('/') => format!("{}{rest}", home.display()),
        _ => p.to_string(),
    };
    let parts: Vec<&str> = full.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    match (full.starts_with('/'), parts.is_empty()) {
        (true, _) => format!("/{}", parts.join("/")),
        (false, true) => ".".into(),
        (false, false) => parts.join("/"),
    }
}

fn sha40(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn env_name(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// qemu's -m syntax: Digits, then K, M, G or T, then B or iB, each of the
/// two optional, in any case.
fn mem_size(s: &str) -> bool {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    let mut rest = &s[digits..];
    if let Some(c) = rest.chars().next()
        && "KMGTkmgt".contains(c)
    {
        rest = &rest[1..];
    }
    rest.is_empty() || rest.eq_ignore_ascii_case("b") || rest.eq_ignore_ascii_case("ib")
}

/// One entry's table, each key one it knows.
struct Fields<'a> {
    table: &'a Table,
    at: String,
}

impl<'a> Fields<'a> {
    fn new(table: &'a Table, at: String, known: &[&str]) -> Result<Fields<'a>, String> {
        let mut extra: Vec<&str> = table.keys().map(String::as_str).filter(|k| !known.contains(k)).collect();
        extra.sort_unstable();
        if !extra.is_empty() {
            return Err(format!("{at}: unknown keys {}", listed(&extra)));
        }
        Ok(Fields { table, at })
    }

    fn wrong(&self, key: &str, v: &Value, kind: &str) -> String {
        format!("{}.{key} = {v}: expected a {kind}", self.at)
    }

    fn text(&self, key: &str, into: &mut String) -> Result<(), String> {
        match self.table.get(key) {
            None => Ok(()),
            Some(Value::String(s)) => {
                into.clone_from(s);
                Ok(())
            }
            Some(v) => Err(self.wrong(key, v, "str")),
        }
    }

    /// A string, read as a list of one, or a list of strings.
    fn texts(&self, key: &str, into: &mut Vec<String>) -> Result<(), String> {
        match self.table.get(key) {
            None => Ok(()),
            Some(Value::String(s)) => {
                *into = vec![s.clone()];
                Ok(())
            }
            Some(Value::Array(items)) => {
                *into = items
                    .iter()
                    .map(|v| match v {
                        Value::String(s) => Ok(s.clone()),
                        other => Err(self.wrong(key, other, "str")),
                    })
                    .collect::<Result<_, _>>()?;
                Ok(())
            }
            Some(v) => Err(self.wrong(key, v, "tuple")),
        }
    }

    fn int(&self, key: &str, into: &mut i64) -> Result<(), String> {
        match self.table.get(key) {
            None => Ok(()),
            Some(Value::Integer(n)) => {
                *into = *n;
                Ok(())
            }
            Some(v) => Err(self.wrong(key, v, "int")),
        }
    }

    fn flag(&self, key: &str, into: &mut bool) -> Result<(), String> {
        match self.table.get(key) {
            None => Ok(()),
            Some(Value::Boolean(b)) => {
                *into = *b;
                Ok(())
            }
            Some(v) => Err(self.wrong(key, v, "bool")),
        }
    }
}

/// The label an entry's refusals name it by.
fn label_of(raw: &Table) -> String {
    match raw.get("label") {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => "?".into(),
    }
}

/// The CI jobs a ticket's head names, held to its kernels: A git kernel is
/// one of the CI's by its url and the ref it was taken from.
fn ci_of(head: &Table, kernels: &[Kernel], home: &Path) -> Result<Option<Ci>, String> {
    let raw = match head.get("ci") {
        None => return Ok(None),
        Some(Value::Table(raw)) => raw,
        Some(v) => return Err(format!("ticket.ci = {v}: expected a table, {{ workflow = \"URL\", jobs = [\"JOB\"] }}")),
    };
    let f = Fields::new(raw, "ticket.ci".into(), &CI_KEYS)?;
    let mut ci = Ci { workflow: String::new(), jobs: Vec::new(), kernels: Vec::new() };
    f.text("workflow", &mut ci.workflow)?;
    f.texts("jobs", &mut ci.jobs)?;
    if !ci.workflow.starts_with("https://") {
        ci.workflow = expand(&ci.workflow, home);
        if !ci.workflow.starts_with('/') {
            return Err(format!("ticket.ci.workflow {}: an https:// URL, or a path from / or ~", quoted(&ci.workflow)));
        }
    }
    if ci.jobs.is_empty() || ci.jobs.iter().any(String::is_empty) {
        return Err("ticket.ci.jobs names the jobs whose matrices hold the kernels".into());
    }
    let built: Vec<&Kernel> = kernels.iter().filter(|k| k.kind == "git").collect();
    if let Some(k) = built.iter().find(|k| k.branch.is_empty()) {
        return Err(format!("kernel {}: a ticket held to its CI names each kernel's ref, the tag the CI's matrix gives it", k.label));
    }
    ci.kernels = built.iter().map(|k| (k.url.clone(), k.branch.clone())).collect();
    Ok(Some(ci))
}

fn kernel_of(raw: &Table, home: &Path) -> Result<Kernel, String> {
    let f = Fields::new(raw, format!("kernel {}", label_of(raw)), &KERNEL_KEYS)?;
    let mut k = Kernel::default();
    f.text("label", &mut k.label)?;
    f.text("kind", &mut k.kind)?;
    f.text("url", &mut k.url)?;
    f.text("sha", &mut k.sha)?;
    f.text("ref", &mut k.branch)?;
    f.texts("mirrors", &mut k.mirrors)?;
    f.texts("config", &mut k.config)?;
    f.text("cc", &mut k.cc)?;
    f.texts("env", &mut k.env)?;
    f.text("image", &mut k.image)?;
    f.text("modules", &mut k.modules)?;
    f.text("note", &mut k.note)?;
    k.image = expand(&k.image, home);
    k.modules = expand(&k.modules, home);
    if k.kind == "running" {
        if let Some(key) = raw.keys().find(|key| !["label", "kind", "note"].contains(&key.as_str())) {
            return Err(format!("kernel {}: running is the kernel this box runs, found by its release, and takes no {key}", k.label));
        }
        k = running(k);
    }
    Ok(k)
}

/// The kernel this box runs, as the image kernel it is. The effective ticket
/// names the files, so a result says which kernel it was.
fn running(k: Kernel) -> Kernel {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let (image, modules) = installed(Path::new("/"), release.trim());
    Kernel { kind: "image".into(), image, modules, ..k }
}

/// The image and the modules of the kernel `release` as a box at `root` has
/// them: The image beside its modules, where a package installs it, or in
/// /boot under its release. Where neither is there the first is named.
pub fn installed(root: &Path, release: &str) -> (String, String) {
    let modules = root.join("usr/lib/modules").join(release);
    let (beside, boot) = (modules.join("vmlinuz"), root.join("boot").join(format!("vmlinuz-{release}")));
    let image = if !beside.is_file() && boot.is_file() { boot } else { beside };
    (image.display().to_string(), modules.display().to_string())
}

fn scheduler_of(raw: &Table, home: &Path) -> Result<Scheduler, String> {
    let f = Fields::new(raw, format!("scheduler {}", label_of(raw)), &SCHEDULER_KEYS)?;
    let mut s = Scheduler::default();
    f.text("label", &mut s.label)?;
    f.text("kind", &mut s.kind)?;
    f.text("repo", &mut s.repo)?;
    f.text("url", &mut s.url)?;
    f.texts("mirrors", &mut s.mirrors)?;
    f.text("ref", &mut s.branch)?;
    f.text("commit", &mut s.commit)?;
    f.text("worktree", &mut s.worktree)?;
    f.text("path", &mut s.path)?;
    f.text("package", &mut s.package)?;
    f.text("binary", &mut s.binary)?;
    f.texts("objects", &mut s.objects)?;
    f.texts("presets", &mut s.presets)?;
    f.texts("args", &mut s.args)?;
    f.text("ops", &mut s.ops)?;
    match raw.get("sha256") {
        None => {}
        Some(Value::Table(pins)) => {
            for (path, hex) in pins {
                match hex {
                    Value::String(h) => s.sha256.push((path.clone(), h.clone())),
                    other => return Err(f.wrong("sha256", other, "str")),
                }
            }
            s.sha256.sort();
        }
        Some(other) => return Err(f.wrong("sha256", other, "dict")),
    }
    f.texts("inputs", &mut s.inputs)?;
    f.text("note", &mut s.note)?;
    Ok(placed(s, home))
}

/// `s` with each of its host paths under `home` where it opens with ~.
fn placed(mut s: Scheduler, home: &Path) -> Scheduler {
    s.repo = expand(&s.repo, home);
    s.worktree = expand(&s.worktree, home);
    if s.kind == "binary" {
        s.binary = expand(&s.binary, home);
        s.presets = s.presets.iter().map(|p| expand(p, home)).collect();
    }
    s.objects = s.objects.iter().map(|o| expand(o, home)).collect();
    s.inputs = s.inputs.iter().map(|p| expand(p, home)).collect();
    s
}

fn expect_of(raw: &Table) -> Result<Expect, String> {
    let f = Fields::new(raw, "expect".into(), &EXPECT_KEYS)?;
    let mut e = Expect::default();
    f.texts("kernels", &mut e.kernels)?;
    f.texts("schedulers", &mut e.schedulers)?;
    f.text("veristat", &mut e.veristat)?;
    f.texts("fail_progs", &mut e.fail_progs)?;
    f.text("error", &mut e.error)?;
    f.text("attach", &mut e.attach)?;
    f.text("phases", &mut e.phases)?;
    f.text("detach", &mut e.detach)?;
    f.text("exit", &mut e.exit)?;
    Ok(e)
}

fn run_of(raw: &Table) -> Result<TicketRun, String> {
    let f = Fields::new(raw, "run".into(), &RUN_KEYS)?;
    let mut r = TicketRun::default();
    f.int("smp", &mut r.smp)?;
    f.int("threads", &mut r.threads)?;
    f.int("sockets", &mut r.sockets)?;
    f.int("numa", &mut r.numa)?;
    f.text("mem", &mut r.mem)?;
    f.int("duration", &mut r.duration)?;
    f.int("reps", &mut r.reps)?;
    f.texts("phases", &mut r.phases)?;
    f.int("attach_hold_s", &mut r.attach_hold_s)?;
    f.int("timeout", &mut r.timeout)?;
    f.int("stall_s", &mut r.stall_s)?;
    f.flag("pin_vcpus", &mut r.pin_vcpus)?;
    f.flag("kvm", &mut r.kvm)?;
    f.text("append", &mut r.append)?;
    match raw.get("scratch") {
        None => {}
        Some(Value::Table(scratch)) => {
            let s = Fields::new(scratch, "run.scratch".into(), &SCRATCH_KEYS)?;
            s.text("fs", &mut r.scratch_fs)?;
            s.int("iops", &mut r.scratch_iops)?;
        }
        Some(v) => return Err(f.wrong("scratch", v, "table")),
    }
    Ok(r)
}

fn bench_of(raw: &Table, home: &Path) -> Result<TicketBench, String> {
    let f = Fields::new(raw, "bench".into(), &BENCH_KEYS)?;
    let mut b = TicketBench::default();
    f.text("name", &mut b.name)?;
    f.texts("cells", &mut b.cells)?;
    f.int("iterations", &mut b.iterations)?;
    f.texts("probes", &mut b.probes)?;
    f.texts("maps", &mut b.maps)?;
    f.flag("trace", &mut b.trace)?;
    // A bench's file may open with ~, as any path of a ticket may.
    if b.name.starts_with('~') {
        b.name = expand(&b.name, home);
    }
    Ok(b)
}

/// The [[NAME]] tables of `raw`.
fn tables<'a>(raw: &'a Table, name: &str) -> Result<Vec<&'a Table>, String> {
    let refused = || format!("{name}: write each one as a [[{name}]] table");
    match raw.get(name) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| match v {
                Value::Table(t) => Ok(t),
                _ => Err(refused()),
            })
            .collect(),
        Some(_) => Err(refused()),
    }
}

/// What the file at `path` holds, for [`is_ticket`] and [`ticket_of`]: A
/// ticket's file is read once, a pipe giving its bytes one time.
pub fn read_ticket(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("ticket {}: {}", path.display(), reason(&e)))
}

/// Whether `bytes` are a ticket's: TOML with a [ticket] table, which no
/// guest's file has.
pub fn is_ticket(bytes: &[u8]) -> bool {
    let read = std::str::from_utf8(bytes).ok().and_then(|text| text.parse::<Table>().ok());
    read.is_some_and(|raw| raw.get("ticket").is_some_and(Value::is_table))
}

/// The ticket at `path`, as [`ticket_of`] gives the one its bytes hold.
pub fn load_ticket(path: &Path, home: &Path) -> Result<Ticket, String> {
    ticket_of(&read_ticket(path)?, path, home)
}

/// The ticket `bytes` hold, read from `path`, held to every rule a ticket
/// keeps, each path in it that opens with ~ under `home`. Whether this box
/// holds the files it names is [`overlaid`]'s to say, once the command line
/// has narrowed the matrix.
pub fn ticket_of(bytes: &[u8], path: &Path, home: &Path) -> Result<Ticket, String> {
    let at = path.display();
    let text = std::str::from_utf8(bytes).map_err(|e| format!("ticket {at} is not valid TOML: {e}"))?;
    let raw: Table = toml::from_str(text).map_err(|e| format!("ticket {at} is not valid TOML: {}", e.to_string().trim_end()))?;
    let empty = Table::new();
    let section = |name: &str| match raw.get(name) {
        None => Ok(&empty),
        Some(Value::Table(t)) => Ok(t),
        Some(_) => Err(format!("ticket {at}: [ticket], [run] and [bench] are tables")),
    };
    let (head, run) = (section("ticket")?, section("run")?);
    let bench = match raw.get("bench") {
        None => None,
        Some(_) => Some(bench_of(section("bench")?, home)?),
    };
    let said = |key: &str| match head.get(key) {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(v) => Err(format!("ticket.{key} = {v}: expected a str")),
    };
    let kernels = tables(&raw, "kernel")?.into_iter().map(|k| kernel_of(k, home)).collect::<Result<Vec<_>, _>>()?;
    let mut run = run_of(run)?;
    if bench.is_some() {
        // The bench's cells are the load.
        run.phases = bench_phases(&run.phases);
    }
    let t = Ticket {
        id: said("id")?,
        url: said("url")?,
        title: said("title")?,
        ci: ci_of(head, &kernels, home)?,
        kernels,
        schedulers: tables(&raw, "scheduler")?.into_iter().map(|s| scheduler_of(s, home)).collect::<Result<_, _>>()?,
        expects: tables(&raw, "expect")?.into_iter().map(expect_of).collect::<Result<_, _>>()?,
        run,
        bench,
        source: fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()).display().to_string(),
    };
    rules(&t)?;
    Ok(t)
}

/// `t`, refused where it breaks a rule a ticket keeps or names a kernel's
/// file this box does not hold.
pub fn validate_ticket(t: Ticket) -> Result<Ticket, String> {
    rules(&t)?;
    present(&t)?;
    Ok(t)
}

/// Each scheduler of `t` that is a program by its path which this box does
/// not hold. A program still to be built breaks no rule of its ticket: It
/// is a lack of the box, and the ticket reads as sound without it.
pub fn unbuilt(t: &Ticket) -> Vec<String> {
    let gone = t.schedulers.iter().filter(|s| s.kind == "binary" && !Path::new(&s.binary).is_file());
    gone.map(|s| format!("scheduler {}: binary {} not found", s.label, quoted(&s.binary))).collect()
}

/// The files `t`'s kernels name as they stand, an image kernel's image and
/// modules, each on this box.
fn present(t: &Ticket) -> Result<(), String> {
    for k in t.kernels.iter().filter(|k| k.kind == "image") {
        if !Path::new(&k.image).is_file() {
            return Err(format!("kernel {}: image {} not found{}", k.label, quoted(&k.image), there_now(&k.image)));
        }
        if !k.modules.is_empty() && !Path::new(&k.modules).is_dir() {
            return Err(format!("kernel {}: modules {} not a directory", k.label, quoted(&k.modules)));
        }
    }
    Ok(())
}

/// The versions of a kernel that stand where the one `image` names stood,
/// as an update leaves them until the box is rebooted: Empty where there is
/// none.
fn there_now(image: &str) -> String {
    let path = Path::new(image);
    let (Some(file), Some(versions)) = (path.file_name(), path.parent().and_then(Path::parent)) else { return String::new() };
    let mut there: Vec<String> =
        fs::read_dir(versions).into_iter().flatten().flatten().filter(|e| e.path().join(file).is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    there.sort();
    match there.is_empty() {
        true => String::new(),
        false => format!(": {} holds {}, as an update leaves it until a reboot", versions.display(), there.join(" and ")),
    }
}

/// What a ticket's own words hold to, whatever this box holds.
fn rules(t: &Ticket) -> Result<(), String> {
    if t.id.is_empty() {
        return Err("ticket.id is required".into());
    }
    let kernel_labels: Vec<&str> = t.kernels.iter().map(|k| k.label.as_str()).collect();
    let scheduler_labels: Vec<&str> = t.schedulers.iter().map(|s| s.label.as_str()).collect();
    for (group, labels) in [("kernel", &kernel_labels), ("scheduler", &scheduler_labels)] {
        let mut dup: Vec<&str> = labels.iter().copied().filter(|x| labels.iter().filter(|y| *y == x).count() > 1).collect();
        dup.sort_unstable();
        dup.dedup();
        if !dup.is_empty() {
            return Err(format!("duplicate {group} labels: {}", listed(&dup)));
        }
        if labels.is_empty() {
            return Err(format!("no {group}s in the matrix"));
        }
        // A run directory is named <slug(kernel)>__<slug(scheduler)>.
        let mut named: Vec<(String, &str)> = Vec::new();
        for x in labels.iter().copied() {
            if x.is_empty() {
                return Err(format!("a {group} has no label"));
            }
            let name = slug(x);
            if name.contains("__") {
                return Err(format!("{group} label {}: '__' separates the kernel from the scheduler in run directory names", quoted(x)));
            }
            match named.iter().find(|(n, _)| *n == name) {
                Some((_, other)) if *other != x => {
                    return Err(format!("{group} labels {} and {} share the run directory name {}", quoted(other), quoted(x), quoted(&name)));
                }
                Some(_) => {}
                None => named.push((name, x)),
            }
        }
    }
    for k in &t.kernels {
        match k.kind.as_str() {
            "git" => {
                if !sha40(&k.sha) {
                    return Err(format!("kernel {}: sha must be the full 40-hex commit", k.label));
                }
                if k.url.is_empty() {
                    return Err(format!("kernel {}: git kernels need url", k.label));
                }
                if k.cc != "gcc" && k.cc != "clang" {
                    return Err(format!("kernel {}: cc is gcc or clang", k.label));
                }
                for e in &k.env {
                    let name = e.split_once('=').map(|(n, _)| n);
                    if !name.is_some_and(|n| env_name(n) && !RIG_ENV.contains(&n)) {
                        return Err(format!(
                            "kernel {}: env {}: VAR=VALUE, VAR not one the rig sets itself ({})",
                            k.label,
                            quoted(e),
                            RIG_ENV.join(", ")
                        ));
                    }
                }
            }
            "image" => {
                if k.image.is_empty() {
                    return Err(format!("kernel {}: image {} not found", k.label, quoted(&k.image)));
                }
            }
            _ => return Err(format!("kernel {}: kind is git, image or running", k.label)),
        }
    }
    for s in &t.schedulers {
        if !s.inputs.is_empty() && s.kind != "cargo" {
            return Err(format!("scheduler {}: inputs are for cargo builds", s.label));
        }
        let under = |p: &String| !p.is_empty() && !p.starts_with('/') && !p.split('/').any(|part| part == "..");
        if let Some(bad) = s.presets.iter().find(|p| !if s.kind == "cargo" { under(p) } else { p.starts_with('/') }) {
            let place = if s.kind == "cargo" { "a path under the crate" } else { "a path from / or ~" };
            return Err(format!("scheduler {}: preset {}: {place}", s.label, quoted(bad)));
        }
        if !s.presets.is_empty() && (s.kind == "none" || s.kind == "binary" && s.objects.is_empty()) {
            return Err(format!("scheduler {}: presets are set for veristat over its objects, and it names none", s.label));
        }
        match s.kind.as_str() {
            "cargo" => {
                if !s.worktree.is_empty() {
                    if !s.commit.is_empty() || !s.repo.is_empty() || !s.url.is_empty() || !s.mirrors.is_empty() || !s.branch.is_empty() {
                        return Err(format!(
                            "scheduler {}: a worktree builds as it stands; repo, url, mirrors, ref and commit belong to a commit build",
                            s.label
                        ));
                    }
                } else if s.commit.is_empty() || (s.repo.is_empty() && s.url.is_empty()) {
                    return Err(format!("scheduler {}: cargo needs a commit with repo or url, or a worktree", s.label));
                }
                if !s.commit.is_empty() && !sha40(&s.commit) {
                    return Err(format!("scheduler {}: commit must be the full 40-hex SHA", s.label));
                }
                if s.binary.is_empty() {
                    return Err(format!("scheduler {}: cargo needs the built binary name", s.label));
                }
            }
            "binary" => {
                if s.binary.is_empty() {
                    return Err(format!("scheduler {}: binary {} not found", s.label, quoted(&s.binary)));
                }
            }
            "none" => {}
            _ => return Err(format!("scheduler {}: kind is cargo, binary or none", s.label)),
        }
    }
    for e in &t.expects {
        let unknown = |of: &[String], known: &[&str]| -> Vec<String> { of.iter().filter(|x| *x != "*" && !known.contains(&x.as_str())).cloned().collect() };
        let mut bad = unknown(&e.kernels, &kernel_labels);
        bad.extend(unknown(&e.schedulers, &scheduler_labels));
        bad.sort();
        bad.dedup();
        if !bad.is_empty() {
            return Err(format!("expect names unknown labels: {}", listed(&bad)));
        }
        if !e.exit.is_empty() && !exit_word(&e.exit) {
            return Err(format!("expect.exit {} is how a scheduler's program ends: 0, nonzero, another status or a signal such as sig6", quoted(&e.exit)));
        }
    }
    validate_run(t)
}

/// A word of a ticket's bench that PRISM's binary in the guest is started
/// with: One word of one line, with no comma to part it.
fn one_word(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control() || c == ',')
}

fn validate_bench(t: &Ticket) -> Result<(), String> {
    let names = t.run.phases.iter().any(|p| p == BENCH_PHASE);
    let Some(b) = &t.bench else {
        return if names { Err(format!("{BENCH_PHASE} is the phase a ticket's bench runs in, and this ticket names no bench: Add --bench NAME or a [bench]")) } else { Ok(()) };
    };
    if b.name.is_empty() || b.name.chars().any(char::is_control) {
        return Err("bench.name is one of PRISM's benches by its name, or a bench file's path".into());
    }
    if let Some(cell) = b.cells.iter().find(|cell| !one_word(cell)) {
        return Err(format!("bench.cells {}: A cell is named by one word", quoted(cell)));
    }
    if let Some(set) = b.probes.iter().find(|set| !one_word(set)) {
        return Err(format!("bench.probes {}: A probe set is named by one word", quoted(set)));
    }
    if let Some(field) = b.maps.iter().find(|field| !one_word(field)) {
        return Err(format!("bench.maps {}: A map's field is named by one word, MAP or MAP.FIELD", quoted(field)));
    }
    if b.iterations < 0 {
        return Err(format!("bench.iterations {} is the timed runs of each cell, or 0 for the bench's own", b.iterations));
    }
    if !b.trace && !b.probes.is_empty() {
        return Err("bench.probes arms the recorded draws, which trace = false takes away".into());
    }
    if t.run.reps != 1 {
        return Err(format!("a ticket's bench runs every iteration of a cell in one boot, and run.reps is {}: Give the runs as bench.iterations", t.run.reps));
    }
    if !names {
        return Err(format!("a ticket's bench runs in its {BENCH_PHASE} phase, which run.phases does not name"));
    }
    if let Some(load) = t.run.phases.iter().find(|p| LOAD_PHASES.contains(&p.as_str())) {
        return Err(format!("a ticket's bench runs in the load phases' place, and run.phases names {load}"));
    }
    Ok(())
}

/// `phases` as a ticket with a bench runs them: The bench's phase in the
/// load phases' place, ahead of whatever follows them.
fn bench_phases(phases: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = phases.iter().filter(|p| !LOAD_PHASES.contains(&p.as_str()) && *p != BENCH_PHASE).cloned().collect();
    let after = ["offline", "stall", "sysrq", "flap", "detach", "widen"];
    let at = kept.iter().position(|p| after.contains(&p.as_str())).unwrap_or(kept.len());
    kept.insert(at, BENCH_PHASE.into());
    kept
}

fn validate_run(t: &Ticket) -> Result<(), String> {
    let r = &t.run;
    let known = || format!("{}, and where named {}, {}", PHASES.join(", "), HOTPLUG_PHASES.join(", "), ENDING_PHASES.join(", "));
    if r.phases.is_empty() {
        return Err(format!("run.phases is empty; name at least one of {}", known()));
    }
    let mut bad: Vec<&str> = r.phases.iter().map(String::as_str).filter(|p| !PHASES.contains(p) && !phase_counts(p)).collect();
    bad.sort_unstable();
    bad.dedup();
    if !bad.is_empty() {
        return Err(format!("unknown phases {}; known: {}", listed(&bad), known()));
    }
    validate_bench(t)?;
    let names = |phase: &str| r.phases.iter().any(|p| p == phase);
    if names("flap") && !names("detach") {
        return Err("flap takes a CPU offline and back while the scheduler's detach runs: Add detach".into());
    }
    if names("widen") && !names("narrow") {
        return Err("widen brings back the CPUs narrow took offline: Add narrow".into());
    }
    let offlining: Vec<&str> = ["narrow", "offline", "flap"].into_iter().filter(|p| names(p)).collect();
    if !offlining.is_empty() && r.smp < 2 {
        return Err(format!("phases {} take a CPU offline, and run.smp is {}", offlining.join(", "), r.smp));
    }
    if names("stall") && r.smp < 2 {
        return Err(format!("stall holds a CPU by a real-time thread, and run.smp is {}", r.smp));
    }
    let ending: Vec<&str> = ENDING_PHASES.into_iter().chain(["detach"]).filter(|p| names(p)).collect();
    if ending.len() > 1 {
        return Err(format!("phases {} each end the scheduler: Name one of them", ending.join(", ")));
    }
    let gated: Vec<&str> =
        r.phases.iter().map(String::as_str).filter(|p| LOAD_PHASES.contains(p) || ENDING_PHASES.contains(p) || ["offline", "flap", "detach", BENCH_PHASE].contains(p)).collect();
    if !gated.is_empty() && !r.phases.iter().any(|p| p == "attach") && t.schedulers.iter().any(|s| s.kind != "none") {
        return Err(format!(
            "phases {} run only under an attached scheduler: Add attach, or a cargo or binary scheduler skips every one of them",
            gated.join(", ")
        ));
    }
    if !(1..=MAX_DURATION).contains(&r.duration) {
        return Err(format!("run.duration {} is outside 1..{MAX_DURATION} seconds", r.duration));
    }
    for (name, v) in [("smp", r.smp), ("threads", r.threads), ("numa", r.numa), ("reps", r.reps), ("timeout", r.timeout)] {
        if v < 1 {
            return Err(format!("run.{name} must be at least 1"));
        }
    }
    if r.attach_hold_s < 0 || r.attach_hold_s >= r.timeout {
        return Err(format!("run.attach_hold_s {} is the seconds a scheduler's load is held still, 0 for none and under run.timeout {}", r.attach_hold_s, r.timeout));
    }
    if r.attach_hold_s > 0 && !names("attach") {
        return Err("run.attach_hold_s holds a scheduler's load still in its attach: Add attach".into());
    }
    if r.sockets < 0 {
        return Err(format!("run.sockets {} is the guest's sockets, or 0 for one a NUMA node", r.sockets));
    }
    if r.sockets % r.numa != 0 {
        return Err(format!("run.sockets {} is not a multiple of run.numa {}: A node holds whole sockets", r.sockets, r.numa));
    }
    let per_node = i128::from(r.socket_count()) * i128::from(r.threads);
    if i128::from(r.smp) % per_node != 0 {
        let of = if r.sockets > 0 { "sockets" } else { "numa" };
        return Err(format!("run.smp {} is not a multiple of {of}*threads = {per_node}", r.smp));
    }
    if r.stall_s != 0 && r.stall_s < MIN_STALL {
        return Err(format!("run.stall_s is 0 (off) or at least {MIN_STALL} seconds"));
    }
    if !mem_size(&r.mem) {
        return Err(format!("run.mem {} is not a size such as 4G or 4096M", quoted(&r.mem)));
    }
    if guest::mkfs(&r.scratch_fs).is_none() {
        return Err(format!("run.scratch.fs {} is no file system PRISM makes on the scratch disk: ext4 or xfs", quoted(&r.scratch_fs)));
    }
    if r.scratch_iops < 0 {
        return Err(format!("run.scratch.iops {} is the operations a second the scratch disk is throttled to, or 0 for no throttle", r.scratch_iops));
    }
    // A kernel built here has in it what its config names, and the rig's
    // fragment names ext4 alone.
    let builtin = format!("CONFIG_{}_FS=y", r.scratch_fs.to_uppercase());
    if r.scratch_fs != "ext4"
        && let Some(k) = t.kernels.iter().find(|k| k.kind == "git" && !k.config.iter().any(|line| line.trim() == builtin))
    {
        return Err(format!("{}: run.scratch.fs is {}, which a kernel built here mounts only with {builtin} among its config lines", k.label, r.scratch_fs));
    }
    // The first process reads its own words off the same line, and a line
    // break would end the kernel's.
    if let Some(word) = r.append.split_whitespace().find(|word| word.starts_with("vmm.")) {
        return Err(format!("run.append {}: The vmm. words are PRISM's own to the guest's first process", quoted(word)));
    }
    if r.append.chars().any(char::is_control) {
        return Err("run.append is the kernel's own words on one line".into());
    }
    Ok(())
}

/// The KEY=VALUE options after a --kernel or --scheduler spec's head: Each
/// of `single` once, its last value kept, and each of `multi` collected in
/// order.
fn options<'a>(arg: &str, opts: &[&'a str], single: &[&str], multi: &[&str]) -> Result<Vec<(&'a str, &'a str)>, String> {
    let mut got = Vec::new();
    for o in opts.iter().copied().filter(|o| !o.is_empty()) {
        match o.split_once('=') {
            Some((k, v)) if single.contains(&k) || multi.contains(&k) => got.push((k, v)),
            _ => {
                let mut known: Vec<&str> = single.iter().chain(multi).copied().collect();
                known.sort_unstable();
                return Err(format!("{}: unknown option {}; known: {}", quoted(arg), quoted(o), known.join(", ")));
            }
        }
    }
    Ok(got)
}

fn last<'a>(got: &[(&str, &'a str)], key: &str) -> Option<&'a str> {
    got.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

fn every(got: &[(&str, &str)], key: &str) -> Vec<String> {
    got.iter().filter(|(k, _)| *k == key).map(|(_, v)| v.to_string()).collect()
}

/// A kernel as --kernel gives it: LABEL=git:URL@SHA[#REF] with mirror=,
/// config= and env= repeatable and cc= and note=, LABEL=image:PATH with
/// modules= and note=, or LABEL=running, the kernel this box runs, with
/// note=. No option's value carries a comma.
pub fn parse_kernel(arg: &str, home: &Path) -> Result<Kernel, String> {
    let (label, rest) = arg.split_once('=').unwrap_or((arg, ""));
    let (kind, body) = match rest.strip_prefix("running") {
        Some(opts) if opts.is_empty() || opts.starts_with(',') => ("running", opts),
        // Only that form is the kernel this box runs.
        Some(_) => (rest, ""),
        None => rest.split_once(':').unwrap_or((rest, "")),
    };
    let mut words = body.split(',');
    let head = words.next().unwrap_or("");
    let opts: Vec<&str> = words.collect();
    let mut k = Kernel { label: label.into(), kind: kind.into(), ..Kernel::default() };
    match kind {
        "git" => {
            let got = options(arg, &opts, &["cc", "note"], &["mirror", "config", "env"])?;
            let (head, branch) = head.split_once('#').unwrap_or((head, ""));
            let (url, sha) = head.rsplit_once('@').unwrap_or(("", head));
            k.url = url.into();
            k.sha = sha.into();
            k.branch = branch.into();
            k.mirrors = every(&got, "mirror");
            k.config = every(&got, "config");
            k.env = every(&got, "env");
            if let Some(cc) = last(&got, "cc") {
                k.cc = cc.into();
            }
            if let Some(note) = last(&got, "note") {
                k.note = note.into();
            }
        }
        "image" => {
            let got = options(arg, &opts, &["modules", "note"], &[])?;
            k.image = expand(head, home);
            k.modules = expand(last(&got, "modules").unwrap_or(""), home);
            k.note = last(&got, "note").unwrap_or("").into();
        }
        "running" => {
            let got = options(arg, &opts, &["note"], &[])?;
            k.note = last(&got, "note").unwrap_or("").into();
            k = running(k);
        }
        _ => return Err(format!("--kernel {}: LABEL=git:URL@SHA[#REF][,opt]..., LABEL=image:PATH[,opt]... or LABEL=running[,opt]", quoted(arg))),
    }
    Ok(k)
}

/// REPO@COMMIT[:SUBDIR], the commit 7 to 64 hex digits after the last @
/// that leaves one: The repository, the commit and the directory under it.
fn commit_form(head: &str) -> Option<(&str, &str, &str)> {
    for (at, _) in head.rmatch_indices('@') {
        let (src, rest) = (&head[..at], &head[at + 1..]);
        let hex = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        let tail = &rest[hex..];
        if !src.is_empty() && (7..=64).contains(&hex) && (tail.is_empty() || tail.starts_with(':')) {
            return Some((src, &rest[..hex], tail.strip_prefix(':').unwrap_or("")));
        }
    }
    None
}

/// Whether `src` names a remote: SCHEME://... or USER@HOST:PATH.
fn remote(src: &str) -> bool {
    let scheme = src.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && src
            .find("://")
            .is_some_and(|at| src[..at].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)));
    let scp = src.split_once('@').is_some_and(|(user, host)| {
        !user.is_empty() && !user.contains('/') && host.split_once(':').is_some_and(|(h, _)| !h.is_empty() && !h.contains('/'))
    });
    scheme || scp
}

/// A scheduler as --scheduler gives it: LABEL=cargo:DIR, a worktree as it
/// stands; LABEL=cargo:REPO@COMMIT[:SUBDIR], a commit exported, REPO a
/// remote or a local repository; LABEL=binary:PATH with obj= repeatable; or
/// LABEL=none, the kernel's own. Options bin=, pkg=, ops=, note= and ref=,
/// and arg=, sha256=RELPATH:HEX, mirror=, input= and preset= repeatable, each
/// kind taking its own. No option's value carries a comma.
pub fn parse_scheduler(arg: &str, home: &Path) -> Result<Scheduler, String> {
    let (label, rest) = arg.split_once('=').unwrap_or((arg, ""));
    let (kind, head, opts): (&str, &str, Vec<&str>) = if rest == "none" || rest.starts_with("none,") {
        ("none", "", rest.split(',').skip(1).collect())
    } else {
        let (kind, body) = rest.split_once(':').unwrap_or((rest, ""));
        let mut words = body.split(',');
        (kind, words.next().unwrap_or(""), words.collect())
    };
    let got = match kind {
        "none" => options(arg, &opts, &["ops", "note"], &["arg"])?,
        "cargo" => options(arg, &opts, &["bin", "pkg", "ops", "note", "ref"], &["arg", "sha256", "mirror", "input", "preset"])?,
        "binary" => options(arg, &opts, &["ops", "note"], &["obj", "arg", "sha256", "preset"])?,
        _ => return Err(format!("--scheduler {}: kind is cargo, binary or none", quoted(arg))),
    };
    let mut s = Scheduler { label: label.into(), kind: kind.into(), args: every(&got, "arg"), presets: every(&got, "preset"), ..Scheduler::default() };
    s.ops = last(&got, "ops").unwrap_or("").into();
    s.note = last(&got, "note").unwrap_or("").into();
    for pin in every(&got, "sha256") {
        match pin.rsplit_once(':') {
            Some((rel, hex)) if !rel.is_empty() => match s.sha256.iter_mut().find(|(p, _)| p == rel) {
                Some(have) => have.1 = hex.into(),
                None => s.sha256.push((rel.into(), hex.into())),
            },
            _ => return Err(format!("{}: sha256={} is RELPATH:HEX", quoted(arg), quoted(&pin))),
        }
    }
    s.sha256.sort();
    match kind {
        "cargo" => {
            s.binary = last(&got, "bin").unwrap_or("").into();
            s.inputs = every(&got, "input");
            s.mirrors = every(&got, "mirror");
            s.branch = last(&got, "ref").unwrap_or("").into();
            s.package = last(&got, "pkg").unwrap_or("").into();
            match commit_form(head) {
                Some((src, commit, sub)) => {
                    s.commit = commit.into();
                    s.path = if sub.is_empty() { ".".into() } else { sub.into() };
                    if remote(src) {
                        s.url = src.into();
                    } else {
                        s.repo = src.into();
                    }
                }
                None => s.worktree = head.into(),
            }
        }
        "binary" => {
            s.binary = head.into();
            s.objects = every(&got, "obj");
        }
        _ => {}
    }
    Ok(placed(s, home))
}

/// `t` with what the command line lays over it: A kernel or scheduler of a
/// label the ticket has replaces that one, the matrix narrows to the labels
/// --only-* names, dropping them from every expectation and an expectation
/// left naming none, and each run field given replaces the ticket's. What
/// is left is held to a ticket's rules and to the files it names being on
/// this box, so a kernel or a scheduler the narrowing leaves out is not
/// looked for.
pub fn overlaid(t: Ticket, o: &Overrides) -> Result<Ticket, String> {
    let known_kernels: Vec<&str> = t.kernels.iter().map(|k| k.label.as_str()).chain(o.kernels.iter().map(|k| k.label.as_str())).collect();
    let known_schedulers: Vec<&str> = t.schedulers.iter().map(|s| s.label.as_str()).chain(o.schedulers.iter().map(|s| s.label.as_str())).collect();
    for (flag, only, known) in [("--only-kernel", &o.only_kernels, &known_kernels), ("--only-scheduler", &o.only_schedulers, &known_schedulers)] {
        let mut bad: Vec<&str> = only.iter().map(String::as_str).filter(|x| !known.contains(x)).collect();
        bad.sort_unstable();
        bad.dedup();
        if !bad.is_empty() {
            let mut each: Vec<&str> = Vec::new();
            for k in known.iter().copied() {
                if !each.contains(&k) {
                    each.push(k);
                }
            }
            return Err(format!("{flag}: unknown labels {}; known: {}", listed(&bad), each.join(", ")));
        }
    }
    let mut kernels = t.kernels.clone();
    for k in &o.kernels {
        match kernels.iter_mut().find(|x| x.label == k.label) {
            Some(have) => *have = k.clone(),
            None => kernels.push(k.clone()),
        }
    }
    let mut schedulers = t.schedulers.clone();
    for s in &o.schedulers {
        match schedulers.iter_mut().find(|x| x.label == s.label) {
            Some(have) => *have = s.clone(),
            None => schedulers.push(s.clone()),
        }
    }
    let gone = |labels: Vec<&str>, only: &[String]| -> Vec<String> {
        if only.is_empty() { Vec::new() } else { labels.into_iter().filter(|x| !only.iter().any(|o| o == x)).map(String::from).collect() }
    };
    let gone_kernels = gone(kernels.iter().map(|k| k.label.as_str()).collect(), &o.only_kernels);
    let gone_schedulers = gone(schedulers.iter().map(|s| s.label.as_str()).collect(), &o.only_schedulers);
    kernels.retain(|k| !gone_kernels.contains(&k.label));
    schedulers.retain(|s| !gone_schedulers.contains(&s.label));
    let expects = t
        .expects
        .iter()
        .filter_map(|e| {
            let kernels: Vec<String> = e.kernels.iter().filter(|x| !gone_kernels.contains(x)).cloned().collect();
            let schedulers: Vec<String> = e.schedulers.iter().filter(|x| !gone_schedulers.contains(x)).cloned().collect();
            (!kernels.is_empty() && !schedulers.is_empty()).then(|| Expect { kernels, schedulers, ..e.clone() })
        })
        .collect();
    let mut run = t.run.clone();
    let over = |field: &mut i64, by: Option<i64>| {
        if let Some(v) = by {
            *field = v;
        }
    };
    over(&mut run.reps, o.reps);
    over(&mut run.duration, o.duration);
    over(&mut run.smp, o.smp);
    over(&mut run.threads, o.threads);
    over(&mut run.sockets, o.sockets);
    over(&mut run.numa, o.numa);
    over(&mut run.timeout, o.timeout);
    over(&mut run.stall_s, o.stall_s);
    if let Some(mem) = &o.mem {
        run.mem.clone_from(mem);
    }
    if let Some(phases) = &o.phases {
        run.phases.clone_from(phases);
    }
    run.pin_vcpus = o.pin_vcpus.unwrap_or(run.pin_vcpus);
    let mut bench = t.bench.clone();
    if let Some(name) = &o.bench {
        bench.get_or_insert_with(TicketBench::default).name.clone_from(name);
    }
    match bench.as_mut() {
        Some(b) => {
            if let Some(cells) = &o.bench_cells {
                b.cells.clone_from(cells);
            }
            over(&mut b.iterations, o.bench_iterations);
            if let Some(probes) = &o.bench_probes {
                b.probes.clone_from(probes);
            }
            if let Some(maps) = &o.bench_maps {
                b.maps.clone_from(maps);
            }
            b.trace = o.bench_trace.unwrap_or(b.trace);
            // The bench's cells are the load.
            run.phases = bench_phases(&run.phases);
        }
        None => {
            let given = [
                ("--cells", o.bench_cells.is_some()),
                ("--iterations", o.bench_iterations.is_some()),
                ("--probes", o.bench_probes.is_some()),
                ("--maps", o.bench_maps.is_some()),
                ("--no-trace", o.bench_trace.is_some()),
            ];
            if let Some((flag, _)) = given.iter().find(|(_, given)| *given) {
                return Err(format!("{flag} goes with a ticket's bench, and this ticket names none: Add --bench NAME"));
            }
        }
    }
    validate_ticket(Ticket { kernels, schedulers, expects, run, bench, ..t })
}

/// `s` as a TOML basic string.
fn toml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn toml_list(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|s| toml_text(s)).collect::<Vec<_>>().join(", "))
}

/// One field of an entry as the effective ticket writes it.
enum Shown<'a> {
    Text(&'a str),
    List(&'a [String]),
}

/// An entry's fields, each but the label and kind left out where empty.
fn entry(out: &mut Vec<String>, fields: &[(&str, Shown)]) {
    for (key, v) in fields {
        let always = *key == "label" || *key == "kind";
        match v {
            Shown::Text(s) if always || !s.is_empty() => out.push(format!("{key} = {}", toml_text(s))),
            Shown::List(l) if !l.is_empty() => out.push(format!("{key} = {}", toml_list(l))),
            _ => {}
        }
    }
}

/// The effective ticket, the form written beside every result.
pub fn to_toml(t: &Ticket) -> String {
    let source = t.source.lines().collect::<Vec<_>>().join(" ");
    let r = &t.run;
    let mut out = vec![
        "[ticket]".to_string(),
        format!("id = {}", toml_text(&t.id)),
        format!("url = {}", toml_text(&t.url)),
        format!("title = {}", toml_text(&t.title)),
        format!("# source = {source}"),
    ];
    out.extend(t.ci.as_ref().map(|ci| format!("ci = {{ workflow = {}, jobs = {} }}", toml_text(&ci.workflow), toml_list(&ci.jobs))));
    out.extend([
        String::new(),
        "[run]".into(),
        format!("smp = {}", r.smp),
        format!("threads = {}", r.threads),
    ]);
    // A ticket that names no sockets has one a node, and says nothing.
    out.extend((r.sockets > 0).then(|| format!("sockets = {}", r.sockets)));
    out.extend([
        format!("numa = {}", r.numa),
        format!("mem = {}", toml_text(&r.mem)),
        format!("duration = {}", r.duration),
        format!("reps = {}", r.reps),
        format!("phases = {}", toml_list(&r.phases)),
    ]);
    out.extend((r.attach_hold_s > 0).then(|| format!("attach_hold_s = {}", r.attach_hold_s)));
    out.extend([
        format!("timeout = {}", r.timeout),
        format!("stall_s = {}", r.stall_s),
        format!("pin_vcpus = {}", r.pin_vcpus),
        format!("kvm = {}", r.kvm),
        format!("append = {}", toml_text(&r.append)),
        format!("scratch = {{ fs = {}, iops = {} }}", toml_text(&r.scratch_fs), r.scratch_iops),
    ]);
    if let Some(b) = &t.bench {
        out.extend([
            String::new(),
            "[bench]".into(),
            format!("name = {}", toml_text(&b.name)),
            format!("cells = {}", toml_list(&b.cells)),
            format!("iterations = {}", b.iterations),
            format!("probes = {}", toml_list(&b.probes)),
            format!("maps = {}", toml_list(&b.maps)),
            format!("trace = {}", b.trace),
        ]);
    }
    use Shown::{List, Text};
    for k in &t.kernels {
        out.extend([String::new(), "[[kernel]]".into()]);
        entry(
            &mut out,
            &[
                ("label", Text(&k.label)),
                ("kind", Text(&k.kind)),
                ("url", Text(&k.url)),
                ("sha", Text(&k.sha)),
                ("ref", Text(&k.branch)),
                ("mirrors", List(&k.mirrors)),
                ("config", List(&k.config)),
                ("cc", Text(&k.cc)),
                ("env", List(&k.env)),
                ("image", Text(&k.image)),
                ("modules", Text(&k.modules)),
                ("note", Text(&k.note)),
            ],
        );
    }
    for s in &t.schedulers {
        out.extend([String::new(), "[[scheduler]]".into()]);
        entry(
            &mut out,
            &[
                ("label", Text(&s.label)),
                ("kind", Text(&s.kind)),
                ("repo", Text(&s.repo)),
                ("url", Text(&s.url)),
                ("mirrors", List(&s.mirrors)),
                ("ref", Text(&s.branch)),
                ("commit", Text(&s.commit)),
                ("worktree", Text(&s.worktree)),
                ("path", Text(&s.path)),
                ("package", Text(&s.package)),
                ("binary", Text(&s.binary)),
                ("objects", List(&s.objects)),
                ("presets", List(&s.presets)),
                ("args", List(&s.args)),
                ("ops", Text(&s.ops)),
                ("inputs", List(&s.inputs)),
                ("note", Text(&s.note)),
            ],
        );
        if !s.sha256.is_empty() {
            out.push("[scheduler.sha256]".into());
            out.extend(s.sha256.iter().map(|(path, hex)| format!("{} = {}", toml_text(path), toml_text(hex))));
        }
    }
    for e in &t.expects {
        out.extend([String::new(), "[[expect]]".into()]);
        entry(
            &mut out,
            &[
                ("kernels", List(&e.kernels)),
                ("schedulers", List(&e.schedulers)),
                ("veristat", Text(&e.veristat)),
                ("fail_progs", List(&e.fail_progs)),
                ("error", Text(&e.error)),
                ("attach", Text(&e.attach)),
                ("phases", Text(&e.phases)),
                ("detach", Text(&e.detach)),
                ("exit", Text(&e.exit)),
            ],
        );
    }
    out.join("\n") + "\n"
}

/// Rows under their headers, each column as wide as its widest cell and two
/// spaces apart, each line after `indent` and trimmed at its end.
pub fn table(headers: &[&str], rows: &[Vec<String>], indent: &str) -> Vec<String> {
    let mut width: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for row in rows {
        for (w, cell) in width.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let line = |cells: &[&str]| {
        let mut s = indent.to_string();
        for (i, (cell, w)) in cells.iter().zip(&width).enumerate() {
            if i > 0 {
                s.push_str("  ");
            }
            s.push_str(cell);
            s.extend(std::iter::repeat_n(' ', w - cell.chars().count()));
        }
        s.trim_end().to_string()
    };
    let mut out = vec![line(headers)];
    out.extend(rows.iter().map(|r| line(&r.iter().map(String::as_str).collect::<Vec<_>>())));
    out
}

/// What show prints: The effective ticket, then each cell's merged
/// expectation as comments, so the whole still reads as a ticket.
pub fn shown(t: &Ticket) -> String {
    let mut out = to_toml(t);
    let or = |v: &str| if v.is_empty() { "-".to_string() } else { v.to_string() };
    let exits = t.names_exit().then_some("exit");
    let rows: Vec<Vec<String>> = t
        .cells()
        .into_iter()
        .map(|(k, s)| {
            let e = t.expectation(&k.label, &s.label);
            let mut row = vec![k.label.clone(), s.label.clone(), or(&e.veristat), or(&e.fail_progs.join(", ")), or(&e.error), or(&e.attach), or(&e.phases), or(&e.detach)];
            row.extend(exits.map(|_| or(&e.exit)));
            row
        })
        .collect();
    let headers: Vec<&str> = SHOWN.into_iter().chain(exits).collect();
    out.push_str(&format!("\n# cells: {}, each with its merged expectation\n", rows.len()));
    for line in table(&headers, &rows, "") {
        out.push_str(format!("# {line}").trim_end());
        out.push('\n');
    }
    out
}
