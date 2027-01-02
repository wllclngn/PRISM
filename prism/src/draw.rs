//! A cell's recorded draw, in its two halves: Its recording, on the machine
//! the draw runs on, and its reading, on the box that holds montauk's
//! analyses and sublimation. A pass of the box's does one and then the
//! other. A guest's pass records, and the box reads what that pass kept.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use prism_bench::spec::NARROW;
use prism_bench::{self as pb, Bench, Cell, Context, Draw, Mapped, Trace};
use prism_capture::{self as pc, Recorder, Recording};
use prism_core::affinity::Pinned;
use prism_core::child::Left;
use prism_core::guard;
use prism_core::log;
use prism_core::user::{self, User};
use prism_host::Governors;
use prism_sched::SchedExt;

use crate::bench::{self, Up};
use crate::maps;

/// How many threads outside the pass a draw names for the longest each held
/// a CPU.
const HELD_NAMED: usize = 3;

/// The file in a draw's recording that holds the marker of a scheduler that
/// left during it: montauk's digest reads every .prom of the directory.
const EJECTED: &str = "ejected.prom";

/// Where a draw runs on the pass's CPUs: Its load, and montauk past it.
pub(crate) struct Placed<'a> {
    pub(crate) t: &'a Trace,
    pub(crate) load: &'a [u32],
    /// The CPU montauk has alone, past the load's.
    pub(crate) drain: Option<u32>,
    /// The CPU montauk is held to beside the load, where the cell asks.
    pub(crate) pinned: Option<u32>,
}

impl<'a> Placed<'a> {
    /// A draw under `t` on `cpus`: None, said, at a width too narrow for
    /// one.
    pub(crate) fn of(t: &'a Trace, cpus: &'a [u32], title: &str) -> Option<Placed<'a>> {
        let Some(taken) = t.load(cpus.len()) else {
            log::info(format!("{title}: not recorded, {NARROW}"));
            return None;
        };
        Some(Placed { t, load: &cpus[..taken], drain: cpus[taken..].last().copied(), pinned: cpus.last().copied().filter(|_| t.pinned) })
    }

    /// The line a draw opens with, `beside` what the log names beside it.
    pub(crate) fn open(&self, title: &str, beside: &str) {
        let on = match (self.drain, self.pinned) {
            (Some(c), _) => format!(", montauk alone on cpu{c}"),
            (None, Some(c)) => format!(", montauk on cpu{c}"),
            (None, None) => String::new(),
        };
        log::info(format!("{title}: recording one draw, its load on {} CPUs{on}{beside}", self.load.len()));
    }
}

/// What records a pass's draws.
pub(crate) struct Draws<'a> {
    pub(crate) montauk: &'a Path,
    pub(crate) sx: &'a SchedExt,
    pub(crate) governors: &'a Governors,
    /// The probe sets each draw arms beside its cell's own.
    pub(crate) probes: &'a [String],
    /// The fields of the scheduler's maps each draw reads beside its cell's
    /// own.
    pub(crate) maps: &'a [String],
    /// Each draw also samples where inside each BPF program the cycles go.
    pub(crate) bpf_lines: bool,
    /// Whose the recording is, where the pass runs for a user.
    pub(crate) me: Option<&'a User>,
    /// The arm, ahead of each reason a run gives.
    pub(crate) label: &'a str,
}

/// A draw as it was recorded, with nothing of it read.
pub(crate) struct Recorded {
    pub(crate) run: pb::Run,
    /// What the run read of its scheduler's maps, with nothing yet said of
    /// its samples.
    pub(crate) read: Vec<Mapped>,
    /// Why the arm stopped holding, during the draw or by its end.
    pub(crate) gone: Option<String>,
    pub(crate) events: PathBuf,
    /// How montauk ended on its stop, where it did not exit 0.
    pub(crate) montauk: Option<String>,
    log: PathBuf,
}

impl Recorded {
    /// Says a montauk that did not exit 0 on its stop.
    pub(crate) fn said_stop(&self, title: &str) {
        if let Some(ended) = &self.montauk {
            log::warn(format!("{title}: montauk {ended} on its stop ({})", self.log.display()));
        }
    }
}

impl Draws<'_> {
    /// One draw of `cell` into `at`: montauk up under the cell's own trace
    /// table, its events to `stream` where the pass keeps none in the
    /// folder, the cell's drawn form run once and montauk stopped past its
    /// quiet. The arm is asked once more at the end: A run asks no later
    /// than its last phase's end, and a scheduler may leave through the
    /// recording's quiet. An error is a montauk that did not start.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(&self, cell: &Cell, placed: &Placed, ctx: &Context, at: &Path, stream: Option<&Path>, title: &str, up: &mut Up) -> Result<Recorded, String> {
        let (t, load, drain) = (placed.t, placed.load, placed.drain);
        let mut spec = Recorder::new(self.montauk, bench::pattern(&t.pattern, up.comm(), ctx.vars));
        spec.classes = t.classes.clone();
        spec.sched_detail = t.sched_detail;
        spec.probes = t.probes.iter().chain(self.probes.iter().filter(|set| !t.probes.contains(set))).cloned().collect();
        spec.syscalls = t.syscalls.clone();
        spec.bpf_lines = self.bpf_lines;
        spec.cpus = drain.or(placed.pinned).map(|c| vec![c]);
        spec.stream = stream.map(Path::to_path_buf);
        // PRISM keeps off montauk's CPU with the draw's load: What runs there
        // is montauk alone.
        let pinned = match drain.map(|_| Pinned::to(load)) {
            Some(Err(e)) => {
                log::warn(format!("{title}: PRISM may run on montauk's CPU: {e}"));
                None
            }
            pinned => pinned.and_then(Result::ok),
        };
        let recording = match Recording::start(&spec, at, self.me) {
            Ok(recording) => recording,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => guard::halt(),
            Err(e) => return Err(e.to_string()),
        };
        let (events, log) = (recording.events.clone(), recording.log.clone());
        let draw_ctx = Context { cpus: load, mask: drain.is_some().then_some(load), ..*ctx };
        let reading = maps::start(&cell.mapped(self.maps), self.sx, at, self.me, title);
        let (run, left, read) = {
            let mut asked = up.asked(self.sx, self.label);
            let run = bench::run_governed(self.governors, &cell.drawn(), &draw_ctx, at, &mut asked);
            (run, asked.first, reading.map(|reading| reading.stop(title)).unwrap_or_default())
        };
        // A draw that started nothing left nothing running to measure at rest:
        // Its recording ends with its length.
        let ended = recording.stop(if cell.starts() { pc::QUIET } else { Duration::ZERO });
        drop(pinned);
        let gone = left.or_else(|| up.gone(self.sx));
        Ok(Recorded { run, read, gone, events, montauk: (ended.code != Some(0)).then(|| ended.to_string()), log })
    }
}

/// `label`'s arm having stopped holding for `why`, among a run's failures
/// once.
pub(crate) fn left(failures: &mut Vec<String>, label: &str, why: &str) {
    let said = format!("{label} {why}");
    if !failures.iter().any(|f| f.ends_with(&said)) {
        failures.push(said);
    }
}

/// A draw as its pass closes it: An arm that stopped holding by its end
/// among its failures, and each of them said.
pub(crate) fn close(d: &mut Draw, gone: Option<&str>, label: &str, title: &str) {
    if let Some(why) = gone {
        d.gone = true;
        left(&mut d.failures, label, why);
    }
    if let Some(why) = &d.not_recorded {
        log::error(format!("{title}, draw: not recorded: {why}"));
    }
    for f in &d.failures {
        log::error(format!("{title}, draw: {f}"));
    }
}

/// What reads a draw's recording on the box.
pub(crate) struct Reader<'a> {
    pub(crate) bench: &'a Bench,
    pub(crate) montauk: &'a Path,
    pub(crate) me: &'a User,
    /// The arm, as its reports name it.
    pub(crate) label: &'a str,
}

impl Reader<'_> {
    /// The draw `run` of `cell`, recorded into `d`'s folder with its capture
    /// at `events`, read into `d`. A run that failed reads nothing of its
    /// capture but the bench's draw reports and what was served to montauk,
    /// the evidence. `ejected` is why a scheduler the pass attached left
    /// during the draw or by its end, marked in the recording ahead of
    /// them. `before` are the threads that ran as the draw began.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn read(&self, cell: &Cell, t: &Trace, run: pb::Run, events: &Path, before: &BTreeSet<u32>, ejected: Option<&str>, title: &str, d: &mut Draw) {
        let (montauk, at) = (self.montauk.as_os_str(), d.dir.clone());
        let carries = |class: &str| t.classes.as_deref().is_none_or(|held| held.split(',').any(|c| c.trim() == class));
        if carries("exec") && carries("exit") {
            say_ends(montauk, events, &run.left, title);
        }
        if let Some(reason) = ejected
            && let Err(e) = fs::write(at.join(EJECTED), prism_sched::ejected_marker(self.label, reason, &cell.name, d.load) + "\n")
        {
            log::warn(format!("{title}: the ejection's marker: {e}"));
        }
        if let Err(e) = user::give_tree(&at, Some(self.me)) {
            log::warn(format!("{}: {e}", at.display()));
        }
        d.statuses = run.statuses;
        d.outputs = run.outputs;
        d.served = bench::served(montauk, &at, self.bench.redact, title);
        if !run.failures.is_empty() {
            d.failures = run.failures;
            read_reports(self.bench, self.montauk, events, d);
            analyses_to(&at, self.me);
            return;
        }
        match pb::take_readings(cell, &run.series, &self.bench.hist_edges) {
            Ok(taken) => {
                d.readings = Some(taken.readings);
                d.failures.extend(taken.past);
            }
            Err(failures) => d.failures.extend(failures),
        }
        read_capture(self.bench, self.montauk, t, &run.pids, events, d);
        if carries("sched") {
            d.outside = outside(montauk, events, before, self.bench.redact, title);
        }
        read_reports(self.bench, self.montauk, events, d);
        analyses_to(&at, self.me);
        // A cell with no column of its own says its recording alone.
        let said = d.readings.as_ref().map(|r| bench::said(cell, r)).filter(|read| !read.is_empty()).map_or_else(String::new, |read| format!("{read}, "));
        log::info(format!("{title}: recorded {said}{}", at.display()));
    }
}

/// The reports `per_pid` readings and verdicts of the bench ask montauk for.
fn reports(bench: &Bench, per_pid: bool) -> Vec<&str> {
    let readings = bench.draw_readings.iter().filter(|r| r.per_pid == per_pid).filter_map(|r| r.report.as_deref());
    let verdicts = bench.draw_verdicts.iter().filter(|v| v.per_pid == per_pid).map(|v| v.report.as_str());
    let mut names: Vec<&str> = Vec::new();
    for name in readings.chain(verdicts) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// What montauk answered each query, by the query's words and whether it was
/// narrowed to one process: Each statistic by its name.
type Answers<'a> = BTreeMap<(&'a [String], bool), BTreeMap<String, Option<f64>>>;

/// Each query of the bench's draw readings asked once over a capture, with
/// every statistic its readings take: A per-process one under the draw's
/// narrowing, and not asked when the draw has none.
fn queries<'a>(
    bench: &'a Bench,
    montauk: &Path,
    events: &Path,
    narrowing: Option<pc::Narrow>,
    failures: &mut Vec<String>,
) -> Answers<'a> {
    let mut asks: BTreeMap<(&[String], bool), Vec<&str>> = BTreeMap::new();
    for r in bench.draw_readings.iter().filter(|r| !r.query.is_empty()) {
        let stats = asks.entry((r.query.as_slice(), r.per_pid)).or_default();
        if let Some(stat) = r.stat.as_deref().filter(|s| !stats.contains(s)) {
            stats.push(stat);
        }
    }
    let mut answers = BTreeMap::new();
    for ((words, per_pid), stats) in asks {
        let narrow = match (per_pid, narrowing) {
            (false, _) => None,
            (true, Some(n)) => Some(n),
            (true, None) => continue,
        };
        match pc::query(montauk.as_os_str(), events, words, narrow, &stats) {
            Ok(got) => {
                answers.insert((words, per_pid), got);
            }
            Err(e) => failures.push(e),
        }
    }
    answers
}

/// montauk's reading of a draw's capture into `d`: Each draw reading and
/// verdict of the bench, over the whole capture or narrowed to the process
/// that printed the trace's pid series or to the threads its comm names.
fn read_capture(bench: &Bench, montauk: &Path, t: &Trace, pids: &BTreeMap<String, Vec<u32>>, events: &Path, d: &mut Draw) {
    let whole_reports = reports(bench, false);
    let narrow_reports = reports(bench, true);
    let header = bench.draw_readings.iter().any(|r| r.capture.is_some());
    let read = |reports: &[&str], narrow: Option<pc::Narrow>, failures: &mut Vec<String>| match pc::analyze(
        montauk.as_os_str(),
        events,
        reports,
        narrow,
        bench.redact,
    ) {
        Ok(envelope) => Some(envelope),
        Err(e) => {
            failures.push(e);
            None
        }
    };
    let whole = if whole_reports.is_empty() && !header { None } else { read(&whole_reports, None, &mut d.failures) };
    let narrowing = match (&t.pid, &t.comm) {
        (Some(series), _) => match pids.get(series).map_or(&[][..], Vec::as_slice) {
            [pid] => Some(pc::Narrow::Pid(*pid)),
            found => {
                d.failures.push(format!("a per-process reading takes the one process that prints {series}: {} did", found.len()));
                None
            }
        },
        (None, Some(name)) => Some(pc::Narrow::Comm(name)),
        (None, None) => None,
    };
    let narrow = match narrowing {
        Some(n) if !narrow_reports.is_empty() => read(&narrow_reports, Some(n), &mut d.failures),
        _ => None,
    };
    let asked = queries(bench, montauk, events, narrowing, &mut d.failures);
    for r in &bench.draw_readings {
        let envelope = if r.per_pid { narrow.as_ref() } else { whole.as_ref() };
        let value = match (&r.capture, &r.report, &r.gauge, r.stat.as_deref()) {
            (None, None, None, Some(stat)) => asked.get(&(r.query.as_slice(), r.per_pid)).and_then(|got| got.get(stat).copied().flatten()),
            (Some(field), ..) => envelope.and_then(|e| e.trace(field)),
            (None, Some(report), Some(gauge), _) => envelope.and_then(|e| e.gauge(report, gauge, &r.labels)),
            _ => None,
        };
        d.traced.push((r.name.clone(), value.map(|v| v * r.scale.unwrap_or(1.0))));
    }
    for v in bench.draw_verdicts.iter().filter(|v| v.stands_under(t)) {
        let envelope = if v.per_pid { narrow.as_ref() } else { whole.as_ref() };
        let Some(report) = envelope.and_then(|e| e.report(&v.report)).filter(|r| !r.verdict.is_empty()) else { continue };
        let offenders = report.offenders.iter().take(v.offenders).map(|o| pb::Offender {
            id: o.id.clone(),
            kind: o.kind.clone(),
            obj: Some(o.obj.clone()).filter(|obj| !obj.is_empty()),
            metric: o.metric.clone(),
            value: o.value,
        });
        d.verdicts.push(pb::Verdict {
            label: v.label.clone(),
            said: report.verdict.clone(),
            class: Some(report.class.clone()).filter(|c| !c.is_empty()),
            offenders: offenders.collect(),
        });
    }
}

/// The bench's draw reports over a draw's capture into `d`, each as montauk
/// renders it: A report over its events, or the digest of its directory.
fn read_reports(bench: &Bench, montauk: &Path, events: &Path, d: &mut Draw) {
    for r in &bench.draw_reports {
        let text = match &r.report {
            Some(report) => pc::report_text(montauk.as_os_str(), events, report, &d.dir, bench.redact),
            None => pc::digest_text(montauk.as_os_str(), &d.dir, &d.dir, bench.redact),
        };
        match text {
            Ok(text) => d.reports.push((r.label.clone(), text)),
            Err(e) => d.failures.push(e),
        }
    }
}

/// What the recording at `events` holds of how the draw's processes ended:
/// How many ended, whether any that ran an image still ran when montauk
/// stopped, and how each process `left` names, which PRISM had to end,
/// began.
fn say_ends(montauk: &OsStr, events: &Path, left: &[Left], title: &str) {
    match pc::ends(montauk, events) {
        Ok(ends) if ends.running == 0 => {
            log::info(format!("{title}: {} processes ended in the recording, none that ran an image left running", ends.ended));
        }
        Ok(ends) => log::warn(format!(
            "{title}: {} processes ended in the recording, and {} that ran an image still ran at its stop",
            ends.ended, ends.running
        )),
        Err(e) => log::warn(format!("{title}: how the draw's processes ended is unread: {e}")),
    }
    for process in left {
        let who = format!("{} (pid {}), ended at its stop,", process.name, process.pid);
        match pc::began(montauk, events, process.pid) {
            Ok(Some(b)) if b.ran => log::warn(format!(
                "{title}: {who} was started by pid {} {:.3}s into the recording: {}",
                b.parent,
                b.at.as_secs_f64(),
                b.what
            )),
            Ok(Some(b)) => log::warn(format!(
                "{title}: {who} was forked by {} (pid {}) {:.3}s into the recording",
                b.what,
                b.parent,
                b.at.as_secs_f64()
            )),
            Ok(None) => log::warn(format!("{title}: {who} began outside the recording")),
            Err(e) => log::warn(format!("{title}: {who} began in a way unread: {e}")),
        }
    }
}

/// What the recording at `events` holds of the threads outside the pass
/// holding a CPU: Those among `before`, the threads that ran beside PRISM as
/// the draw began, so none is of the load the draw went on to start. The
/// longest run of each, the longest first, named in the log, the user's
/// own, and in the draw where the bench does not redact. A recording that
/// dropped events says so and reads none, as does one that holds no
/// switch-in, recorded without the per-switch detail. None where montauk
/// gave no answer.
fn outside(montauk: &OsStr, events: &Path, before: &BTreeSet<u32>, redact: bool, title: &str) -> Option<pb::Outside> {
    let holds = match pc::holds_outside(montauk, events) {
        Ok(holds) => holds,
        Err(e) => {
            log::warn(format!("{title}: what held a CPU beside the draw is unread: {e}"));
            return None;
        }
    };
    if holds.dropped > 0 {
        log::info(format!("{title}: what held a CPU beside the draw is unread, the recording dropped {} events", holds.dropped));
        return Some(pb::Outside { dropped: holds.dropped, ..pb::Outside::default() });
    }
    if holds.read == 0 && holds.unread == 0 {
        log::info(format!("{title}: what held a CPU beside the draw is unread, the recording holds no switch-in"));
        return Some(pb::Outside::default());
    }
    let longest = match holds.longest(before, HELD_NAMED) {
        Ok(longest) => longest,
        Err(e) => {
            log::warn(format!("{title}: what held a CPU beside the draw is unread: {e}"));
            return None;
        }
    };
    let names = if longest.is_empty() {
        BTreeMap::new()
    } else {
        pc::thread_names(montauk, events).unwrap_or_else(|e| {
            log::warn(format!("{title}: the threads beside the draw go unnamed: {e}"));
            BTreeMap::new()
        })
    };
    let mut held: Vec<pb::Held> = longest
        .iter()
        .map(|h| pb::Held { comm: names.get(&h.tid).cloned().unwrap_or_default(), cpu: h.cpu, longest_ms: h.longest.as_secs_f64() * 1e3, runs: h.runs })
        .collect();
    if !held.is_empty() {
        let said: Vec<String> = held.iter().map(|h| format!("{} {:.1}ms on cpu{}", h.comm, h.longest_ms, h.cpu)).collect();
        log::info(format!("{title}: held a CPU longest beside the draw: {}", said.join(", ")));
    }
    if redact {
        held.iter_mut().for_each(|h| h.comm.clear());
    }
    Some(pb::Outside { held, read: holds.read, unread: holds.unread, dropped: 0 })
}

/// What montauk's text reports wrote beside the capture at `at` given to the
/// user, as the recording is.
fn analyses_to(at: &Path, me: &User) {
    let analyses = at.join("montauk");
    if analyses.exists()
        && let Err(e) = user::give_tree(&analyses, Some(me))
    {
        log::warn(format!("{}: {e}", analyses.display()));
    }
}
