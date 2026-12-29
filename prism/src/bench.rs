//! The bench command: A bench file run under each arm of a field at each
//! width. One load of an arm runs every iteration of every cell, or, in a
//! bench that rotates, an iteration is a pass over the field, each arm loaded
//! once in it and the field's order turned by one each pass.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prism_arms::{FieldArm, program};
use prism_bench::{
    self as pb, ArmResult, Bench, Build, Calibrate, Cell, CellResult, Context, Counter, Draw, Holds, Iteration, Load, Mapped, Meta, Order, Proc,
    Readings, Trace, Tree, Turn, Value,
};
use prism_bench::rounds::Manifest;
use prism_bench::spec::NARROW;
use prism_capture::{self as pc, Logged, Logger, Recorder, Recording};
use prism_core::{Processes, Spent};
use prism_core::affinity::Pinned;
use prism_core::changes::Changes;
use prism_core::child::{self, Child, Ended, Left, Output, Spawn};
use prism_core::guard::{self, Stage};
use prism_core::log;
use prism_core::tools;
use prism_core::user::{self, User};
use prism_host::{Cpus, Governors};
use prism_records::{Layout, Unreported};
use prism_sched::{LoadError, Loaded, SchedExt, Watch, unit};
use prism_work::Staged;

use crate::background;
use crate::json::Json;
use crate::maps;
use crate::rounds;
use crate::stream::{self, Stream};
use crate::{Opts, UNLOAD, VERSION, elevate, file_stdout, load_spec, print_out, setup, setup_error, take_box};

/// The benches PRISM carries, by name.
const BENCHES: [(&str, &str); 12] = [
    ("scale", include_str!("../../benches/scale.toml")),
    ("media", include_str!("../../benches/media.toml")),
    ("fork_thread", include_str!("../../benches/fork_thread.toml")),
    ("pcpu", include_str!("../../benches/pcpu.toml")),
    ("coldwake", include_str!("../../benches/coldwake.toml")),
    ("contention", include_str!("../../benches/contention.toml")),
    ("scx", include_str!("../../benches/scx.toml")),
    ("sys", include_str!("../../benches/sys.toml")),
    ("workload", include_str!("../../benches/workload.toml")),
    ("power", include_str!("../../benches/power.toml")),
    ("profile", include_str!("../../benches/profile.toml")),
    ("migration", include_str!("../../benches/migration.toml")),
];

/// What prism arm records under the scheduler the box runs as it stands,
/// which no prism bench names.
const ARM: &str = include_str!("../../benches/arm.toml");

/// Where a run stages its workloads: /run is root's and boot clears it.
const STAGE: &str = "/run/prism/bin";

/// How many processes montauk ranks as a draw begins, and how many programs
/// a timed run names for what they took beside it, with the CPU share one
/// takes to count as busy beside either.
const RANKED: usize = 5;
const BUSY_PCT: f64 = 1.0;
/// How many threads outside the pass a draw names for the longest each held
/// a CPU.
const HELD_NAMED: usize = 3;

/// The file in a draw's recording that holds the marker of a scheduler that
/// left during it: montauk's digest reads every .prom of the directory.
pub(crate) const EJECTED: &str = "ejected.prom";

fn usage(msg: impl std::fmt::Display) -> i32 {
    let _ = writeln!(io::stderr(), "prism: {msg}");
    2
}

/// Why a shell command a cell of the run runs cannot run: Its program, as
/// the shell reads it unexpanded, is one the invoking user's shell finds
/// nothing for, so every arm would read sh's 127, a test failing under every
/// build. What it holds otherwise is each warning for the log: A draw that
/// traces the command by its program's name traces none of it when that
/// program is the shell's own.
fn unfound(o: &Opts, cells: &[&Cell], me: &User) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    // An arm that records a running program runs none: What it names must
    // be running.
    if let Some(name) = &o.attach {
        return match comm_of(name).is_some_and(|comm| runs(&comm)) {
            true => Ok(warnings),
            false => Err(format!("--attach {name}: no process runs under a name that holds it")),
        };
    }
    for (name, command) in [("cmd", &o.cmd), ("clean_cmd", &o.clean_cmd)] {
        let Some(command) = command else { continue };
        let runs = |c: &&&Cell| c.needs.as_deref() == Some(name) || c.phases.iter().any(|p| p.needs.as_deref() == Some(name));
        let ran: Vec<&&Cell> = cells.iter().filter(|c| runs(c)).collect();
        if ran.is_empty() {
            continue;
        }
        let flag = if o.command == "arm" { "arm".to_string() } else { format!("--{}", name.replace('_', "-")) };
        let Some(program) = crate::program_of(command) else {
            return Err(format!("{flag} names no program to run"));
        };
        let plain = crate::plain(&program);
        let found = if plain { crate::shell_finds(&program, user::is_root().then_some(me)) } else { None };
        if plain && found.is_none() {
            return Err(format!("{flag} runs {program}, and {}'s shell finds none: name a program on its PATH, a path or a builtin", me.name));
        }
        let named = format!("{{program:{name}}}");
        let traced = !o.no_trace && ran.iter().any(|c| c.trace.as_ref().is_some_and(|t| t.pattern.contains(&named)));
        if traced && !program.contains('/') && !found.is_some_and(|f| f.starts_with('/')) {
            warnings.push(format!("{flag} runs {program} first, the shell's own: The recorded draw, which traces it by that name, traces none of the command"));
        }
    }
    Ok(warnings)
}

/// Each variable a bench's words may name, with what the command line gave
/// it.
fn given_vars(o: &Opts) -> [(&'static str, &Option<String>); 3] {
    [("cmd", &o.cmd), ("clean_cmd", &o.clean_cmd), ("duration", &o.duration)]
}

/// The benches PRISM carries, as a usage line lists them.
fn carried() -> String {
    BENCHES.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
}

/// The text of the bench `target` names, one PRISM carries or a file's, and
/// what a refusal of it calls it.
pub(crate) fn bench_text(target: &str) -> Result<(String, String), String> {
    match BENCHES.iter().find(|(name, _)| *name == target) {
        Some((_, text)) => Ok((text.to_string(), format!("PRISM's {target} bench"))),
        None if target.contains('/') || target.ends_with(".toml") => Ok((fs::read_to_string(target).map_err(|e| format!("{target}: {e}"))?, target.to_string())),
        None => Err(format!("no bench {target}: {} or a bench file's path", carried())),
    }
}

pub(crate) fn load_bench(target: &str) -> Result<Bench, String> {
    let (text, source) = bench_text(target)?;
    pb::parse(&text).map_err(|e| format!("{source}: {e}"))
}

/// The cells --cells names, in the bench's order, or else each no opt_in
/// keeps out, and whether they are other than those.
pub(crate) fn select<'a>(bench: &'a Bench, named: Option<&str>) -> Result<(Vec<&'a Cell>, bool), String> {
    let default: Vec<&Cell> = bench.cells.iter().filter(|c| !c.opt_in).collect();
    let Some(list) = named else {
        return Ok((default, false));
    };
    if bench.cells.is_empty() {
        return Err(format!("--cells: {} runs no cell, its loads held alone", bench.name));
    }
    let names: Vec<&str> = list.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    if let Some(unknown) = names.iter().find(|n| bench.cell(n).is_none()) {
        let all: Vec<&str> = bench.cells.iter().map(|c| c.name.as_str()).collect();
        return Err(format!("--cells: {} has no cell {unknown} ({})", bench.name, all.join(", ")));
    }
    let cells: Vec<&Cell> = bench.cells.iter().filter(|c| names.contains(&c.name.as_str())).collect();
    if cells.is_empty() {
        return Err("--cells names no cell".into());
    }
    let other = cells.len() != default.len() || cells.iter().zip(&default).any(|(a, b)| a.name != b.name);
    Ok((cells, other))
}

fn parse_cores(text: &str) -> Result<Vec<usize>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<usize>().map_err(|_| format!("--cores {text}: comma-separated CPU counts")))
        .collect()
}

/// The labelled readings in one line, as the report's columns show them.
pub(crate) fn said(cell: &Cell, readings: &Readings) -> String {
    let words: Vec<String> = cell
        .readings
        .iter()
        .filter_map(|r| {
            let label = r.label.as_ref()?;
            let value = readings.iter().find(|(n, _)| *n == r.name).map(|(_, v)| v)?;
            let shown = match value {
                Value::Num(v) => format!("{v:.prec$}{}", r.unit, prec = r.digits),
                _ => "--".into(),
            };
            Some(format!("{}={shown}", label.replace(' ', "_")))
        })
        .collect();
    words.join(" ")
}

/// What every arm of a run shares.
struct Shared<'a> {
    bench: &'a Bench,
    cells: &'a [&'a Cell],
    iterations: usize,
    /// The bench's order, or Rotate for a pass in rounds.
    order: Order,
    settle: Duration,
    run: &'a str,
    me: &'a User,
    layout: &'a Layout,
    staged: &'a Staged,
    /// The command line's variables and the calibration's.
    vars: &'a [(String, String)],
    sx: &'a SchedExt,
    /// montauk, when the run takes its cells' recorded draws.
    montauk: Option<&'a Path>,
    /// montauk, when a cell of the run reads counters.
    metrics: Option<&'a Path>,
    /// Each recorded draw also samples where inside each BPF program the
    /// cycles go.
    bpf_lines: bool,
    /// The probe sets each recorded draw arms beside its cell's own.
    probes: &'a [String],
    /// The fields of the loaded scheduler's maps each run reads beside its
    /// cell's own.
    maps: &'a [String],
    /// The box's cpufreq governors, which a cell with a governor sets.
    governors: &'a Governors,
    /// Each arm's folder of the run's recordings, which go with a run that
    /// writes no report.
    unreported: &'a Unreported,
    /// The run's one arm is the box as it stands: Nothing is loaded, and
    /// what the box runs stays up.
    standing: bool,
}

/// One arm's turn at a width: Its load, the iterations it runs and its unload.
struct Pass<'a> {
    arm: &'a FieldArm,
    n: usize,
    online: &'a [u32],
    its: Range<usize>,
}

/// The bench's stream over the run: None once it is gone.
struct Audio {
    spec: stream::Spec,
    stream: Option<Stream>,
    /// The node that clocked it when it started.
    driver: Option<String>,
    /// What the report says of it.
    note: String,
}

impl Audio {
    fn start(spec: stream::Spec) -> Audio {
        match spec.start() {
            Ok(stream) => {
                let note = format!("{} plays silent at {}/{} on {}", spec.node, stream::QUANTUM, stream::RATE, stream.driver);
                log::info(format!("Stream: {note}"));
                Audio { driver: Some(stream.driver.clone()), spec, stream: Some(stream), note }
            }
            Err(why) => {
                log::warn(format!("the stream did not start, so no run reads a counter it gates: {why}"));
                Audio { spec, stream: None, driver: None, note: format!("not played, so no run reads a counter it gates: {why}") }
            }
        }
    }

    /// Whether it plays, started again first when it ended: Gone for the
    /// rest of the run when it does not come back.
    fn playing(&mut self) -> bool {
        let Some(stream) = self.stream.as_mut() else { return false };
        if stream.alive() {
            return true;
        }
        log::warn(format!("the stream {} ended: starting it again", self.spec.node));
        match self.spec.start() {
            Ok(again) => {
                self.stream = Some(again);
                true
            }
            Err(why) => {
                log::warn(format!("the stream did not come back, so no run from here reads a counter it gates: {why}"));
                self.note.push_str(&format!("; it ended during the run and did not come back ({why}), so no run after reads a counter it gates"));
                self.stream = None;
                false
            }
        }
    }

    /// What a montauk takes beside PRISM's environment while it plays.
    fn env(&self) -> Vec<(OsString, OsString)> {
        if self.stream.is_some() { self.spec.remote() } else { Vec::new() }
    }

    fn stop(&mut self) {
        if let Some(stream) = self.stream.take() {
            stream.stop();
        }
    }
}

/// Whether the arm still holds: Its scheduler loaded and the kernel's log
/// clean, or, for EEVDF, sched_ext still off, or, for the box as it stood
/// under `standing`, sched_ext still running that.
fn holds(loaded: &mut Option<Loaded>, standing: Option<&str>, sx: &SchedExt, watch: &mut Option<Watch>) -> Option<String> {
    if let Some(w) = watch.as_mut()
        && let Ok(Some(crash)) = w.check()
    {
        return Some(format!("the kernel logged: {crash}"));
    }
    match (loaded.as_mut(), standing) {
        (Some(l), _) => l.ejected(sx),
        (None, Some(stood)) => Some(sx.arm()).filter(|now| now != stood).map(|now| format!("gave way to {now}")),
        (None, None) => sx.ops().map(|ops| format!("{ops} loaded under EEVDF")),
    }
}

/// A pass's arm as a wait asks after it: Whether it still holds, asked as
/// the kernel tells of a change to it and on no clock.
pub(crate) struct Asked<'a> {
    loaded: &'a mut Option<Loaded>,
    standing: Option<&'a str>,
    sx: &'a SchedExt,
    watch: &'a mut Option<Watch>,
    changes: &'a mut Changes,
    label: &'a str,
    /// The first reason it gave.
    pub(crate) first: Option<String>,
}

impl Asked<'_> {
    /// Why the arm no longer holds. What the kernel told of is taken first,
    /// so its word reads ready at the next change and not before.
    fn why(&mut self) -> Option<String> {
        self.changes.take();
        holds(self.loaded, self.standing, self.sx, self.watch)
    }
}

impl Holds for Asked<'_> {
    fn left(&mut self) -> Option<String> {
        let why = self.why()?;
        let said = format!("{} {why}", self.label);
        self.first.get_or_insert(why);
        Some(said)
    }

    /// sched_ext's word of its scheduler, the scheduler's own end and the
    /// kernel log's next line.
    fn events(&self) -> Vec<BorrowedFd<'_>> {
        let mut events = Vec::with_capacity(3);
        events.extend(self.changes.event());
        events.extend(self.loaded.as_ref().map(Loaded::end));
        events.extend(self.watch.as_ref().map(Watch::event));
        events
    }

    fn ask(&self, wait: Duration) -> Duration {
        self.changes.ask(wait)
    }
}

/// A trace pattern with {scheduler} as the arm's scheduler process and each
/// {program:VAR} as the process its variable's shell command runs: Under
/// EEVDF a name that holds {scheduler} is left out.
pub(crate) fn pattern(pattern: &str, comm: Option<&str>, vars: &[(String, String)]) -> String {
    let names: Vec<String> = pattern
        .split(',')
        .map(str::trim)
        .filter_map(|name| {
            let name = programs(name, vars)?;
            match comm {
                _ if !name.contains("{scheduler}") => Some(name),
                Some(c) => Some(name.replace("{scheduler}", c)),
                None => None,
            }
        })
        .collect();
    names.join(",")
}

/// `name` with each {program:VAR} as the process name VAR's shell command
/// runs as: None where the run gives no VAR.
fn programs(name: &str, vars: &[(String, String)]) -> Option<String> {
    const OPEN: &str = "{program:";
    let mut out = name.to_string();
    while let Some(open) = out.find(OPEN) {
        let close = open + out[open..].find('}')?;
        let var = &out[open + OPEN.len()..close];
        let command = vars.iter().find(|(k, _)| k == var).map(|(_, v)| v.as_str())?;
        let comm = comm_of(command)?;
        out.replace_range(open..=close, &comm);
    }
    Some(out)
}

/// The name a shell command's program runs as: Its file name, cut to the 15
/// bytes the kernel keeps of a process's name.
fn comm_of(command: &str) -> Option<String> {
    let program = crate::program_of(command)?;
    let name = Path::new(&program).file_name()?.to_string_lossy().into_owned();
    let mut end = name.len().min(15);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    Some(name[..end].to_string())
}

/// Whether a process runs under a name that holds `name`, as montauk's trace
/// matches one: Any part of the name, the letters' case aside. A /proc that
/// cannot be listed says nothing against it.
fn runs(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Ok(procs) = fs::read_dir("/proc") else { return true };
    procs.flatten().any(|p| {
        p.file_name().to_str().is_some_and(|pid| pid.bytes().all(|b| b.is_ascii_digit()))
            && fs::read_to_string(p.path().join("comm")).is_ok_and(|comm| comm.trim_end().to_ascii_lowercase().contains(&name))
    })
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
pub(crate) fn read_capture(bench: &Bench, montauk: &Path, t: &Trace, pids: &BTreeMap<String, Vec<u32>>, events: &Path, d: &mut Draw) {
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
pub(crate) fn read_reports(bench: &Bench, montauk: &Path, events: &Path, d: &mut Draw) {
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

/// The CPU time taken on the box so far, one edge of what else runs beside
/// a timed run: None, said once, where the kernel's cgroup tree gives none.
fn spent() -> Option<Spent> {
    static SAID: Once = Once::new();
    match Spent::now() {
        Ok(spent) => Some(spent),
        Err(e) => {
            SAID.call_once(|| log::warn(format!("what else runs beside a timed run is unread: {e}")));
            None
        }
    }
}

/// One run of `cell`, under its governor where it names one: Each CPU's own
/// comes back as the run ends, and a CPU that will not take it fails the run
/// before any of it starts.
pub(crate) fn run_governed(governors: &Governors, cell: &Cell, ctx: &Context, dir: &Path, arm: &mut dyn Holds) -> pb::Run {
    let _governed = match &cell.governor {
        Some(gov) => match governors.set_all(gov) {
            Ok(change) => change,
            Err(e) => return pb::Run { failures: vec![format!("governor {gov}: {e}")], ..pb::Run::default() },
        },
        None => None,
    };
    pb::run_cell(cell, ctx, dir, arm)
}

/// What the recording at `events` holds of how the draw's processes ended:
/// How many ended, whether any that ran an image still ran when montauk
/// stopped, and how each process `left` names, which PRISM had to end,
/// began.
pub(crate) fn say_ends(montauk: &std::ffi::OsStr, events: &Path, left: &[Left], title: &str) {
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
pub(crate) fn outside(montauk: &OsStr, events: &Path, before: &BTreeSet<u32>, redact: bool, title: &str) -> Option<pb::Outside> {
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
    let longest = holds.longest(before, HELD_NAMED);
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

/// What the recording at `at` holds of the readings served to montauk's
/// providers while it ran, a scheduler's own among them, a label that names
/// a process hashed in a bench that redacts: None where no provider served,
/// or montauk gave none.
pub(crate) fn served(montauk: &OsStr, at: &Path, redact: bool, title: &str) -> Vec<pb::Served> {
    match pc::served(montauk, at, redact) {
        Ok(found) => found.into_iter().map(|s| pb::Served { family: s.family, labels: s.labels, value: s.value }).collect(),
        Err(e) => {
            log::warn(format!("{title}: the readings served to montauk go unread: {e}"));
            Vec::new()
        }
    }
}

/// The cell's recorded draw under the arm `up`, `label` in its reports: One
/// more run of the cell under a montauk recording, ahead of its timed
/// iterations, its rest taken before the recording starts. A run that fails
/// reads nothing of its capture but the bench's draw reports and what was
/// served to montauk, the evidence, and a scheduler that left during it or
/// by its end is marked in the recording ahead of them. None when the width
/// is too narrow for one.
fn draw(s: &Shared, cell: &Cell, ctx: &Context, at: &Path, title: &str, label: &str, up: &mut Up) -> Option<Draw> {
    let (Some(montauk), Some(t)) = (s.montauk, &cell.trace) else { return None };
    let comm = up.comm.clone();
    let comm = comm.as_deref();
    let Some(taken) = t.load(ctx.cpus.len()) else {
        log::info(format!("{title}: not recorded, {NARROW}"));
        return None;
    };
    let (load, drain) = (&ctx.cpus[..taken], ctx.cpus[taken..].last().copied());
    let beside_load = ctx.cpus.last().copied().filter(|_| t.pinned);
    let mut d = Draw { load: load.len(), drain, pinned: beside_load, dir: at.to_path_buf(), ..Draw::default() };
    if let Err(why) = pb::rest(cell, &mut up.asked(s.sx, label)) {
        d.failures.push(why);
        return Some(d);
    }
    // A program's processes are one entry, as a timed cell's are: montauk
    // ranks each process by itself.
    let others: Vec<(String, f64)> = match pc::anomalies(montauk.as_os_str(), RANKED) {
        Ok(ranked) => {
            let took: Vec<(String, f64)> = ranked.into_iter().filter(|a| a.comm != "prism" && Some(a.comm.as_str()) != comm).map(|a| (a.comm, a.cpu_pct)).collect();
            pb::busiest(&took, BUSY_PCT, RANKED)
        }
        Err(e) => {
            log::warn(format!("{title}: what runs beside the draw is unknown: {e}"));
            Vec::new()
        }
    };
    let mut spec = Recorder::new(montauk, pattern(&t.pattern, comm, ctx.vars));
    spec.classes = t.classes.clone();
    spec.sched_detail = t.sched_detail;
    spec.probes = t.probes.iter().chain(s.probes.iter().filter(|set| !t.probes.contains(set))).cloned().collect();
    spec.syscalls = t.syscalls.clone();
    spec.bpf_lines = s.bpf_lines;
    spec.cpus = drain.or(beside_load).map(|c| vec![c]);
    let on = match (drain, beside_load) {
        (Some(c), _) => format!(", montauk alone on cpu{c}"),
        (None, Some(c)) => format!(", montauk on cpu{c}"),
        (None, None) => String::new(),
    };
    let busy: Vec<String> = others.iter().map(|(comm, pct)| format!("{comm} {pct:.0}%")).collect();
    let beside = if busy.is_empty() { String::new() } else { format!(" (beside {})", busy.join(", ")) };
    log::info(format!("{title}: recording one draw, its load on {} CPUs{on}{beside}", load.len()));
    let start_c = pb::thermal::cpu_max_c();
    // PRISM keeps off montauk's CPU with the draw's load: What runs there is
    // montauk alone.
    let pinned = match drain.map(|_| Pinned::to(load)) {
        Some(Err(e)) => {
            log::warn(format!("{title}: PRISM may run on montauk's CPU: {e}"));
            None
        }
        pinned => pinned.and_then(Result::ok),
    };
    // What runs beside PRISM before the recording and the draw's load start:
    // A thread among these is of neither, whatever the recording traces.
    let before = prism_core::threads_beside();
    let recording = match Recording::start(&spec, at, Some(s.me)) {
        Ok(recording) => recording,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => guard::halt(),
        Err(e) => {
            drop(pinned);
            d.not_recorded = Some(e.to_string());
            let _ = user::give_tree(at, Some(s.me));
            return Some(d);
        }
    };
    // A redacted draw keeps no name of what runs beside it, only its share:
    // The log, the user's own, named them.
    d.beside = if s.bench.redact { others.into_iter().map(|(_, pct)| (String::new(), pct)).collect() } else { others };
    d.thermal[0] = start_c;
    let (events, said_log) = (recording.events.clone(), recording.log.clone());
    let draw_ctx = Context { cpus: load, mask: drain.is_some().then_some(load), ..*ctx };
    let reading = maps::start(&cell.mapped(s.maps), s.sx, at, Some(s.me), title);
    let (run, left, read) = {
        let mut asked = up.asked(s.sx, label);
        let run = run_governed(s.governors, &cell.drawn(), &draw_ctx, at, &mut asked);
        (run, asked.first, reading.map(|reading| reading.stop(title)).unwrap_or_default())
    };
    // A draw that started nothing left nothing running to measure at rest:
    // Its recording ends with its length.
    let ended = recording.stop(if cell.starts() { pc::QUIET } else { Duration::ZERO });
    drop(pinned);
    d.thermal[1] = pb::thermal::cpu_max_c();
    // What the maps held is summed up once the recording has stopped, so
    // that no process PRISM starts for it runs under montauk.
    d.mapped = maps::said(read, title);
    if ended.code != Some(0) {
        log::warn(format!("{title}: montauk {ended} on its stop ({})", said_log.display()));
    }
    let carries = |class: &str| t.classes.as_deref().is_none_or(|held| held.split(',').any(|c| c.trim() == class));
    if carries("exec") && carries("exit") {
        say_ends(montauk.as_os_str(), &events, &run.left, title);
    }
    // The run asks no later than its last phase's end, so the arm is asked
    // once more for a scheduler that left through the recording's quiet:
    // holds() answers the same once an arm has left, and the call after the
    // draw agrees with this one.
    let reason = left.or_else(|| holds(&mut up.loaded, up.standing.as_deref(), s.sx, &mut up.watch));
    if let (Some(reason), Some(_)) = (&reason, &up.loaded)
        && let Err(e) = fs::write(at.join(EJECTED), prism_sched::ejected_marker(label, reason, &cell.name, load.len()) + "\n")
    {
        log::warn(format!("{title}: the ejection's marker: {e}"));
    }
    if let Err(e) = user::give_tree(at, Some(s.me)) {
        log::warn(format!("{}: {e}", at.display()));
    }
    d.statuses = run.statuses;
    d.outputs = run.outputs;
    d.served = served(montauk.as_os_str(), at, s.bench.redact, title);
    if !run.failures.is_empty() {
        d.failures = run.failures;
        read_reports(s.bench, montauk, &events, &mut d);
        analyses_to(at, s.me);
        return Some(d);
    }
    match pb::take(cell, &run.series, &s.bench.hist_edges) {
        Ok(taken) => {
            d.readings = Some(taken.readings);
            d.failures.extend(taken.past);
        }
        Err(failures) => d.failures.extend(failures),
    }
    read_capture(s.bench, montauk, t, &run.pids, &events, &mut d);
    if carries("sched") {
        d.outside = outside(montauk.as_os_str(), &events, &before, s.bench.redact, title);
    }
    read_reports(s.bench, montauk, &events, &mut d);
    analyses_to(at, s.me);
    // A cell with no column of its own says its recording alone.
    let said = d.readings.as_ref().map(|r| said(cell, r)).filter(|read| !read.is_empty()).map_or_else(String::new, |read| format!("{read}, "));
    log::info(format!("{title}: recorded {said}{}", at.display()));
    Some(d)
}

/// What montauk's text reports wrote beside the capture at `at` given to the
/// user, as the recording is.
pub(crate) fn analyses_to(at: &Path, me: &User) {
    let analyses = at.join("montauk");
    if analyses.exists()
        && let Err(e) = user::give_tree(&analyses, Some(me))
    {
        log::warn(format!("{}: {e}", analyses.display()));
    }
}

/// An arm up for a pass: Its scheduler loaded, or EEVDF holding, the
/// kernel's log watched and what the bench's [arm] runs the load under.
pub(crate) struct Up {
    loaded: Option<Loaded>,
    watch: Option<Watch>,
    /// sched_ext's word that what it runs may have changed.
    changes: Changes,
    /// Its scheduler's process name, which a draw traces.
    comm: Option<String>,
    under: Option<Under>,
    /// What sched_ext ran as the arm came up, where the arm is the box as
    /// it stands.
    standing: Option<String>,
}

impl Up {
    /// The machine as it stands, for a pass that loads nothing: What
    /// sched_ext runs now is the arm, `watch` its kernel's log and `comm`
    /// its scheduler's process name where one is known.
    pub(crate) fn standing(sx: &SchedExt, watch: Option<Watch>, comm: Option<String>) -> Up {
        Up { loaded: None, watch, changes: sx.changes(), comm, under: None, standing: Some(sx.arm()) }
    }

    /// The arm as a wait asks after it, `label` ahead of each reason a
    /// cell's run is given.
    pub(crate) fn asked<'a>(&'a mut self, sx: &'a SchedExt, label: &'a str) -> Asked<'a> {
        Asked { loaded: &mut self.loaded, standing: self.standing.as_deref(), sx, watch: &mut self.watch, changes: &mut self.changes, label, first: None }
    }

    /// Why the arm no longer holds: None while it does.
    pub(crate) fn gone(&mut self, sx: &SchedExt) -> Option<String> {
        holds(&mut self.loaded, self.standing.as_deref(), sx, &mut self.watch)
    }

    /// Its scheduler's process name, which a draw traces.
    pub(crate) fn comm(&self) -> Option<&str> {
        self.comm.as_deref()
    }
}

/// The kernel's log, watched for what a scheduler's fall leaves in it, each
/// name hashed where `redact` asks: None where it cannot be opened, said.
pub(crate) fn watched(redact: bool) -> Option<Watch> {
    match Watch::open(Path::new(prism_sched::KMSG)) {
        Ok(w) => Some(w.redacting(redact)),
        Err(e) => {
            log::warn(format!("the kernel log goes unwatched: {e}"));
            None
        }
    }
}

/// The process a load runs under, by its program's name.
struct Under {
    name: String,
    child: Child,
}

/// How many of the lines a load's scan flagged its failures name.
const FLAGS_NAMED: usize = 10;

/// Start the process each load of the bench runs under, {cpus} in its words
/// the width, its output in the run's one file of it.
fn start_under(s: &Shared, words: &[String], n: usize) -> Result<Under, String> {
    let argv: Vec<String> = words.iter().map(|w| w.replace("{cpus}", &n.to_string())).collect();
    let file = s.layout.tmp.join(format!("{}-under.log", s.run));
    log::info(format!("under: {}", argv.join(" ")));
    let spawn = Spawn::new(&argv).stdout(Output::Path(file.clone())).stderr(Output::Path(file)).cwd(&s.layout.tmp);
    match spawn.start() {
        Ok(child) => Ok(Under { name: program(&argv[0]), child }),
        Err(_) if guard::exiting() => guard::halt(),
        Err(e) => Err(format!("{} did not start: {e}", argv[0])),
    }
}

/// Bring the pass's arm up: Why it did not, when it did not.
fn up(s: &Shared, p: &Pass, result: &mut ArmResult) -> Result<Up, String> {
    let watch = watched(s.bench.redact);
    let Some(words) = &p.arm.argv else {
        if s.standing {
            let up = Up::standing(s.sx, watch, None);
            result.scheduler = up.standing.clone().unwrap_or_default();
            return Ok(up);
        }
        if let Some(ops) = s.sx.ops() {
            log::error(format!("EEVDF did not come up: sched_ext still holds {ops}"));
            return Err(format!("sched_ext still holds {ops}"));
        }
        result.scheduler = "eevdf".into();
        return Ok(Up { loaded: None, watch, changes: s.sx.changes(), comm: None, under: None, standing: None });
    };
    let argv: Vec<OsString> = words.iter().map(|w| OsString::from(w.replace("{cpus}", &p.n.to_string()))).collect();
    let mut spec = load_spec(argv, p.arm.mode.clone(), s.settle, s.me, s.layout);
    let mut under = None;
    if let Some(a) = &s.bench.arm {
        spec.stop_signal = a.stop.number();
        spec.stop_bound = Duration::from_secs_f64(a.bound_s());
        if a.reads_output() {
            spec.stderr = spec.stdout.clone();
        }
        if let Some(words) = &a.under {
            under = Some(start_under(s, words, p.n)?);
        }
    }
    let mut l = match prism_sched::load(s.sx, spec) {
        Ok(l) => l,
        Err(LoadError::Interrupted) => guard::halt(),
        Err(e) => {
            log::error(format!("{}: {e}", p.arm.name));
            if let LoadError::Failed { tail, .. } = &e
                && !tail.is_empty()
            {
                for line in tail.lines() {
                    log::raw(line);
                }
            }
            return Err(e.to_string());
        }
    };
    file_stdout(&mut l, s.me, s.layout);
    result.scheduler = l.ops().to_string();
    let comm = match s.montauk {
        Some(_) => match fs::read_to_string(format!("/proc/{}/comm", l.pid())) {
            Ok(name) => Some(name.trim().to_string()),
            Err(e) => {
                log::warn(format!("{}: its process name is unknown, so no draw traces it: {e}", result.label()));
                None
            }
        },
        None => None,
    };
    Ok(Up { loaded: Some(l), watch, changes: s.sx.changes(), comm, under, standing: None })
}

/// Hold the load until the bench's [arm] hold has passed since its
/// scheduler started, asking whether it holds as the kernel tells of a
/// change to it: An ejection ends the hold.
fn hold(s: &Shared, up: &mut Up, result: &mut ArmResult) {
    let (Some(secs), Some(l)) = (s.bench.arm.as_ref().and_then(|a| a.hold), up.loaded.as_ref()) else { return };
    if result.ejected.is_some() {
        return;
    }
    let end = l.started() + Duration::from_secs_f64(secs);
    let label = result.label();
    let over = Instant::now().saturating_duration_since(end);
    if !over.is_zero() {
        log::warn(format!("{label}: its cells ended {:.1}s past its hold of {secs}s", over.as_secs_f64()));
    }
    let mut asked = up.asked(s.sx, &label);
    loop {
        if let Some(why) = asked.why() {
            log::error(format!("EJECTED: {label} {why}"));
            result.ejected = Some(why);
            return;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        guard::halt_if_exiting();
        child::wait_any([], &asked.events(), asked.ask(left));
    }
}

/// Grade a load's stop as the bench's [arm] asks: How its scheduler ended
/// when its signal reached it, the lines its output's scan flagged, and the
/// head and tail of its output.
fn grade(a: &pb::Arm, ended: Option<&Ended>, load: &mut Load) {
    match ended {
        Some(e) if e.killed() => load.failures.push(format!(
            "it overran PRISM's stop bound: {} went {}s unanswered and PRISM's SIGKILL ended it, so its exit is unread",
            a.stop.name(),
            a.bound_s()
        )),
        Some(e) if e.sent.is_some() => {
            if let Some(exit) = &a.exit
                && !e.code.is_some_and(|c| exit.contains(&c))
            {
                let codes: Vec<String> = exit.iter().map(i32::to_string).collect();
                load.failures.push(format!("it {e}, and its stop takes exit {}", codes.join(" or ")));
            }
        }
        _ => {}
    }
    if let Some(scan) = &a.scan {
        match pb::scan(&load.output, scan) {
            Ok(flagged) => {
                load.flagged = flagged.len();
                for (n, line) in flagged.iter().take(FLAGS_NAMED) {
                    load.failures.push(format!("its output, line {n}: {}", line.trim()));
                }
                if flagged.len() > FLAGS_NAMED {
                    load.failures.push(format!("its output: {} more lines flagged", flagged.len() - FLAGS_NAMED));
                }
            }
            Err(e) => load.failures.push(format!("its output's scan did not run: {e}")),
        }
    }
    if a.head + a.tail > 0 {
        match pb::shown(&load.output, a.head, a.tail) {
            Ok((head, between, tail)) => {
                load.head = head;
                load.between = between;
                load.tail = tail;
            }
            Err(e) => log::warn(format!("{}: its output did not read: {e}", load.output.display())),
        }
    }
}

/// What the process a load ran under did: An exit of its own but 0 fails
/// the load, and one still running is stopped with nothing of it read.
fn under_ended(mut u: Under, load: &mut Load) {
    if u.child.running() {
        u.child.stop();
        return;
    }
    match u.child.wait() {
        Ok(e) if e.code == Some(0) => {}
        Ok(e) => load.failures.push(format!("{} {e} while the scheduler held, so the load ran without it", u.name)),
        Err(e) => load.failures.push(format!("{}: {e}", u.name)),
    }
}

/// Take the pass's arm down: Its scheduler stopped, its sched_ext events
/// added to the arm's, its load graded as the bench's [arm] asks and the
/// kernel's log saved, a file a pass when the bench rotates.
fn down(s: &Shared, p: &Pass, mut up: Up, result: &mut ArmResult) {
    result.thermal[1] = pb::thermal::cpu_max_c();
    if let Some(turn) = result.turns.last_mut() {
        turn.thermal[1] = result.thermal[1];
    }
    if let Some(l) = up.loaded.take() {
        let (output, pid) = (l.stdout().to_path_buf(), l.pid());
        let unloaded = l.stop(s.sx, UNLOAD);
        if let Some(turn) = result.turns.last_mut() {
            turn.events.clone_from(&unloaded.events);
        }
        for (event, count) in unloaded.events {
            match result.events.iter_mut().find(|(e, _)| *e == event) {
                Some((_, total)) => *total += count,
                None => result.events.push((event, count)),
            }
        }
        if !unloaded.unregistered {
            log::error(format!("sched_ext still holds {} after its stop", unloaded.ops));
            result.ejected.get_or_insert_with(|| "it did not unregister on its stop".into());
        }
        let ended = unloaded.exit.as_ref().map_or_else(|| "did not end".into(), ToString::to_string);
        let mut load = Load { after: p.its.end - 1, pid, output, ended, ..Load::default() };
        if let Some(a) = &s.bench.arm {
            grade(a, unloaded.exit.as_ref(), &mut load);
        }
        if result.ejected.is_none()
            && let Some(w) = up.watch.as_mut()
            && let Ok(Some(crash)) = w.check()
        {
            load.failures.push(format!("the kernel logged at its stop: {crash}"));
        }
        if let Some(u) = up.under.take() {
            under_ended(u, &mut load);
        }
        for f in &load.failures {
            log::error(format!("{} {}C, load {}: {f}", result.label(), p.n, result.loads.len() + 1));
        }
        result.loads.push(load);
    }
    if let Some(w) = up.watch.as_mut() {
        let ops = (result.scheduler != "eevdf").then_some(result.scheduler.as_str());
        let name = match s.order {
            Order::Rotate => format!("{}-{}c-{}.log", s.run, p.n, p.its.start + 1),
            Order::Arm => format!("{}-{}c.log", s.run, p.n),
        };
        let path = s.layout.cache.join(Layout::subject(ops, p.arm.mode.as_deref())).join("dmesg").join(name);
        if let Err(e) = w.save(&path, &result.scheduler, Some(s.me)) {
            log::warn(format!("the kernel log was not saved: {e}"));
        }
    }
}

/// Where an arm's cells write at its width.
fn root(s: &Shared, arm: &FieldArm, n: usize, result: &ArmResult) -> PathBuf {
    let ops = (result.scheduler != "eevdf").then_some(result.scheduler.as_str());
    Layout::arm_dir(&s.layout.tmp, ops, arm.mode.as_deref(), s.run).join(format!("{n}c"))
}

/// A metrics recording for one timed run of a cell with counters to read:
/// None when it has none, or when montauk did not start, said why.
fn record_counters(s: &Shared, counters: &[&Counter], dir: &Path, env: Vec<(OsString, OsString)>, title: &str) -> Option<Logged> {
    let montauk = s.metrics.filter(|_| !counters.is_empty())?;
    let mut spec = Logger::new(montauk);
    spec.pmu = counters.iter().any(|c| c.family.starts_with(pc::PMU_FAMILY));
    spec.env = env;
    match Logged::start(&spec, &dir.join("montauk"), Some(s.me)) {
        Ok(logged) => Some(logged),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => guard::halt(),
        Err(e) => {
            log::warn(format!("{title}: no counter is read: {e}"));
            None
        }
    }
}

/// Each counter's value over the run `logged` recorded, a counter's rise or a
/// gauge's mean, a one-value series file in `dir` beside the run's own: One
/// montauk read nothing of has none, said why. One read by a label joins no
/// series: What rose under each of the label's values goes to the
/// iteration's counted with the values that did not rise, named in the log,
/// the user's own, and unnamed in a bench that redacts. What the recording
/// holds of the readings served to montauk goes to the iteration with them,
/// as a draw's does, since the recording goes with the pass.
fn read_counters(s: &Shared, logged: Logged, counters: &[&Counter], dir: &Path, iteration: &mut Iteration, title: &str) {
    let Some(montauk) = s.metrics else { return };
    let (scrapes, said) = (logged.scrapes.clone(), logged.log.clone());
    if let Err(e) = logged.stop() {
        log::warn(format!("{title}: no counter is read: {e}"));
        return;
    }
    iteration.served = served(montauk.as_os_str(), &scrapes, s.bench.redact, title);
    let none_of = |c: &Counter, labels: &[(String, String)]| {
        let held: Vec<String> = labels.iter().map(|(k, v)| format!(" {k}={v}")).collect();
        let with = if held.is_empty() { String::new() } else { format!(" with{}", held.concat()) };
        log::warn(format!("{title}: montauk recorded no {} series{with} ({})", c.family, said.display()));
    };
    let mut read: Vec<(&str, pc::Series)> = Vec::new();
    for c in counters {
        let earlier = |name: &str, label: &str| read.iter().find(|(n, _)| *n == name).and_then(|(_, s)| s.label(label)).map(String::from);
        let Some(labels) = c.labels_with(earlier) else {
            log::warn(format!("{title}: {} is not read: a counter it names read nothing", c.series));
            continue;
        };
        if let Some(each) = &c.each {
            match pc::series(montauk.as_os_str(), &scrapes, &c.family) {
                Ok(all) => {
                    let held = all.iter().filter(|s| labels.iter().all(|(k, v)| s.label(k) == Some(v.as_str())));
                    let told: Vec<(String, f64)> = held.filter_map(|s| Some((s.label(each)?.to_string(), s.value))).collect();
                    if told.is_empty() {
                        none_of(c, &[labels.as_slice(), &[(each.clone(), "*".to_string())]].concat());
                        continue;
                    }
                    let (mut rose, mut still) = (pb::risen(&told), pb::still(&told));
                    let named: Vec<String> = rose.iter().map(|(name, rise)| format!("{name} {rise}")).collect();
                    log::info(format!("{title}: {}: {}", c.label.as_deref().unwrap_or(&c.series), if named.is_empty() { "none".to_string() } else { named.join(", ") }));
                    if s.bench.redact {
                        rose.iter_mut().for_each(|(name, _)| name.clear());
                        still.clear();
                    }
                    iteration.counted.push(pb::Counted { series: c.series.clone(), each: each.clone(), rose, still });
                }
                Err(e) => log::warn(format!("{title}: {}: {e}", c.series)),
            }
            continue;
        }
        match pc::collapsed(montauk.as_os_str(), &scrapes, &c.family, &labels) {
            Ok(Some((value, first))) => {
                let file = dir.join(format!("{}.txt", c.series));
                let _ = fs::remove_file(&file);
                match user::new_file(&file, Some(s.me)).and_then(|mut f| f.write_all(format!("{value}\n").as_bytes())) {
                    Ok(()) => {
                        iteration.series.insert(c.series.clone(), vec![file]);
                        read.push((c.series.as_str(), first));
                    }
                    Err(e) => log::warn(format!("{title}: {}: {e}", file.display())),
                }
            }
            Ok(None) => none_of(c, &labels),
            Err(e) => log::warn(format!("{title}: {}: {e}", c.series)),
        }
    }
}

/// Each cell's iterations of the pass under its arm, up, the cell's draw
/// ahead of them on the arm's first pass: Stopped where the arm stops
/// holding. `primed` names each primed cell that has had its unread run.
fn run_cells(s: &Shared, p: &Pass, up: &mut Up, audio: &mut Option<Audio>, primed: &mut Vec<String>, result: &mut ArmResult) {
    let label = result.label();
    let root = root(s, p.arm, p.n, result);
    // The arm's folder holds every width's: Held before a cell writes there.
    match root.parent().map_or(Ok(()), |arm| s.unreported.hold(arm)) {
        Ok(()) => {}
        Err(_) if guard::exiting() => guard::halt(),
        Err(e) => log::warn(format!("{label}: an interrupted run would leave its recordings in {}: {e}", root.display())),
    }
    let scaled = s.bench.scaled.iter().map(|k| (k.name.clone(), k.value(p.online.len()).to_string()));
    let vars: Vec<(String, String)> = s.vars.iter().cloned().chain(scaled).collect();
    let workload = |name: &str| s.staged.path(name);
    let ctx = Context { cpus: p.online, workload: &workload, vars: &vars, user: Some(s.me), mask: None };
    let n = p.n;
    for cell in s.cells {
        let at = match result.cells.iter().position(|c| c.cell == cell.name) {
            Some(at) => at,
            None => {
                result.cells.push(CellResult { cell: cell.name.clone(), draw_only: cell.draw_only, ..CellResult::default() });
                result.cells.len() - 1
            }
        };
        let cr = &mut result.cells[at];
        if cr.skipped.is_some() {
            continue;
        }
        if let Some(why) = cell.sits_out(n, &vars, s.montauk.is_some()) {
            log::info(format!("{}: skipped, {why}", cell.title));
            cr.skipped = Some(why);
            continue;
        }
        let title = format!("{} [{label}] {n}C", cell.title);
        // A primed cell runs once, read by nothing, ahead of the first run
        // of it in the pass, whichever arm and width that falls to.
        if cell.primed && !primed.contains(&cell.name) {
            primed.push(cell.name.clone());
            log::info(format!("{title}, one run nothing reads, ahead of the pass's first"));
            let run = run_governed(s.governors, cell, &ctx, &root.join(&cell.name).join("primed"), &mut up.asked(s.sx, &label));
            for f in &run.failures {
                log::warn(format!("{title}, the run nothing reads: {f}"));
            }
            if let Some(why) = holds(&mut up.loaded, up.standing.as_deref(), s.sx, &mut up.watch) {
                log::error(format!("EJECTED: {label} {why}"));
                result.ejected = Some(why);
                return;
            }
        }
        // A cell with timed iterations draws once, ahead of the first; a
        // draw-only cell draws once an iteration, its draws its runs.
        let draws = if cell.draw_only { p.its.clone() } else { 0..usize::from(p.its.start == 0) };
        let numbered = cell.draw_only && s.iterations > 1;
        if s.montauk.is_some() && cell.trace.is_some() {
            for k in draws {
                let (at, title) = if numbered {
                    (root.join(&cell.name).join(format!("draw-{}", k + 1)), format!("{title}, draw {}/{}", k + 1, s.iterations))
                } else {
                    (root.join(&cell.name).join("draw"), title.clone())
                };
                let drawn = draw(s, cell, &ctx, &at, &title, &label, up);
                let gone = holds(&mut up.loaded, up.standing.as_deref(), s.sx, &mut up.watch);
                let narrow = drawn.is_none();
                if let Some(mut d) = drawn {
                    if let Some(why) = &gone {
                        d.gone = true;
                        let said = format!("{label} {why}");
                        if !d.failures.iter().any(|f| f.ends_with(&said)) {
                            d.failures.push(said);
                        }
                    }
                    if let Some(why) = &d.not_recorded {
                        log::error(format!("{title}, draw: not recorded: {why}"));
                    }
                    for f in &d.failures {
                        log::error(format!("{title}, draw: {f}"));
                    }
                    cr.draws.push(d);
                }
                if let Some(why) = gone {
                    log::error(format!("EJECTED: {label} {why}"));
                    result.ejected = Some(why);
                    return;
                }
                if narrow {
                    break;
                }
            }
        }
        if cell.draw_only {
            if cr.draws.is_empty() {
                cr.skipped = Some(NARROW.into());
            }
            continue;
        }
        for it in p.its.clone() {
            log::info(format!("{title}, iteration {}/{}", it + 1, s.iterations));
            let dir = root.join(&cell.name).join((it + 1).to_string());
            let rested = pb::rest(cell, &mut up.asked(s.sx, &label));
            let playing = audio.as_mut().is_some_and(Audio::playing);
            let counted = cell.counted(playing);
            let (logged, run, other_work, busy, read) = match rested {
                Ok(()) => {
                    let logged = record_counters(s, &counted, &dir, audio.as_ref().map(Audio::env).unwrap_or_default(), &title);
                    // The programs behind what else ran are read at the two
                    // moments its share is, where the share is read at all.
                    let reading = maps::start(&cell.mapped(s.maps), s.sx, &dir, Some(s.me), &title);
                    let before = spent();
                    let ran_before = before.map(|_| Processes::now());
                    let run = run_governed(s.governors, cell, &ctx, &dir, &mut up.asked(s.sx, &label));
                    let other_work = before.zip(spent()).map(|(before, after)| before.until(&after).others_pct());
                    let busy = other_work.and(ran_before).map_or_else(Vec::new, |was| {
                        let took: Vec<(String, f64)> = was.until(&Processes::now()).into_iter().map(|t| (t.name, t.pct)).collect();
                        pb::busiest(&took, BUSY_PCT, RANKED)
                    });
                    (logged, run, other_work, busy, reading.map(|reading| reading.stop(&title)).unwrap_or_default())
                }
                Err(why) => (None, pb::Run { failures: vec![why], ..pb::Run::default() }, None, Vec::new(), Vec::new()),
            };
            // A redacted iteration keeps no name of what ran beside it, only
            // its share: The log, the user's own, names them.
            let beside = if s.bench.redact { busy.iter().map(|(_, pct)| (String::new(), *pct)).collect() } else { busy.clone() };
            let mut iteration = Iteration {
                readings: None,
                failures: run.failures,
                series: run.series,
                statuses: run.statuses,
                outputs: run.outputs,
                other_work,
                beside,
                counted: Vec::new(),
                served: Vec::new(),
                mapped: Vec::new(),
                gone: false,
            };
            if let Some(logged) = logged {
                read_counters(s, logged, &counted, &dir, &mut iteration, &title);
            }
            // Summed up once the counters' montauk has stopped, as a draw's
            // are once its recording has.
            iteration.mapped = maps::said(read, &title);
            let gone = holds(&mut up.loaded, up.standing.as_deref(), s.sx, &mut up.watch);
            if let Some(why) = &gone {
                iteration.gone = true;
                let said = format!("{label} {why}");
                if !iteration.failures.iter().any(|f| f.ends_with(&said)) {
                    iteration.failures.push(said);
                }
            }
            if iteration.failures.is_empty() {
                match pb::take(cell, &iteration.series, &s.bench.hist_edges) {
                    Ok(taken) => {
                        // What it read is said whether or not it held; a
                        // cell with no column of its own says it held. What
                        // else ran beside it follows either.
                        let named: Vec<String> = busy.iter().map(|(name, pct)| format!("{name} {pct:.0}%")).collect();
                        let named = if named.is_empty() { String::new() } else { format!(" ({})", named.join(", ")) };
                        let beside = other_work.map(|share| format!(" OTHER_WORK={share:.1}%{named}")).unwrap_or_default();
                        match said(cell, &taken.readings) {
                            read if !read.is_empty() => log::info(format!("{title}: {read}{beside}")),
                            _ if taken.past.is_empty() => log::info(format!("{title}: held{beside}")),
                            _ => {}
                        }
                        iteration.readings = Some(taken.readings);
                        iteration.failures = taken.past;
                    }
                    Err(failures) => iteration.failures = failures,
                }
            }
            for f in &iteration.failures {
                log::error(format!("{title}: {f}"));
            }
            cr.iterations.push(iteration);
            if let Some(why) = gone {
                log::error(format!("EJECTED: {label} {why}"));
                result.ejected = Some(why);
                return;
            }
        }
    }
}

/// One pass of an arm: Up, its cells' iterations, down. An arm that does
/// not come up on its first pass is out of the run; on a later one it is
/// ejected, and what it ran stands.
fn pass(s: &Shared, p: &Pass, audio: &mut Option<Audio>, primed: &mut Vec<String>, result: &mut ArmResult) {
    let label = pb::label(&p.arm.name, p.arm.mode.as_deref());
    match s.order {
        Order::Rotate => log::section(&label, &format!("{} cores, iteration {}/{}", p.n, p.its.start + 1, s.iterations)),
        Order::Arm => log::section(&label, &format!("{} cores", p.n)),
    }
    let mut up = match up(s, p, result) {
        Ok(up) => up,
        Err(why) if p.its.start == 0 => {
            result.not_up = Some(why);
            return;
        }
        Err(why) => {
            let why = format!("it did not come up for iteration {}: {why}", p.its.start + 1);
            log::error(format!("EJECTED: {label} {why}"));
            result.ejected = Some(why);
            return;
        }
    };
    let start_c = pb::thermal::cpu_max_c();
    if result.thermal[0].is_none() {
        result.thermal[0] = start_c;
    }
    result.turns.push(Turn { after: p.its.end - 1, thermal: [start_c, None], events: Vec::new() });
    run_cells(s, p, &mut up, audio, primed, result);
    hold(s, &mut up, result);
    down(s, p, up, result);
}

/// Each cell an arm ran at width `n`, pooled over its iterations that held.
fn pool_cells(s: &Shared, arm: &FieldArm, n: usize, result: &mut ArmResult) {
    let label = result.label();
    let root = root(s, arm, n, result);
    for cr in result.cells.iter_mut().filter(|c| c.skipped.is_none() && !c.draw_only) {
        let Some(cell) = s.cells.iter().find(|c| c.name == cr.cell) else { continue };
        cr.mapped = pb::pool_mapped(&cr.iterations);
        match pb::pool(cell, &cr.iterations, &s.bench.hist_edges, &root.join(&cell.name), Some(s.me)) {
            Ok((readings, spread)) => {
                cr.pooled = Some(readings);
                cr.spread = spread;
            }
            Err(failures) => {
                for f in &failures {
                    log::error(format!("{} [{label}] {n}C, pooled: {f}", cell.title));
                }
                cr.unpooled = failures;
            }
        }
    }
}

/// What a calibration printed of the keys it gives, each a KEY=VALUE line of
/// its stdout.
fn calibrate(c: &Calibrate, staged: &Staged) -> Result<Vec<(String, String)>, String> {
    let program = staged.path(&c.run[0]).map_or_else(|| OsString::from(&c.run[0]), PathBuf::into_os_string);
    let argv: Vec<OsString> = std::iter::once(program).chain(c.run[1..].iter().map(OsString::from)).collect();
    let shown = c.run.join(" ");
    let out = Spawn::new(&argv).answer().map_err(|e| format!("{shown} did not run: {e}"))?;
    if out.ended.code != Some(0) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let said = stderr.trim().lines().last().map_or_else(String::new, |l| format!(": {l}"));
        return Err(format!("{shown} {}{said}", out.ended));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let printed: Vec<(&str, &str)> = stdout.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
    c.gives
        .iter()
        .map(|key| match printed.iter().rev().find(|(k, _)| k == key) {
            Some((_, v)) if !v.is_empty() => Ok((key.clone(), v.to_string())),
            _ => Err(format!("{shown} printed no {key}=VALUE line")),
        })
        .collect()
}

/// One value a calibration gives, at the run's start and at its end.
struct Calibrated {
    key: String,
    start: String,
    end: Option<String>,
}

impl Calibrated {
    /// How far the end stands from the start, as a share of it.
    fn drift(&self) -> Option<f64> {
        let start: f64 = self.start.parse().ok()?;
        let end: f64 = self.end.as_ref()?.parse().ok()?;
        (start != 0.0).then_some(end / start - 1.0)
    }

    fn said(&self) -> String {
        match (&self.end, self.drift()) {
            (Some(end), Some(d)) => format!("{}={} on EEVDF, {end} at the end ({:+.1}%)", self.key, self.start, d * 100.0),
            (Some(end), None) => format!("{}={} on EEVDF, {end} at the end", self.key, self.start),
            (None, _) => format!("{}={} on EEVDF", self.key, self.start),
        }
    }
}

fn value_json(v: &Value) -> Json {
    match v {
        Value::Num(n) => Json::Num(*n),
        Value::Missing => Json::Null,
        Value::Hist(h) => Json::obj([
            ("edges", Json::Arr(h.edges.iter().map(|e| Json::Num(*e)).collect())),
            ("cumulative", Json::Arr(h.cumulative.iter().map(|c| Json::Int(i64::try_from(*c).unwrap_or(i64::MAX))).collect())),
            ("count", Json::Int(i64::try_from(h.count).unwrap_or(i64::MAX))),
            ("sum", Json::Num(h.sum)),
        ]),
    }
}

fn readings_json(r: &Option<Readings>) -> Json {
    match r {
        Some(readings) => Json::obj(readings.iter().map(|(name, v)| (name.as_str(), value_json(v)))),
        None => Json::Null,
    }
}

fn verdict_json(v: &pb::Verdict) -> Json {
    let offender = |o: &pb::Offender| {
        Json::obj([
            ("id", Json::str(&o.id)),
            ("kind", Json::str(&o.kind)),
            ("obj", Json::opt_str(o.obj.clone())),
            ("metric", Json::str(&o.metric)),
            ("value", o.value.map_or(Json::Null, Json::Num)),
        ])
    };
    Json::obj([
        ("said", Json::str(&v.said)),
        ("class", Json::opt_str(v.class.clone())),
        ("offenders", Json::Arr(v.offenders.iter().map(offender).collect())),
    ])
}

/// Each status series by name, as the ends its processes came to.
fn statuses_json(s: &BTreeMap<String, Vec<i64>>) -> Json {
    Json::obj(s.iter().map(|(name, ends)| (name.as_str(), Json::Arr(ends.iter().map(|e| Json::Int(*e)).collect()))))
}

fn outputs_json(o: &[PathBuf]) -> Json {
    Json::Arr(o.iter().map(|p| Json::str(p.to_string_lossy())).collect())
}

/// What ran beside a draw or a timed iteration, each by its name, null in a
/// bench that redacts, with its share of one CPU.
fn beside_json(beside: &[(String, f64)]) -> Json {
    let one = |(comm, pct): &(String, f64)| Json::obj([("comm", Json::opt_str(Some(comm.clone()).filter(|c| !c.is_empty()))), ("cpu_pct", Json::Num(*pct))]);
    Json::Arr(beside.iter().map(one).collect())
}

/// What a run read of its scheduler's maps: Each field with the file of its
/// samples, sublimation's describe of them and why it was not read.
pub(crate) fn mapped_json(read: &[Mapped]) -> Json {
    let field = |m: &Mapped| {
        let said = m.said.as_ref().map_or(Json::Null, |d| {
            let whole = [("min", &d.min), ("q25", &d.q25), ("q50", &d.q50), ("q75", &d.q75), ("max", &d.max)].map(|(stat, value)| (stat, Json::Whole(value.to_string())));
            let n = ("n", Json::Int(i64::try_from(d.n).unwrap_or(i64::MAX)));
            Json::obj(std::iter::once(n).chain(whole).chain([("mean", Json::Num(d.mean)), ("stdev", Json::Num(d.stdev))]))
        });
        Json::obj([
            ("of", Json::str(&m.of)),
            ("samples", Json::opt_str(m.file.as_ref().map(|file| file.to_string_lossy()))),
            ("said", said),
            ("unread", Json::opt_str(m.unread.clone())),
        ])
    };
    Json::Arr(read.iter().map(field).collect())
}

fn draw_json(d: &Draw) -> Json {
    let num = |v: Option<f64>| v.map_or(Json::Null, Json::Num);
    Json::obj([
        ("dir", Json::str(d.dir.to_string_lossy())),
        ("load_cpus", Json::Int(d.load as i64)),
        ("drain_cpu", Json::opt_int(d.drain.map(i64::from))),
        ("pinned_cpu", Json::opt_int(d.pinned.map(i64::from))),
        ("not_recorded", Json::opt_str(d.not_recorded.clone())),
        ("readings", readings_json(&d.readings)),
        ("statuses", statuses_json(&d.statuses)),
        ("outputs", outputs_json(&d.outputs)),
        ("mapped", mapped_json(&d.mapped)),
        ("traced", Json::obj(d.traced.iter().map(|(name, v)| (name.as_str(), num(*v))))),
        ("verdicts", Json::obj(d.verdicts.iter().map(|v| (v.label.as_str(), verdict_json(v))))),
        ("reports", Json::obj(d.reports.iter().map(|(label, text)| (label.as_str(), Json::str(text))))),
        ("beside", beside_json(&d.beside)),
        (
            "outside",
            d.outside.as_ref().map_or(Json::Null, |o| {
                let held = o.held.iter().map(|h| {
                    Json::obj([
                        ("comm", Json::opt_str(Some(h.comm.clone()).filter(|c| !c.is_empty()))),
                        ("cpu", Json::Int(i64::from(h.cpu))),
                        ("longest_ms", Json::Num(h.longest_ms)),
                        ("runs", Json::Int(i64::try_from(h.runs).unwrap_or(i64::MAX))),
                    ])
                });
                Json::obj([
                    ("held", Json::Arr(held.collect())),
                    ("runs_read", Json::Int(i64::try_from(o.read).unwrap_or(i64::MAX))),
                    ("runs_unread", Json::Int(i64::try_from(o.unread).unwrap_or(i64::MAX))),
                    ("dropped_events", Json::Int(i64::try_from(o.dropped).unwrap_or(i64::MAX))),
                ])
            }),
        ),
        ("served", served_json(&d.served)),
        ("thermal", Json::obj([("start_c", num(d.thermal[0])), ("end_c", num(d.thermal[1]))])),
        ("failures", Json::Arr(d.failures.iter().map(Json::str).collect())),
    ])
}

/// What a recording held of the readings served to montauk, a draw's or a
/// timed iteration's: Each series by its family and labels with its value.
fn served_json(served: &[pb::Served]) -> Json {
    let one = |s: &pb::Served| {
        Json::obj([
            ("family", Json::str(&s.family)),
            ("labels", Json::obj(s.labels.iter().map(|(k, v)| (k.as_str(), Json::str(v))))),
            ("value", Json::Num(s.value)),
        ])
    };
    Json::Arr(served.iter().map(one).collect())
}

/// What a counter read by a label gave over an iteration: Each value of the
/// label that rose, its name empty in a bench that redacts, and each that
/// did not, none of them kept in one.
fn counted_json(c: &pb::Counted) -> Json {
    let rose = c.rose.iter().map(|(value, rise)| Json::obj([("value", Json::str(value)), ("rise", Json::Num(*rise))]));
    Json::obj([
        ("series", Json::str(&c.series)),
        ("each", Json::str(&c.each)),
        ("rose", Json::Arr(rose.collect())),
        ("still", Json::Arr(c.still.iter().map(Json::str).collect())),
    ])
}

fn cell_json(c: &CellResult) -> Json {
    Json::obj([
        ("held", Json::Bool(c.held())),
        ("draw_only", Json::Bool(c.draw_only)),
        ("skipped", Json::opt_str(c.skipped.clone())),
        ("draws", Json::Arr(c.draws.iter().map(draw_json).collect())),
        ("pooled", readings_json(&c.pooled)),
        ("mapped", mapped_json(&c.mapped)),
        ("unpooled", Json::Arr(c.unpooled.iter().map(Json::str).collect())),
        ("spread", Json::obj(c.spread.iter().map(|(name, sd)| (name.as_str(), Json::Num(*sd))))),
        (
            "iterations",
            Json::Arr(
                c.iterations
                    .iter()
                    .map(|i| {
                        Json::obj([
                            ("readings", readings_json(&i.readings)),
                            ("statuses", statuses_json(&i.statuses)),
                            ("outputs", outputs_json(&i.outputs)),
                            ("other_work_pct", i.other_work.map_or(Json::Null, Json::Num)),
                            ("beside", beside_json(&i.beside)),
                            ("counted", Json::Arr(i.counted.iter().map(counted_json).collect())),
                            ("served", served_json(&i.served)),
                            ("mapped", mapped_json(&i.mapped)),
                            ("failures", Json::Arr(i.failures.iter().map(Json::str).collect())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// The build `arm` runs, as its program reads now: None for an arm that
/// loads nothing and for a program that does not read. Its tree is the one
/// PRISM made that the program stands in, where that tree vouches for it.
fn build_of(arm: &FieldArm, me: &User) -> Option<Build> {
    let path = Path::new(arm.argv.as_ref()?.first()?);
    let (binary, tree) = match prism_arms::old::build_of(path, me) {
        Ok(read) => read,
        Err(e) => {
            log::warn(format!("{}: its rows name no build: {e}", path.display()));
            return None;
        }
    };
    let tree = tree.unwrap_or_else(|why| {
        log::warn(format!("{}: its rows name no tree: {why}", path.display()));
        None
    });
    Some(Build { binary, tree: tree.map(|made| Tree { digest: made.tree, commit: made.commit, dirty: made.dirty }) })
}

/// Whether `arm`'s program reads now as `build` says it read: The same
/// digest, of the same tree.
fn still(arm: &FieldArm, build: &Build, me: &User) -> bool {
    let now = arm.argv.as_ref().and_then(|argv| prism_arms::old::build_of(Path::new(&argv[0]), me).ok());
    now.is_some_and(|(binary, tree)| binary == build.binary && tree.ok().flatten().map(|made| made.tree) == build.tree.as_ref().map(|t| t.digest.clone()))
}

fn build_json(b: &Build) -> Json {
    let tree = b.tree.as_ref().map_or(Json::Null, |t| Json::obj([("digest", Json::str(&t.digest)), ("commit", Json::str(&t.commit)), ("dirty", Json::Bool(t.dirty))]));
    Json::obj([("binary", Json::str(&b.binary)), ("tree", tree)])
}

fn arm_json(a: &ArmResult) -> Json {
    let num = |v: Option<f64>| v.map_or(Json::Null, Json::Num);
    Json::obj([
        ("scheduler", Json::str(&a.scheduler)),
        ("mode", Json::opt_str(a.mode.clone())),
        ("cores", Json::Int(a.cores as i64)),
        ("build", a.build.as_ref().map_or(Json::Null, build_json)),
        ("held", Json::Bool(a.held())),
        ("not_up", Json::opt_str(a.not_up.clone())),
        ("not_up_at", Json::opt_int(a.not_up_at.map(|w| w as i64))),
        ("ejected", Json::opt_str(a.ejected.clone())),
        ("thermal", Json::obj([("start_c", num(a.thermal[0])), ("end_c", num(a.thermal[1]))])),
        (
            "events",
            Json::obj(a.events.iter().map(|(k, v)| (k.as_str(), Json::Int(i64::try_from(*v).unwrap_or(i64::MAX))))),
        ),
        ("cells", Json::obj(a.cells.iter().map(|c| (c.cell.as_str(), cell_json(c))))),
        ("loads", Json::Arr(a.loads.iter().map(load_json).collect())),
    ])
}

fn load_json(l: &Load) -> Json {
    Json::obj([
        ("last_iteration", Json::Int(l.after as i64 + 1)),
        ("pid", Json::Int(i64::from(l.pid))),
        ("output", Json::str(l.output.to_string_lossy())),
        ("ended", Json::str(&l.ended)),
        ("held", Json::Bool(l.held())),
        ("flagged", Json::Int(l.flagged as i64)),
        ("failures", Json::Arr(l.failures.iter().map(Json::str).collect())),
    ])
}

/// montauk, when a cell of the run takes a recorded draw: Each one does
/// unless --no-trace.
fn recorder(o: &Opts, bench: &Bench, cells: &[&Cell]) -> Result<Option<PathBuf>, String> {
    if o.no_trace || !cells.iter().any(|c| c.trace.is_some()) {
        return Ok(None);
    }
    let mut probes = cells.iter().filter_map(|c| c.trace.as_ref()).flat_map(|t| &t.probes);
    if let Some(bad) = probes.find(|p| !pc::PROBES.contains(&p.as_str())) {
        return Err(format!("{}: no montauk probe set {bad} ({})", bench.name, pc::PROBES.join(", ")));
    }
    match tools::on_path("montauk") {
        Some(path) => Ok(Some(path)),
        None => Err("the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into()),
    }
}

/// The montauk each part of a run reads with, where the run has the part.
struct Montauks {
    /// The rounds' analyst.
    analyst: Option<PathBuf>,
    /// The recorder of the recorded draws.
    montauk: Option<PathBuf>,
    /// The recorder of the cells' counters and the stream.
    metrics: Option<PathBuf>,
}

fn montauks(o: &Opts, bench: &Bench, cells: &[&Cell]) -> Result<Montauks, String> {
    let analyst = match o.rounds {
        Some(_) => match tools::on_path("montauk") {
            Some(path) => Some(path),
            None => return Err("--rounds reads its rounds with montauk, and no montauk is on PATH: install it".into()),
        },
        None => None,
    };
    Ok(Montauks { analyst, montauk: recorder(o, bench, cells)?, metrics: metrics(bench, cells)? })
}

/// montauk, when a cell of the run reads counters or the bench plays a
/// stream, which montauk reads: Only a counter the stream does not gate
/// refuses a run without it.
fn metrics(bench: &Bench, cells: &[&Cell]) -> Result<Option<PathBuf>, String> {
    let counters: Vec<&Counter> = cells.iter().flat_map(|c| &c.counters).collect();
    if counters.is_empty() && bench.stream.is_none() {
        return Ok(None);
    }
    match tools::on_path("montauk") {
        Some(path) => Ok(Some(path)),
        None if counters.iter().any(|c| !c.stream) => Err("the cells' counters need montauk, and no montauk is on PATH: install it".into()),
        None => Ok(None),
    }
}

/// The box's CPUs, online or not.
pub fn present(cpus: &Cpus) -> Result<Vec<u32>, String> {
    fs::read_to_string(cpus.root().join("present")).map(|text| prism_host::parse_list(&text)).map_err(|e| format!("the present CPUs: {e}"))
}

/// The widths a run of `bench` takes on a box of `max` CPUs, or why it takes
/// none.
pub fn widths_on(bench: &Bench, cores: Option<&[usize]>, max: usize) -> Result<Vec<usize>, String> {
    if cores.is_some() && bench.at_max() {
        log::info(format!("--cores: {} runs at the box's {max} CPUs alone", bench.name));
    }
    let widths = bench.widths(cores, max, &prism_host::core_counts(max));
    match widths.is_empty() {
        true => Err(format!("no width of {} fits this box's {max} CPUs", bench.name)),
        false => Ok(widths),
    }
}

/// Bring back any CPU a run before this one left offline: A width below the
/// box's count would otherwise read as the box's count. The box's count is
/// its present CPUs.
fn online_all(cpus: &Cpus) -> Result<usize, String> {
    let present = present(cpus)?;
    let offline: Vec<u32> = present.iter().copied().filter(|&c| !cpus.is_online(c)).collect();
    if !offline.is_empty() {
        log::warn(format!("CPUs {offline:?} are offline; bringing them online for the bench"));
        for cpu in offline {
            cpus.set_online(cpu, true).map_err(|e| format!("cpu{cpu} did not come online: {e}"))?;
        }
    }
    Ok(present.len())
}

/// Write `text` at `path`, `me`'s, over what is there.
pub(crate) fn wrote(path: &Path, text: &str, me: &User) -> io::Result<()> {
    let _ = fs::remove_file(path);
    user::new_file(path, Some(me)).and_then(|mut f| f.write_all(text.as_bytes()))
}

/// What a pass in rounds owes where it is stopped: The read of the rounds it
/// finished, by a PRISM of its own, since one on its way out starts no work
/// that its guard would hold.
fn read_if_stopped(dir: &Path, me: &User) -> io::Result<guard::Cleanup> {
    let (dir, me) = (dir.to_path_buf(), me.clone());
    guard::register(Stage::Final, "rounds", move || {
        if !dir.join(prism_bench::rounds::MANIFEST).is_file() {
            return log::info("no round of the pass had ended: none is kept");
        }
        let read = [OsStr::new(child::OWN), OsStr::new("compare"), OsStr::new("--rounds"), dir.as_os_str()];
        match Spawn::new(read).as_user(&me).run_in_undo() {
            Ok(ended) if ended.code == Some(0) => log::info(format!("ROUNDS: {}, those the pass finished", dir.display())),
            Ok(ended) => log::warn(format!("the rounds the pass finished are kept and not read: {ended}: {}", dir.display())),
            Err(e) => log::warn(format!("the rounds the pass finished are kept and not read: {e}: {}", dir.display())),
        }
    })
}

pub fn run(o: &Opts) -> i32 {
    // An arm that records runs here with no field: Its one arm is the box
    // as it stands.
    let standing = o.command == "arm";
    let bench = match (standing, o.target.as_deref()) {
        (true, _) => pb::parse(ARM).map_err(|e| format!("PRISM's arm bench: {e}")),
        (false, Some(target)) => load_bench(target),
        (false, None) => return usage(format!("bench takes a bench: {} or a bench file's path", carried())),
    };
    if o.bpf_lines && o.no_trace {
        return usage("--bpf-lines samples the recorded draws, which --no-trace takes away");
    }
    if !o.probes.is_empty() && o.no_trace {
        return usage("--probes arms the recorded draws, which --no-trace takes away");
    }
    let mut bench = match bench {
        Ok(bench) => bench,
        Err(e) => return usage(e),
    };
    for load in &o.background {
        match background::words(load) {
            Ok(words) => bench.cells.iter_mut().for_each(|cell| cell.background.push(Proc::worker(words.clone()))),
            Err(e) => return usage(e),
        }
    }
    let (cells, subset) = match select(&bench, o.cells.as_deref()) {
        Ok(found) => found,
        Err(e) => return usage(e),
    };
    if cells.is_empty() && o.rounds.is_some() {
        return usage(format!("--rounds reads each round's timed iterations, and {} runs no cell", bench.name));
    }
    let given = given_vars(o);
    let lacks = |c: &&Cell| c.needs.as_deref().is_some_and(|v| given.iter().any(|(k, val)| *k == v && val.is_none()));
    if !cells.is_empty() && cells.iter().all(lacks) {
        let mut flags: Vec<String> = cells.iter().filter_map(|c| c.needs.as_deref()).map(|v| format!("--{}", v.replace('_', "-"))).collect();
        flags.dedup();
        return usage(format!("every cell of the run runs only with {}, and none is given", flags.join(" or ")));
    }
    if !cells.is_empty() && cells.iter().all(|c| c.draw_only) {
        if o.no_trace {
            return usage("every cell of the run runs as its recorded draw alone, which --no-trace takes away");
        }
        if o.rounds.is_some() {
            return usage("--rounds reads each round's timed iterations, and every cell of the run runs as its recorded draw alone");
        }
    }
    let cores = match o.cores.as_deref().map(parse_cores).transpose() {
        Ok(cores) => cores,
        Err(e) => return usage(e),
    };
    let me = match User::invoking() {
        Ok(me) => me,
        Err(e) => return usage(format!("the invoking user: {e}")),
    };
    let sx = SchedExt::system();
    let found = match standing {
        true => Ok((vec![FieldArm { name: sx.arm(), mode: None, argv: None }], Vec::new())),
        false => prism_arms::field(o.only.as_deref(), o.schedulers.as_deref(), &o.arms, &me.home),
    };
    let (mut field, missing) = match found {
        Ok(found) => found,
        Err(e) => return usage(e),
    };
    // A bench's [arm] makes, holds and stops each load, and EEVDF loads nothing.
    let unloaded = bench.arm.is_some() && field.iter().any(|a| a.argv.is_none());
    if bench.arm.is_some() {
        field.retain(|a| a.argv.is_some());
        if field.is_empty() {
            return usage(format!("{} grades each load of a scheduler, and the field holds none: EEVDF loads nothing", bench.name));
        }
    }
    // Ahead of the run, where a load would refuse it in the middle of one.
    let refused = |a: &FieldArm| Some(format!("{}: {}", pb::label(&a.name, a.mode.as_deref()), prism_sched::program_refusal(a.argv.as_ref()?, Some(&me))?));
    if let Some(why) = field.iter().find_map(refused) {
        return usage(why);
    }
    if let Some(words) = bench.arm.as_ref().and_then(|a| a.under.as_ref())
        && !words[0].contains('/')
        && tools::on_path(&words[0]).is_none()
    {
        return usage(format!("{}'s loads run under {}, and no {} is on PATH: install it", bench.name, words[0], words[0]));
    }
    let shell_warnings = match unfound(o, &cells, &me) {
        Ok(warnings) => warnings,
        Err(why) => return usage(why),
    };
    if let Some(rounds) = o.rounds {
        let arms_alone = o.only.is_none() && o.schedulers.is_none() && !o.arms.is_empty();
        if let Some(why) = prism_arms::rounds_refusal(rounds, o.iterations.is_some(), arms_alone, field.len()) {
            return usage(why);
        }
    }
    // A bench that installs montauk finds it once its install has run.
    let found = if bench.install_montauk {
        None
    } else {
        match montauks(o, &bench, &cells) {
            Ok(found) => Some(found),
            Err(e) => return usage(e),
        }
    };
    let vars: Vec<(String, String)> = given_vars(o).into_iter().filter_map(|(k, v)| v.clone().map(|v| (k.to_string(), v))).collect();
    let iterations = o.rounds.or(o.iterations).unwrap_or(bench.iterations);
    let order = if o.rounds.is_some() { Order::Rotate } else { bench.order };
    let settle = o.settle.unwrap_or(Duration::from_secs_f64(bench.settle));
    // What the field and the run's commands leave to say, in a run's log
    // and beside a plan.
    let notes = || {
        for name in &missing {
            log::warn(format!("{name} is not on PATH; skipping it"));
        }
        for warning in &shell_warnings {
            log::warn(warning);
        }
        if unloaded {
            log::info(format!("EEVDF is no arm of {}: it loads nothing to hold and stop", bench.name));
        }
    };
    if o.plan {
        notes();
        return crate::plan::show(&crate::plan::Asked {
            o,
            bench: &bench,
            cells: &cells,
            field: &field,
            cores: cores.as_deref(),
            vars: &vars,
            iterations,
            order,
            settle: settle.as_secs_f64(),
            draws: found.as_ref().map_or(!o.no_trace && cells.iter().any(|c| c.trace.is_some()), |found| found.montauk.is_some()),
            montauk: found.as_ref().and_then(|found| found.montauk.as_deref()),
        });
    }
    if !user::is_root() {
        elevate(o);
    }
    let command = if standing { "arm".to_string() } else { format!("bench {}", bench.name) };
    crate::intro(&command, None);
    let (me, layout) = match setup(&o.command, o) {
        Ok(found) => found,
        Err(code) => return code,
    };
    notes();
    let _lock = match take_box(&me) {
        Ok(lock) => lock,
        Err(code) => return code,
    };
    let mut for_the_run = None;
    let Montauks { analyst, montauk, metrics } = match found {
        Some(found) => found,
        None => {
            for_the_run = match crate::montauk::ensure(&me) {
                Ok(run) => run,
                Err(code) => return code,
            };
            match montauks(o, &bench, &cells) {
                Ok(found) => found,
                Err(e) => return setup_error(e),
            }
        }
    };
    let stamp = log::stamp();
    let suffix: String = if subset { cells.iter().map(|c| format!("-{}", c.name)).collect() } else { String::new() };
    let run_name = format!("prism-{}{suffix}-{stamp}", bench.name);
    // A pass in rounds keeps each round as it ends, and one that is stopped
    // is read over those it has: The oldest of what the exit owes, so the
    // read comes once the box is back as it was.
    let rounds_dir = layout.cache.join(format!("{run_name}-rounds"));
    let owed = match o.rounds.map(|_| read_if_stopped(&rounds_dir, &me)).transpose() {
        Ok(owed) => owed,
        Err(e) => return setup_error(e),
    };
    // The box as it stands keeps the unit that runs its scheduler.
    let restart = match standing {
        true => None,
        false => match unit::set_aside(&sx, unit::For::Bench) {
            Ok(restart) => restart,
            Err(e) => return setup_error(e),
        },
    };
    let staged = match Staged::stage(Path::new(STAGE)) {
        Ok(staged) => staged,
        Err(e) => return setup_error(format!("the workloads did not stage in {STAGE}: {e}")),
    };
    let cpus = Cpus::system();
    // The box as it stands keeps a CPU that is offline as it is.
    let max = match standing {
        true => cpus.online().map(|online| online.len()).map_err(|e| format!("the online CPUs: {e}")),
        false => online_all(&cpus),
    };
    let max = match max {
        Ok(max) => max,
        Err(e) => return setup_error(e),
    };
    let widths = match widths_on(&bench, cores.as_deref(), max) {
        Ok(widths) => widths,
        Err(e) => return setup_error(e),
    };
    let names: Vec<String> = field.iter().map(|a| pb::label(&a.name, a.mode.as_deref())).collect();
    log::info(format!("Schedulers: {}", names.join(", ")));
    log::info(format!("Core counts: {widths:?}"));
    match cells.len() {
        0 => log::info("Cells: none, each load held alone"),
        _ => log::info(format!("Cells: {}", cells.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
    log::info(format!("Iterations: {iterations}"));
    if order == Order::Rotate {
        log::info("Order: an iteration a pass over the field, its order turned by one each pass");
    }
    if o.rounds.is_some() {
        log::info("Rounds: each iteration a round, read against itself beside the pooled comparison");
    }
    match &montauk {
        Some(path) => {
            let drawn: Vec<&str> = cells.iter().filter(|c| c.trace.is_some()).map(|c| c.name.as_str()).collect();
            log::info(format!("Recorded draws: {} ({})", drawn.join(", "), path.display()));
        }
        None if o.no_trace => log::info("Recorded draws: none, --no-trace"),
        None => {}
    }
    for (k, v) in &vars {
        log::info(format!("{k}: {v}"));
    }
    let opened = match &bench.calibrate {
        Some(c) => match calibrate(c, &staged) {
            Ok(values) => {
                let said: Vec<String> = values.iter().map(|(k, v)| format!("{k}={v}")).collect();
                log::info(format!("Calibration on EEVDF: {}", said.join(", ")));
                values
            }
            Err(e) => return setup_error(format!("the calibration: {e}")),
        },
        None => Vec::new(),
    };
    let given: Vec<(String, String)> = vars.iter().cloned().chain(opened.iter().cloned()).collect();
    let mut audio = bench.stream.as_ref().map(|st| {
        Audio::start(stream::Spec {
            node: st.node.clone(),
            montauk: metrics.clone(),
            user: me.clone(),
            log: layout.tmp.join(format!("{run_name}-stream.log")),
        })
    });
    let mut primed = Vec::new();
    let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let governors = Governors::system();
    let unreported = Unreported::default();
    let shared = Shared {
        bench: &bench,
        cells: &cells,
        iterations,
        order,
        settle,
        run: &run_name,
        me: &me,
        layout: &layout,
        staged: &staged,
        vars: &given,
        sx: &sx,
        montauk: montauk.as_deref(),
        metrics: metrics.as_deref(),
        bpf_lines: o.bpf_lines,
        probes: &o.probes,
        maps: &o.maps,
        governors: &governors,
        unreported: &unreported,
        standing,
    };
    let builds: Vec<Option<Build>> = field.iter().map(|arm| build_of(arm, &me)).collect();
    for (arm, build) in field.iter().zip(&builds) {
        if let Some(build) = build {
            log::info(format!("Build: {}: {}", pb::label(&arm.name, arm.mode.as_deref()), build.said()));
        }
    }
    let prom_at = |k: usize| layout.cache.join(format!("{run_name}-{}.prom", k + 1));
    let mut manifest = o.rounds.map(|_| Manifest::of(&bench, names.clone(), pc::COMPLETENESS));
    let mut results: Vec<ArmResult> = Vec::new();
    let mut not_run: Vec<(usize, String)> = Vec::new();
    // Each arm that did not come up, by its place in the field, and the width
    // it failed at: It runs at no width after.
    let mut out: Vec<(usize, usize)> = Vec::new();
    for &n in &widths {
        if out.len() == field.len() {
            log::error(format!("no arm came up: the run stops before {n} cores"));
            break;
        }
        log::blank();
        log::info(format!("[{n} CORES]"));
        let width = if n < max {
            match cpus.width(n) {
                Ok(width) => Some(width),
                Err(_) if guard::exiting() => guard::halt(),
                Err(e) => {
                    let why = format!("CPU hotplug for {n} cores failed: {e}");
                    log::error(format!("not run at {n} cores: {why}"));
                    not_run.push((n, why));
                    continue;
                }
            }
        } else {
            None
        };
        let online = cpus.online().unwrap_or_default();
        log::info(format!("Online: {} CPUs", online.len()));
        if !bench.scaled.is_empty() {
            let numbers: Vec<String> = bench.scaled.iter().map(|k| format!("{}={}", k.name, k.value(online.len()))).collect();
            log::info(format!("Scaled: {}", numbers.join(", ")));
        }
        let mut here: Vec<ArmResult> = field
            .iter()
            .zip(&builds)
            .map(|(arm, build)| ArmResult { scheduler: arm.name.clone(), mode: arm.mode.clone(), cores: n, build: build.clone(), ..ArmResult::default() })
            .collect();
        for (i, r) in here.iter_mut().enumerate() {
            if let Some(&(_, at)) = out.iter().find(|(j, _)| *j == i) {
                r.not_up_at = Some(at);
                log::info(format!("{}: {}", r.label(), r.out_of_run().unwrap_or_default()));
            }
        }
        match order {
            Order::Arm => {
                for (arm, r) in field.iter().zip(here.iter_mut()).filter(|(_, r)| r.ran()) {
                    pass(&shared, &Pass { arm, n, online: &online, its: 0..iterations }, &mut audio, &mut primed, r);
                }
            }
            Order::Rotate => {
                for it in 0..iterations {
                    let turned = prism_arms::rotation(field.len(), it);
                    for &i in &turned {
                        if here[i].ran() && here[i].ejected.is_none() {
                            pass(&shared, &Pass { arm: &field[i], n, online: &online, its: it..it + 1 }, &mut audio, &mut primed, &mut here[i]);
                        }
                    }
                    if let Some(manifest) = manifest.as_mut() {
                        // The round at this width beside the widths before it.
                        let before = results.len();
                        results.append(&mut here);
                        let meta = Meta {
                            version: VERSION,
                            iterations,
                            max_cpus: max,
                            cells: &cells,
                            subset,
                            vars: &vars,
                            notes: &[],
                            info: &o.info,
                            rows: &[],
                            not_run: &not_run,
                            like: &pc::like_completeness,
                            like_within: pc::LIKE_COMPLETENESS,
                        };
                        let prom = pb::prom(&bench, &meta, &results, it, unix);
                        here = results.split_off(before);
                        manifest.took(it, &turned, &here, &prom_at(it));
                        let kept = wrote(&prom_at(it), &prom, &me).map_err(|e| format!("{}: {e}", prom_at(it).display())).and_then(|()| rounds::keep_manifest(&rounds_dir, manifest, &me));
                        if let Err(e) = kept {
                            log::warn(format!("round {} is not kept should the pass be stopped: {e}", it + 1));
                        }
                    }
                }
            }
        }
        for (i, (arm, r)) in field.iter().zip(here.iter_mut()).enumerate() {
            pool_cells(&shared, arm, n, r);
            if r.not_up.is_some() {
                log::error(format!("{} did not come up at {n} cores: out of the rest of the run", r.label()));
                out.push((i, n));
            }
        }
        results.extend(here);
        if let Some(width) = width {
            width.restore();
        }
    }
    if let Some(a) = audio.as_mut() {
        a.stop();
    }
    // A build is the run's whole: A program that reads otherwise at the end
    // ran as more than one, and its rows name none.
    for (i, (arm, build)) in field.iter().zip(&builds).enumerate() {
        if build.as_ref().is_some_and(|build| !still(arm, build, &me)) {
            log::warn(format!("{}: its program changed during the run, so its rows name no build", pb::label(&arm.name, arm.mode.as_deref())));
            results.iter_mut().skip(i).step_by(field.len()).for_each(|r| r.build = None);
        }
    }
    let closed = bench.calibrate.as_ref().map(|c| calibrate(c, &staged));
    if let Some(aside) = restart {
        aside.back();
    }
    let calibrated: Vec<Calibrated> = opened
        .iter()
        .map(|(key, start)| Calibrated {
            key: key.clone(),
            start: start.clone(),
            end: closed.as_ref().and_then(|c| c.as_ref().ok()).and_then(|vs| vs.iter().find(|(k, _)| k == key)).map(|(_, v)| v.clone()),
        })
        .collect();
    if let Some(Err(e)) = &closed {
        log::warn(format!("the closing calibration: {e}"));
    }
    if let Some(limit) = bench.calibrate.as_ref().and_then(|c| c.drift) {
        for c in &calibrated {
            if let Some(d) = c.drift()
                && d.abs() > limit
            {
                log::warn(format!(
                    "the calibration's {} drifted {:+.1}% over the run, past {:.1}%: compare arms with care",
                    c.key,
                    d * 100.0,
                    limit * 100.0
                ));
            }
        }
    }
    let mut notes: Vec<(String, String)> = Vec::new();
    if !calibrated.is_empty() {
        let mut said = calibrated.iter().map(Calibrated::said).collect::<Vec<_>>().join("; ");
        if let Some(Err(e)) = &closed {
            said.push_str(&format!("; the closing run failed: {e}"));
        }
        notes.push(("CALIBRATION".into(), said));
    }
    if let Some(a) = &audio {
        notes.push(("STREAM".into(), a.note.clone()));
    }
    notes.extend(o.background.iter().map(|load| ("BACKGROUND".into(), load.clone())));
    let meta = Meta {
        version: VERSION,
        iterations,
        max_cpus: max,
        cells: &cells,
        subset,
        vars: &vars,
        notes: &notes,
        info: &o.info,
        rows: &[],
        not_run: &not_run,
        like: &pc::like_completeness,
        like_within: pc::LIKE_COMPLETENESS,
    };
    // A redacted report is the file a user sends, so it names no account:
    // Each path under their home is written from ~.
    let report = pb::text(&bench, &meta, &results);
    let report = if bench.redact { me.tilde(&report) } else { report };
    log::report(&report);
    let report_path = layout.cache.join(format!("{run_name}.log"));
    let reported = match wrote(&report_path, &report, &me) {
        Ok(()) => true,
        Err(e) => {
            log::error(format!("{}: {e}", report_path.display()));
            false
        }
    };
    log::info(format!("REPORT: {}", report_path.display()));
    if reported {
        unreported.reported();
    }
    // The whole pass is here, and its rounds are read over that.
    if let Some(owed) = owed {
        match guard::take(owed) {
            Some(undo) => drop(undo),
            None => guard::halt(),
        }
    }
    let mut proms = Vec::new();
    let mut whole = manifest.map(|m| Manifest { rounds: Vec::new(), ..m });
    for k in 0..iterations {
        let path = prom_at(k);
        match wrote(&path, &pb::prom(&bench, &meta, &results, k, unix), &me) {
            Ok(()) => {
                log::info(format!("METRICS: {}", path.display()));
                if let Some(m) = whole.as_mut() {
                    m.took(k, &prism_arms::rotation(field.len(), k), &results[..field.len().min(results.len())], &path);
                }
                proms.push(path);
            }
            Err(e) => log::error(format!("{}: {e}", path.display())),
        }
    }
    let read = |montauk: &Path, m: &Manifest| rounds::keep_manifest(&rounds_dir, m, &me).and_then(|()| rounds::read(&rounds_dir, m, montauk, &me));
    let rounds_read = analyst.as_deref().zip(whole.as_ref()).map(|(montauk, m)| match read(montauk, m) {
        Ok(text) => {
            log::report(&text);
            log::info(format!("ROUNDS: {}", rounds_dir.display()));
            true
        }
        Err(e) => {
            log::error(format!("the rounds' read: {e}"));
            false
        }
    });
    if let Some(run) = for_the_run {
        crate::montauk::after(run, reported);
    }
    let held = !results.is_empty() && results.iter().all(ArmResult::held) && not_run.is_empty() && rounds_read != Some(false);
    // An arm answers for its command, recorded or not: One that did not exit
    // 0 fails the arm.
    let failed = results.iter().flat_map(|r| &r.cells).flat_map(|c| &c.draws).flat_map(|d| d.statuses.values().flatten()).find(|&&status| status != 0);
    let held = match failed.filter(|_| standing) {
        Some(&status) => {
            let ended = if status < 0 { format!("ended by signal {}", -status) } else { format!("exited {status}") };
            log::info(format!("COMMAND: {ended}"));
            false
        }
        None => held,
    };
    if o.json {
        let value = |v: &str| v.parse::<f64>().map_or_else(|_| Json::str(v), Json::Num);
        let calibration = match bench.calibrate {
            Some(_) => Json::obj(calibrated.iter().map(|c| {
                let read = [
                    ("start", value(&c.start)),
                    ("end", c.end.as_deref().map_or(Json::Null, value)),
                    ("drift", c.drift().map_or(Json::Null, Json::Num)),
                ];
                (c.key.as_str(), Json::obj(read))
            })),
            None => Json::Null,
        };
        let played = audio.as_ref().map_or(Json::Null, |a| {
            Json::obj([("node", Json::str(&a.spec.node)), ("driver", Json::opt_str(a.driver.clone())), ("note", Json::str(&a.note))])
        });
        let doc = Json::obj([
            ("bench", Json::str(&bench.name)),
            ("stamp", Json::str(&stamp)),
            ("iterations", Json::Int(iterations as i64)),
            ("max_cpus", Json::Int(max as i64)),
            ("widths", Json::Arr(widths.iter().map(|&w| Json::Int(w as i64)).collect())),
            (
                "not_run",
                Json::Arr(not_run.iter().map(|(n, why)| Json::obj([("cores", Json::Int(*n as i64)), ("why", Json::str(why))])).collect()),
            ),
            ("cells", Json::Arr(cells.iter().map(|c| Json::str(&c.name)).collect())),
            ("background", Json::Arr(o.background.iter().map(Json::str).collect())),
            ("held", Json::Bool(held)),
            ("report", Json::str(report_path.to_string_lossy())),
            ("proms", Json::Arr(proms.iter().map(|p| Json::str(p.to_string_lossy())).collect())),
            ("rounds", Json::opt_str(rounds_read.filter(|&read| read).map(|_| rounds_dir.to_string_lossy()))),
            ("calibration", calibration),
            ("stream", played),
            ("arms", Json::Arr(results.iter().map(arm_json).collect())),
        ])
        .render();
        print_out(&if bench.redact { me.tilde(&doc) } else { doc });
    }
    log::finish();
    if held { 0 } else { 1 }
}
