//! The capture lane: montauk's recordings and its reading of them. A
//! recording is `montauk --trace` over the process trees a pattern names, its
//! per-event log beside its snapshots, or a metrics recording, montauk
//! headless with no trace scraping every collector, each stopped as Ctrl+C
//! stops it. A reading is `montauk --analyze --json`, the envelope montauk
//! writes, kept as montauk gives it, a query's pooled statistics, or its
//! rows, one a run and series, over .prom files and metrics recordings: The
//! compare module groups them into the comparison across arms, and the files
//! module says which files a recorded tree read and wrote.
//! `montauk --anomalies` ranks what runs on the box now, and `montauk --json`
//! reads its PipeWire nodes. The left module reads `montauk --processes`,
//! what is alive, and says what a run left behind. The install module is
//! montauk for a box without it.
#![forbid(unsafe_code)]

pub mod compare;
pub mod files;
pub mod install;
pub mod left;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use prism_core::SIGINT;
use prism_core::changes::Changes;
use prism_core::child::{Child, Ended, NotReady, Output};
use prism_core::guard;
use prism_core::montauk::Words;
use prism_core::tools::{self, SUBLIMATION};
use prism_core::user::{self, User};
use serde::Deserialize;

/// montauk's probe sets, each armed by an environment variable of its own.
/// A recording clears every one and sets those it asks for, so none arms by
/// inheritance.
pub const PROBES: [&str; 4] = ["storm", "resched", "dsq", "placed"];

/// How long a recording runs on once its draw ends, so what the draw left
/// running is measured against a box at rest.
pub const QUIET: Duration = Duration::from_secs(3);

/// How often montauk writes a snapshot of the recording, in ms.
const INTERVAL_MS: u32 = 100;
/// montauk's event ring for the recording.
const RING: &str = "256M";
/// How long montauk gets to end on SIGINT before SIGKILL.
const STOP_BOUND: Duration = Duration::from_secs(8);
/// How long it gets where its events leave by a device, whose length says
/// nothing of what is still to come: As long as a guest's first process
/// gives its own montauk.
const STREAM_STOP_BOUND: Duration = Duration::from_secs(30);
/// How often a metrics recording scrapes, and samples the thermal and power
/// collectors, in ms.
const SCRAPE_MS: u32 = 250;
/// The families montauk writes from the system-wide PMU, which a metrics
/// recording opens only when asked.
pub const PMU_FAMILY: &str = "montauk_pmu_";

fn probe_var(probe: &str) -> String {
    format!("MONTAUK_SCX_{}", probe.to_ascii_uppercase())
}

/// The probe sets `list` names, with commas between them: Refused where it
/// names none, or one that is no set of PROBES.
pub fn probe_sets(list: &str) -> Result<Vec<String>, String> {
    let sets: Vec<String> = list.split(',').map(str::trim).filter(|set| !set.is_empty()).map(String::from).collect();
    match sets.iter().find(|set| !PROBES.contains(&set.as_str())) {
        Some(bad) => Err(format!("no probe set {bad}: {}", PROBES.join(", "))),
        None if sets.is_empty() => Err(format!("it names no probe set: {}", PROBES.join(", "))),
        None => Ok(sets),
    }
}

/// What arms `sets` in the environment of a montauk PRISM does not start
/// here, a guest's.
pub fn probe_env(sets: &[String]) -> Vec<(String, String)> {
    sets.iter().map(|set| (probe_var(set), "1".to_string())).collect()
}

/// What a recording takes.
#[derive(Clone, Debug)]
pub struct Recorder {
    /// The montauk binary.
    pub montauk: OsString,
    /// The process trees to trace: montauk's comma-separated names.
    pub pattern: String,
    /// The event classes to capture: every class but syscall when None.
    pub classes: Option<String>,
    /// montauk's per-switch scheduler-decision stream.
    pub sched_detail: bool,
    /// The probe sets to arm, of PROBES.
    pub probes: Vec<String>,
    /// The syscalls montauk records a record a call of, comma-separated.
    pub syscalls: Option<String>,
    /// The most bytes of a path montauk keeps: Its own bound when None, past
    /// which a path is cut and does not say so.
    pub path_bytes: Option<u32>,
    /// How often montauk writes a snapshot, in ms.
    pub interval_ms: u32,
    /// Where inside each BPF program the cycles go, line by line.
    pub bpf_lines: bool,
    /// The CPUs montauk runs on alone.
    pub cpus: Option<Vec<u32>>,
    /// The environment montauk runs with beside PRISM's.
    pub env: Vec<(OsString, OsString)>,
    /// How long montauk gets to attach, which its first snapshot says.
    pub attach: Duration,
    /// The device the events leave by as montauk writes them, in the place
    /// of a file in the recording's directory: A guest's capture, which its
    /// memory would not hold.
    pub stream: Option<PathBuf>,
}

impl Recorder {
    pub fn new(montauk: impl Into<OsString>, pattern: impl Into<String>) -> Recorder {
        Recorder {
            montauk: montauk.into(),
            pattern: pattern.into(),
            classes: None,
            sched_detail: false,
            probes: Vec::new(),
            syscalls: None,
            path_bytes: None,
            interval_ms: INTERVAL_MS,
            bpf_lines: false,
            cpus: None,
            env: Vec::new(),
            attach: Duration::from_secs(10),
            stream: None,
        }
    }
}

/// What a metrics recording takes: montauk headless with no trace, every
/// collector scraped into its --log, its last scrape written at its stop.
#[derive(Clone, Debug)]
pub struct Logger {
    /// The montauk binary.
    pub montauk: OsString,
    /// The system-wide PMU, for the PMU_FAMILY counters.
    pub pmu: bool,
    /// The environment montauk runs with beside PRISM's.
    pub env: Vec<(OsString, OsString)>,
    /// How long montauk gets to write its first scrape.
    pub attach: Duration,
}

impl Logger {
    pub fn new(montauk: impl Into<OsString>) -> Logger {
        Logger { montauk: montauk.into(), pmu: false, env: Vec::new(), attach: Duration::from_secs(10) }
    }
}

/// A recording under way, and where it lands: Its snapshots in the directory
/// itself, its --log, beside its events, so montauk's digest of the directory
/// reads them both.
pub struct Recording {
    child: Child,
    /// The per-event log, its --trace-out file, or the device the events
    /// leave by.
    pub events: PathBuf,
    /// What montauk printed.
    pub log: PathBuf,
}

fn snapshot_in(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("montauk_") && name.ends_with(".prom")
        })
    })
}

impl Recording {
    /// Start `spec` into `dir`, owned by `owner`, and wait for montauk to
    /// attach. An error of kind Interrupted means PRISM is exiting.
    pub fn start(spec: &Recorder, dir: &Path, owner: Option<&User>) -> io::Result<Recording> {
        if let Some(bad) = spec.probes.iter().find(|p| !PROBES.contains(&p.as_str())) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no probe set {bad}: {}", PROBES.join(", ")),
            ));
        }
        user::make_dirs(dir, owner)?;
        // The name montauk's --digest reads a recording directory's events by.
        let events = spec.stream.clone().unwrap_or_else(|| dir.join("events.bin"));
        let log = dir.join("montauk.log");
        let words = Words::trace(&spec.montauk, &spec.pattern, dir)
            .interval_ms(spec.interval_ms)
            .ring(RING)
            .bpf_stats()
            .events_to(&events, spec.stream.is_some())
            .sched_detail(spec.sched_detail)
            .classes(spec.classes.as_deref())
            .syscalls(spec.syscalls.as_deref())
            .path_bytes(spec.path_bytes)
            .bpf_lines(spec.bpf_lines);
        let mut spawn = words.spawn().stdout(Output::Path(log.clone())).stderr(Output::Path(log.clone())).stop_signal(SIGINT);
        spawn = match spec.stream {
            Some(_) => spawn.stop_bound(STREAM_STOP_BOUND),
            None => spawn.stop_bound(STOP_BOUND).stop_waits_on(&events),
        };
        for probe in PROBES {
            spawn = spawn.env_remove(probe_var(probe));
        }
        for probe in &spec.probes {
            spawn = spawn.env(probe_var(probe), "1");
        }
        for (key, value) in &spec.env {
            spawn = spawn.env(key, value);
        }
        if let Some(cpus) = &spec.cpus {
            spawn = spawn.cpus(cpus);
        }
        let child = spawn.start()?;
        let child = attached(child, spec.attach, &log, dir)?;
        Ok(Recording { child, events, log })
    }

    /// Record `quiet` longer with the workload ended, so what it left open is
    /// measured against an idle box, then stop montauk as Ctrl+C does. An
    /// exit of PRISM's ends the quiet there.
    pub fn stop(mut self, quiet: Duration) -> Ended {
        guard::pause(quiet);
        self.child.stop()
    }
}

/// `child` once a snapshot of its own is in `dir`, within `bound`: Otherwise
/// stopped, and why, with the last line montauk wrote to `log`. The wait
/// looks as the kernel tells of a file made in `dir`. Interrupted means
/// PRISM is exiting.
fn attached(mut child: Child, bound: Duration, log: &Path, dir: &Path) -> io::Result<Child> {
    match child.ready_as(&mut Changes::within(dir), bound, || snapshot_in(dir)) {
        Ok(()) => Ok(child),
        Err(NotReady::Interrupted) => Err(io::Error::new(io::ErrorKind::Interrupted, "PRISM is exiting")),
        Err(not) => {
            child.stop();
            let tail = not.tail().lines().last().unwrap_or("").to_string();
            let said = if tail.is_empty() { String::new() } else { format!(": {tail}") };
            Err(io::Error::other(format!("montauk {not}{said} ({})", log.display())))
        }
    }
}

/// A metrics recording under way.
pub struct Logged {
    child: Child,
    /// Its scrapes: The directory its --log writes, which montauk's rows
    /// read.
    pub scrapes: PathBuf,
    /// What montauk printed.
    pub log: PathBuf,
}

impl Logged {
    /// Start `spec` into `dir`, owned by `owner`, and wait for its first
    /// scrape. An error of kind Interrupted means PRISM is exiting; one of
    /// kind AlreadyExists, that `dir` holds an earlier recording's scrapes,
    /// which a counter's rise would read as this run's.
    pub fn start(spec: &Logger, dir: &Path, owner: Option<&User>) -> io::Result<Logged> {
        let scrapes = dir.join("scrapes");
        user::make_dirs(&scrapes, owner)?;
        if fs::read_dir(&scrapes)?.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} holds an earlier recording's scrapes", scrapes.display()),
            ));
        }
        let log = dir.join("montauk.log");
        let words = Words::scrapes(&spec.montauk, &scrapes).interval_ms(SCRAPE_MS).thermal_ms(SCRAPE_MS).pmu(spec.pmu);
        let mut spawn = words
            .spawn()
            .stdout(Output::Path(log.clone()))
            .stderr(Output::Path(log.clone()))
            .stop_signal(SIGINT)
            .stop_bound(STOP_BOUND);
        for (key, value) in &spec.env {
            spawn = spawn.env(key, value);
        }
        let child = attached(spawn.start()?, spec.attach, &log, &scrapes)?;
        Ok(Logged { child, scrapes, log })
    }

    /// Stop montauk as Ctrl+C does, on which it scrapes every collector once
    /// more: Refused when it ended any other way, since a counter's rise then
    /// stops short of the run's end.
    pub fn stop(mut self) -> Result<(), String> {
        let ended = self.child.stop();
        match ended.sent {
            Some(SIGINT) => Ok(()),
            _ => Err(format!("montauk {ended} on its stop, so its recording has no last scrape ({})", self.log.display())),
        }
    }
}

/// One series of a metric family a metrics recording holds: Its labels, and
/// its value over the recording as montauk's rows give it, a _total
/// counter's growth, summed over the captures, or any other gauge's mean
/// over its scrapes, the captures' mean.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub labels: Vec<(String, String)>,
    pub value: f64,
}

impl Series {
    pub fn label(&self, name: &str) -> Option<&str> {
        self.labels.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// One cell of a metric a comparison reads: The cell by its labels, `k=v` a
/// space apart, and the mean of each group, a value of the axis the runs
/// are compared along.
#[derive(Clone, Debug, PartialEq)]
pub struct Means {
    pub metric: String,
    pub cell: String,
    pub groups: Vec<(String, f64)>,
}

/// A row of the paired table: A metric's cell and two arms, `a` ahead of
/// `b` in the field, each as montauk spells its group.
#[derive(Clone, Debug, PartialEq)]
pub struct PairKey {
    pub metric: String,
    pub cell: String,
    pub a: String,
    pub b: String,
}

/// The field of a capture's own header montauk writes its completeness in,
/// the share of the offered events the capture kept.
pub const COMPLETENESS: &str = "capture_completeness";

/// How far apart two captures' completeness may stand for a reading montauk
/// takes of each to compare: The greater within this many times the lesser.
pub const LIKE_COMPLETENESS: f64 = 1.25;

/// Whether two captures stand at like completeness, montauk's rule for
/// comparing a reading it takes of each: Both known and above 0, the greater
/// within LIKE_COMPLETENESS times the lesser.
pub fn like_completeness(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) if a > 0.0 && b > 0.0 => a.max(b) <= LIKE_COMPLETENESS * a.min(b),
        _ => false,
    }
}

/// What the paired table counts, from one read a round: Each key
/// once, a `pairs` line `ID A B` for a round whose cell held both arms' means,
/// a `lone` line `ID` for one that held one of the two and a `withheld` line
/// `ID` for one that held both of a reading montauk took of two captures at
/// unlike completeness, ID a key's place. A round is its own read, so a round
/// short an arm shifts no round after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paired {
    pub keys: Vec<PairKey>,
    pub pairs: Vec<String>,
    pub lone: Vec<String>,
    pub withheld: Vec<String>,
}

/// The paired rows of `reads`, one read a round, for every two of `arms` in
/// field order. A group is an arm's when their names match, case aside. A
/// metric of `captured` is a reading montauk took of each draw's capture, and
/// pairs only where the round's `completeness` metric reads the two arms'
/// draws of its cell at like completeness. The completeness itself pairs as
/// a timing does, since it is the loss and no loss biases it.
pub fn paired(reads: &[Vec<Means>], arms: &[String], completeness: Option<&str>, captured: &[String]) -> Paired {
    let mean = |m: &Means, arm: &str| m.groups.iter().find(|(g, _)| g.eq_ignore_ascii_case(arm)).map(|(_, v)| *v);
    let mut out = Paired::default();
    for read in reads {
        let complete = |cell: &str, arm: &str| {
            let of = completeness.and_then(|c| read.iter().find(|m| m.metric == c && m.cell == cell));
            of.and_then(|m| mean(m, arm))
        };
        for m in read {
            let gated = captured.contains(&m.metric);
            for (i, a) in arms.iter().enumerate() {
                for b in &arms[i + 1..] {
                    let (ma, mb) = (mean(m, a), mean(m, b));
                    if ma.is_none() && mb.is_none() {
                        continue;
                    }
                    let key = PairKey { metric: m.metric.clone(), cell: m.cell.clone(), a: a.clone(), b: b.clone() };
                    let id = match out.keys.iter().position(|k| *k == key) {
                        Some(id) => id,
                        None => {
                            out.keys.push(key);
                            out.keys.len() - 1
                        }
                    };
                    match (ma, mb) {
                        (Some(_), Some(_)) if gated && !like_completeness(complete(&m.cell, a), complete(&m.cell, b)) => {
                            out.withheld.push(id.to_string());
                        }
                        (Some(x), Some(y)) => out.pairs.push(format!("{id} {x} {y}")),
                        _ => out.lone.push(id.to_string()),
                    }
                }
            }
        }
    }
    out
}

/// Whether montauk's rows read `family` as a gauge, by its mean, and not as
/// a counter, by its growth.
pub fn gauge(family: &str) -> bool {
    !family.ends_with("_total")
}

/// Each series of `family` the metrics recording at `scrapes` holds, in the
/// order of its labels, its value montauk's row for it: None of them when
/// the recording holds none. A counter is read only from two scrapes up,
/// since one scrape reads as the whole count and no growth. montauk samples
/// a provider's counters once a second, so a counter's growth is no rate
/// over a cell's length, and a scrape whose read of a map failed carries no
/// sample of its series. A thread that finds PRISM exiting halts.
pub fn series(montauk: &OsStr, scrapes: &Path, family: &str) -> Result<Vec<Series>, String> {
    let counter = !gauge(family);
    let mut held: BTreeMap<Vec<(String, String)>, Vec<f64>> = BTreeMap::new();
    for row in compare::rows(montauk, &[scrapes.to_path_buf()], Some(family))? {
        if row.metric != family || (counter && row.scrapes < 2) {
            continue;
        }
        if let Some(value) = row.value {
            held.entry(row.labels.into_iter().collect()).or_default().push(value);
        }
    }
    Ok(across(held, |_| !counter)?.into_iter().map(|(labels, value)| Series { labels, value }).collect())
}

/// The lines of sublimation's --json answer from a verb that writes lines.
#[derive(Deserialize)]
pub(crate) struct Lines {
    pub(crate) lines: Vec<String>,
}

#[derive(Deserialize)]
struct Number {
    value: Option<f64>,
}

/// The lines sublimation answers `words` with over `lines` as its stdin,
/// their columns a tab apart: None of no line, which it is not asked. A
/// thread that finds PRISM exiting halts.
pub(crate) fn lines_of(words: &[&str], lines: &str) -> Result<Vec<String>, String> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let what = words.join(" ");
    let file = compare::lines_file(lines).map_err(|e| format!("{SUBLIMATION} {what}: its lines: {e}"))?;
    let answer = tools::sublimation(words, Some(file), &what)?;
    let read: Lines = serde_json::from_slice(&answer).map_err(|e| format!("{SUBLIMATION} {what}: its answer did not read: {e}"))?;
    Ok(read.lines)
}

/// Each series of `held` with its rows, one a capture of the recording, as
/// one value, in their order: The row itself where one capture holds the
/// series, which is every series of a recording PRISM made, and where
/// several do sublimation's group over them, a gauge's rows as their mean
/// and a counter's summed.
fn across<K: Ord>(held: BTreeMap<K, Vec<f64>>, gauge: impl Fn(&K) -> bool) -> Result<Vec<(K, f64)>, String> {
    let mut lines = [String::new(), String::new()];
    for (at, (key, rows)) in held.iter().enumerate().filter(|(_, (_, rows))| rows.len() > 1) {
        for row in rows {
            lines[usize::from(gauge(key))].push_str(&format!("{at}\t{row}\n"));
        }
    }
    let mut grouped: BTreeMap<usize, f64> = BTreeMap::new();
    for (op, lines) in ["sum", "mean"].into_iter().zip(&lines) {
        for line in lines_of(&["group", "1", op, "2", "--delim", "\t"], lines)? {
            let read = line.split_once('\t').and_then(|(at, value)| Some((at.parse().ok()?, value.parse().ok()?)));
            let (at, value) = read.ok_or_else(|| format!("{SUBLIMATION} group: its line {line:?} is no series and value"))?;
            grouped.insert(at, value);
        }
    }
    held.into_iter()
        .enumerate()
        .map(|(at, (key, rows))| match (rows.as_slice(), grouped.get(&at)) {
            ([row], _) => Ok((key, *row)),
            (_, Some(value)) => Ok((key, *value)),
            _ => Err(format!("{SUBLIMATION} group answered {} of the series it was given and not all", grouped.len())),
        })
        .collect()
}

/// sublimation's sum of `values`.
fn sum(values: impl Iterator<Item = f64>) -> Result<f64, String> {
    let lines: String = values.map(|value| format!("{value}\n")).collect();
    let file = compare::lines_file(&lines).map_err(|e| format!("{SUBLIMATION} sum: its lines: {e}"))?;
    let answer = tools::sublimation(["sum"], Some(file), "sum")?;
    let read: Number = serde_json::from_slice(&answer).map_err(|e| format!("{SUBLIMATION} sum: its answer did not read: {e}"))?;
    read.value.ok_or_else(|| format!("{SUBLIMATION} sum answered no value"))
}

/// The value of `family` over the metrics recording at `scrapes`, across
/// every series whose labels hold each of `labels`, with the first of them
/// in the order of their labels: A counter's rises summed, which is
/// sublimation's sum where several series hold them, or a gauge's mean,
/// which one series alone may hold, since a sum of means reads nothing.
/// None when no series holds them.
pub fn collapsed(montauk: &OsStr, scrapes: &Path, family: &str, labels: &[(String, String)]) -> Result<Option<(f64, Series)>, String> {
    let held: Vec<Series> =
        series(montauk, scrapes, family)?.into_iter().filter(|s| labels.iter().all(|(k, v)| s.label(k) == Some(v.as_str()))).collect();
    let Some(first) = held.first().cloned() else { return Ok(None) };
    if gauge(family) && held.len() > 1 {
        return Err(format!("{family} is a gauge, and {} of its series hold the labels given: name labels one series holds", held.len()));
    }
    let value = match held.as_slice() {
        [one] => one.value,
        several => sum(several.iter().map(|s| s.value))?,
    };
    Ok(Some((value, first)))
}

/// The prefix of every family montauk's own collectors write. A provider's
/// text passes through montauk as it is served, under its own names.
const OWN: &str = "montauk_";

/// A series' labels, in the order of their names.
pub type Labels = Vec<(String, String)>;

/// One series a provider served into a recording's scrapes: Its family, its
/// labels and its value over the recording as montauk's rows give it.
#[derive(Clone, Debug, PartialEq)]
pub struct Served {
    pub family: String,
    pub labels: Labels,
    pub value: f64,
}

/// Every series the recording at `scrapes` holds of a family that is not
/// montauk's own, which is what montauk's providers served while it ran, a
/// scheduler's readings among them: In the order of their families and
/// labels, each a _total counter's growth summed over the captures or a
/// gauge's mean, and a counter read only from two scrapes up, as series
/// reads one family. A label that names a process or a file is hashed where
/// `redact` holds, as montauk's --redact hashes it. None where no provider
/// served. A thread that finds PRISM exiting halts.
pub fn served(montauk: &OsStr, scrapes: &Path, redact: bool) -> Result<Vec<Served>, String> {
    let mut held: BTreeMap<(String, Labels), Vec<f64>> = BTreeMap::new();
    for row in compare::rows_of(montauk, &[scrapes.to_path_buf()], None, redact)? {
        if row.metric.starts_with(OWN) || (!gauge(&row.metric) && row.scrapes < 2) {
            continue;
        }
        if let Some(value) = row.value {
            held.entry((row.metric, row.labels.into_iter().collect())).or_default().push(value);
        }
    }
    Ok(across(held, |(family, _)| gauge(family))?.into_iter().map(|((family, labels), value)| Served { family, labels, value }).collect())
}

/// A PipeWire node montauk's snapshot reads.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Node {
    pub name: String,
    /// The node that clocks it.
    #[serde(default)]
    pub driver: String,
}

#[derive(Deserialize)]
struct Snapshot {
    #[serde(default)]
    pipewire: Option<PipeWire>,
}

#[derive(Deserialize)]
struct PipeWire {
    #[serde(default)]
    nodes: Vec<Node>,
}

/// The PipeWire nodes montauk reads now, run with `env` beside PRISM's:
/// None when it reached no PipeWire daemon. A thread that finds PRISM
/// exiting halts.
pub fn pipewire_nodes(montauk: &OsStr, env: &[(OsString, OsString)]) -> Result<Option<Vec<Node>>, String> {
    let snapshot: Snapshot = serde_json::from_slice(&Words::snapshot(montauk).json().answer(env)?.stdout).map_err(|e| format!("montauk --json: {e}"))?;
    Ok(snapshot.pipewire.map(|p| p.nodes))
}

/// montauk's envelope for one capture, as `--analyze --json` writes it.
#[derive(Debug, Default, Deserialize)]
pub struct Envelope {
    /// The capture's own header: its events, drops and completeness.
    #[serde(default)]
    pub trace: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub reports: Vec<Report>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Report {
    pub name: String,
    #[serde(default)]
    pub verdict: String,
    /// montauk's class for what it found, ORDER-STARVED or DARK: Empty where
    /// it names none.
    #[serde(default)]
    pub class: String,
    /// What montauk ranks as the causes, most first.
    #[serde(default)]
    pub offenders: Vec<Offender>,
    #[serde(default)]
    pub gauges: Vec<Gauge>,
}

/// One cause montauk ranks in a report: What it is, its kind, the metric
/// that ranked it with its value, and how bad montauk calls it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Offender {
    /// montauk's own severity: 2 high, 1 medium and 0 low.
    #[serde(default)]
    pub sev: i64,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub id: String,
    /// The object it holds or waits on, where montauk names one.
    #[serde(default)]
    pub obj: String,
    #[serde(default)]
    pub metric: String,
    #[serde(default)]
    pub value: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Gauge {
    pub name: String,
    /// The gauge's labels exactly as montauk writes them: quantile="0.99".
    #[serde(default)]
    pub labels: String,
    #[serde(default)]
    pub value: Option<f64>,
}

impl Envelope {
    pub fn parse(json: &[u8]) -> Result<Envelope, String> {
        serde_json::from_slice(json).map_err(|e| format!("montauk's envelope: {e}"))
    }

    pub fn report(&self, name: &str) -> Option<&Report> {
        self.reports.iter().find(|r| r.name == name)
    }

    /// The value of `gauge` in `report` carrying exactly `labels`.
    pub fn gauge(&self, report: &str, gauge: &str, labels: &str) -> Option<f64> {
        self.report(report)?.gauges.iter().find(|g| g.name == gauge && g.labels == labels)?.value
    }

    /// A number in the capture's header.
    pub fn trace(&self, field: &str) -> Option<f64> {
        self.trace.get(field)?.as_f64()
    }
}

/// Whom a reading of a capture narrows to: One process by its pid, or the
/// tasks whose thread name holds a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Narrow<'a> {
    Pid(u32),
    Comm(&'a str),
}

/// montauk's reading of the capture at `events`: Its `reports`, narrowed to
/// one process's events or to those of the threads whose name held a text
/// when each fired, each process's name hashed where `redact` holds, as
/// montauk's --redact hashes it. A thread that finds PRISM exiting halts.
pub fn analyze(montauk: &OsStr, events: &Path, reports: &[&str], narrow: Option<Narrow>, redact: bool) -> Result<Envelope, String> {
    let words = Words::analyze(montauk, [events]).reports(reports);
    let words = match narrow {
        Some(Narrow::Pid(pid)) => words.pid(pid),
        Some(Narrow::Comm(name)) => words.comm(name),
        None => words,
    };
    Envelope::parse(&words.redact(redact).json().answer(&[])?.stdout)
}

/// montauk's `report` over the whole capture at `events`, as montauk renders
/// it to read, each process's name hashed where `redact` holds: The analysis
/// it writes beside its text goes under `cache`'s montauk directory, as
/// XDG_CACHE_HOME names its cache, and never into the user's. A thread that
/// finds PRISM exiting halts.
pub fn report_text(montauk: &OsStr, events: &Path, report: &str, cache: &Path, redact: bool) -> Result<String, String> {
    rendered(&Words::analyze(montauk, [events]).reports(&[report]).redact(redact), cache)
}

/// montauk's digest of the recording at `dir`, every report over its events
/// and the blocks its scrapes and markers give, as montauk renders it to
/// read, each process's name hashed where `redact` holds: Its analysis goes
/// under `cache`, as report_text's does. A thread that finds PRISM exiting
/// halts.
pub fn digest_text(montauk: &OsStr, dir: &Path, cache: &Path, redact: bool) -> Result<String, String> {
    rendered(&Words::analyze(montauk, [dir]).digest().redact(redact), cache)
}

/// montauk's text for `words`, its analysis written under `cache`.
fn rendered(words: &Words, cache: &Path) -> Result<String, String> {
    let env = [("XDG_CACHE_HOME".into(), cache.as_os_str().to_os_string())];
    words.answer(&env).map(|out| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

#[derive(Deserialize)]
struct Asked {
    #[serde(default)]
    stats: BTreeMap<String, serde_json::Value>,
}

/// Each of `stats` montauk's query `words` gives over the capture at
/// `events`, pooled, none where it gives no number: Narrowed to the events a
/// process's own task opens, or to those of every task montauk saw rename
/// itself to a name holding a text, as --comm holds a report to it. Where
/// the query selects no event, a statistic of the events' values is none
/// too, a least, a most, a mean or a pNN: montauk answers 0 for each, which
/// would read as a measure of zero. A thread that finds PRISM exiting halts.
pub fn query(montauk: &OsStr, events: &Path, words: &[String], narrow: Option<Narrow>, stats: &[&str]) -> Result<BTreeMap<String, Option<f64>>, String> {
    let asked = Words::analyze(montauk, [events]).query(words);
    let asked = match narrow {
        Some(Narrow::Pid(pid)) => asked.holding(&format!("pid={pid}")),
        Some(Narrow::Comm(name)) => asked.intersect("comm").on("pid=pid").on_where(&format!("comm~{name}")),
        None => asked,
    };
    // The count is asked for beside them, to tell no event from a zero.
    let mut asking = stats.to_vec();
    if !asking.contains(&"n") {
        asking.push("n");
    }
    let asked: Asked = serde_json::from_slice(&asked.stats(&asking.join(",")).json().answer(&[])?.stdout).map_err(|e| format!("montauk's query answer: {e}"))?;
    let number = |stat: &str| asked.stats.get(stat).and_then(serde_json::Value::as_f64);
    let none_selected = number("n") == Some(0.0);
    Ok(stats.iter().map(|s| (s.to_string(), number(s).filter(|_| !none_selected || matches!(*s, "n" | "sum" | "age")))).collect())
}

#[derive(Deserialize)]
struct Rows {
    #[serde(default)]
    columns: Vec<String>,
    #[serde(default)]
    rows: Vec<Vec<serde_json::Value>>,
}

/// montauk's rows for `query`, the analyzer over a capture with a query's
/// words. A selection that holds no event answers no row.
fn rows(query: Words) -> Result<Rows, String> {
    serde_json::from_slice(&query.json().answer(&[])?.stdout).map_err(|e| format!("montauk's query answer: {e}"))
}

/// What a capture holds of how the processes of its tree ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ends {
    /// The processes that ended inside the capture.
    pub ended: u64,
    /// The processes that ran an image inside the capture and had not ended
    /// when it stopped.
    pub running: u64,
}

/// How the processes of the capture at `events` ended, as montauk counts
/// them: Its exit records, and its exec records no exit record answers. A
/// process still running that ran no image inside the capture is in
/// neither, since the capture cannot tell it from a thread: That the tree
/// ended is its cgroups' to say. A thread that finds PRISM exiting halts.
pub fn ends(montauk: &OsStr, events: &Path) -> Result<Ends, String> {
    let of = |what: &str| Words::analyze(montauk, [events]).select(what);
    let count = |query: Words| -> Result<u64, String> {
        let counted = rows(query.count())?;
        Ok(counted.rows.first().and_then(|row| row.first()).and_then(serde_json::Value::as_u64).unwrap_or(0))
    };
    Ok(Ends { ended: count(of("exit"))?, running: count(of("exec").subtract("exit").on("pid=pid"))? })
}

/// How a process began inside a capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Began {
    /// The process that started it.
    pub parent: u32,
    /// The command line it ran, or, where it ran no image inside the
    /// capture, the name of the task that forked it.
    pub what: String,
    /// Whether `what` is a command line it ran.
    pub ran: bool,
    /// When, from the capture's start.
    pub at: Duration,
}

/// How process `pid` began inside the capture at `events`: The image it last
/// ran there, or with none, its fork. None when the capture holds neither,
/// as of a process that began before it. A thread that finds PRISM exiting
/// halts.
pub fn began(montauk: &OsStr, events: &Path, pid: u32) -> Result<Option<Began>, String> {
    let last = |of: &str, holds: &str, parent: &str, what: &str| -> Result<Option<(u32, String, Duration)>, String> {
        let asked = rows(Words::analyze(montauk, [events]).select(of).holding(holds))?;
        let Some(row) = asked.rows.last() else {
            return Ok(None);
        };
        let cell = |name: &str| asked.columns.iter().position(|c| c == name).and_then(|i| row.get(i));
        Ok(Some((
            cell(parent).and_then(serde_json::Value::as_u64).and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
            cell(what).and_then(serde_json::Value::as_str).unwrap_or("").to_string(),
            Duration::from_nanos(cell("t_ns").and_then(serde_json::Value::as_u64).unwrap_or(0)),
        )))
    };
    let (by_pid, by_child) = (format!("pid={pid}"), format!("child_pid={pid}"));
    if let Some((parent, what, at)) = last("exec", &by_pid, "ppid", "argv")? {
        return Ok(Some(Began { parent, what, ran: true, at }));
    }
    let forked = last("fork", &by_child, "pid", "comm")?;
    Ok(forked.map(|(parent, what, at)| Began { parent, what, ran: false, at }))
}

/// One process montauk ranks anomalous.
#[derive(Debug, Deserialize)]
pub struct Anomaly {
    #[serde(default)]
    pub pid: u32,
    pub comm: String,
    #[serde(default)]
    pub cpu_pct: f64,
}

#[derive(Deserialize)]
struct Ranked {
    #[serde(default)]
    anomalies: Vec<Anomaly>,
}

/// The `n` processes montauk ranks most anomalous right now, in its order,
/// but for the montauk that ranks them: It ranks itself among the rest, its
/// own snapshot's work, and ran beside nothing of the caller's. One more is
/// asked for, so leaving it out leaves `n`.
pub fn anomalies(montauk: &OsStr, n: usize) -> Result<Vec<Anomaly>, String> {
    let out = Words::anomalies(montauk, n + 1).answer(&[])?;
    let ranked = serde_json::from_slice::<Ranked>(&out.stdout).map_err(|e| format!("montauk --anomalies: {e}"))?;
    Ok(ranked.anomalies.into_iter().filter(|a| a.pid != out.pid).take(n).collect())
}

/// The runs on one CPU of one thread a capture records no wake of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub cpu: u32,
    pub tid: u32,
    /// How many of its runs there montauk read.
    pub runs: u64,
    /// The longest of them.
    pub longest: Duration,
}

/// What a capture holds of the threads outside its traced tree holding a
/// CPU.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    /// One a thread and a CPU it ran on: Every thread the capture records
    /// no wake of, those outside its tree and any of the tree that never
    /// slept.
    pub holds: Vec<Hold>,
    /// The runs of theirs montauk read.
    pub read: u64,
    /// The runs of theirs it closed at nothing: Each was still going as the
    /// capture ended.
    pub unread: u64,
    /// The events the capture dropped. Past none no run is read: A dropped
    /// switch would lengthen the run before it.
    pub dropped: u64,
}

impl Holds {
    /// The `n` threads of `among` that held a CPU longest at a stretch, the
    /// longest first: One row a thread, its longest run on any CPU, and of
    /// two as long the lower thread and then the lower CPU. The order is
    /// sublimation's sort, a thread's first row its group's and the `n`
    /// its head's. A thread that finds PRISM exiting halts.
    pub fn longest(&self, among: &BTreeSet<u32>, n: usize) -> Result<Vec<&Hold>, String> {
        let held: Vec<&Hold> = self.holds.iter().filter(|h| among.contains(&h.tid)).collect();
        if n == 0 {
            return Ok(Vec::new());
        }
        let lines: String = held.iter().enumerate().map(|(at, h)| format!("{at}\t{}\t{}\t{}\n", h.longest.as_nanos(), h.tid, h.cpu)).collect();
        let most = n.to_string();
        let by = |column: &'static str| ["sort", "--keyed", "--field", column, "--numeric", "--delim", "\t", "--then"];
        let longest_first = ["sort", "--keyed", "--field", "2", "--numeric", "--desc", "--delim", "\t"];
        let a_thread_once = ["--then", "group", "3", "first", "1", "--delim", "\t", "--then", "head", most.as_str()];
        let words: Vec<&str> = by("4").into_iter().chain(by("3")).chain(longest_first).chain(a_thread_once).collect();
        lines_of(&words, &lines)?
            .iter()
            .map(|line| {
                let at = line.split('\t').nth(1).and_then(|at| at.parse::<usize>().ok());
                at.and_then(|at| held.get(at).copied()).ok_or_else(|| format!("{SUBLIMATION} group: its line {line:?} names no hold it was given"))
            })
            .collect()
    }
}

#[derive(Deserialize)]
struct Keyed {
    #[serde(default)]
    stats: Pooled,
    #[serde(default)]
    per_key: Vec<PerKey>,
    #[serde(default)]
    unanswered: u64,
}

#[derive(Default, Deserialize)]
struct Pooled {
    #[serde(default)]
    n: u64,
}

#[derive(Deserialize)]
struct PerKey {
    #[serde(default)]
    key: Vec<u64>,
    #[serde(default)]
    n: u64,
    #[serde(default)]
    max: f64,
}

/// Each run on a CPU of a thread the capture at `events` records no wake
/// of, from its switch-in to the next switch-in or idle there: montauk
/// records a wake for a thread of the tree alone and a switch-in for every
/// thread. So a program that ran before it was traced is not named as
/// beside itself.
fn holds(montauk: &OsStr, events: &Path) -> Words {
    Words::analyze(montauk, [events]).select("sched.switch_in").subtract("sched.wake2run").on("pid=pid").paired("switch_in,cpu_idle").by("cpu,open.pid").stats("n,max")
}

/// The report a capture's header is asked for with: One that reads no event
/// of the scheduler's, so it costs a pass and nothing more.
const HEADER_WITH: &str = "signals";
/// The field of a capture's header montauk counts its dropped events in.
const DROPPED: &str = "dropped_events";

/// How long each thread the capture at `events` records no wake of held a
/// CPU at a stretch, as montauk pairs its switches: The threads outside its
/// traced tree, and any of the tree that never slept, which the capture
/// cannot tell from them. A capture that dropped events reads no run. One
/// with no switch-in, recorded without the per-switch detail under a
/// scheduler that binds no pick tracepoint, reads none either. A thread
/// that finds PRISM exiting halts.
pub fn holds_outside(montauk: &OsStr, events: &Path) -> Result<Holds, String> {
    let dropped = analyze(montauk, events, &[HEADER_WITH], None, false)?.trace(DROPPED).map_or(0, |n| n as u64);
    if dropped > 0 {
        return Ok(Holds { dropped, ..Holds::default() });
    }
    let keyed: Keyed = serde_json::from_slice(&holds(montauk, events).json().answer(&[])?.stdout).map_err(|e| format!("montauk's query answer: {e}"))?;
    let narrow = |n: u64| u32::try_from(n).ok();
    let holds: Vec<Hold> = keyed
        .per_key
        .iter()
        .filter_map(|k| match k.key[..] {
            [cpu, tid] => Some(Hold { cpu: narrow(cpu)?, tid: narrow(tid)?, runs: k.n, longest: Duration::from_nanos(k.max as u64) }),
            _ => None,
        })
        .collect();
    Ok(Holds { holds, read: keyed.stats.n, unread: keyed.unanswered, dropped: 0 })
}

/// The name each thread of the capture at `events` went by last, by its tid:
/// A thread that ran an image, or renamed itself, has a row for each name,
/// and the one montauk saw latest is its own. A thread that finds PRISM
/// exiting halts.
pub fn thread_names(montauk: &OsStr, events: &Path) -> Result<BTreeMap<u32, String>, String> {
    let named = rows(Words::analyze(montauk, [events]).select("thread_name").by("pid,comm").last())?;
    let at = |name: &str| named.columns.iter().position(|c| c == name);
    let (Some(pid), Some(comm), Some(t_ns)) = (at("pid"), at("comm"), at("t_ns")) else {
        return Ok(BTreeMap::new());
    };
    let mut latest: BTreeMap<u32, (u64, String)> = BTreeMap::new();
    for row in &named.rows {
        let tid = row.get(pid).and_then(serde_json::Value::as_u64).and_then(|t| u32::try_from(t).ok());
        let (Some(tid), Some(name)) = (tid, row.get(comm).and_then(serde_json::Value::as_str)) else { continue };
        let when = row.get(t_ns).and_then(serde_json::Value::as_u64).unwrap_or(0);
        if latest.get(&tid).is_none_or(|(seen, _)| when >= *seen) {
            latest.insert(tid, (when, name.to_string()));
        }
    }
    Ok(latest.into_iter().map(|(tid, (_, name))| (tid, name)).collect())
}
