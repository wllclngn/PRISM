//! The bench command: A bench file run under each arm of a field at each
//! width. One load of an arm runs every iteration of every cell, or, in a
//! bench that rotates, an iteration is a pass over the field, each arm loaded
//! once in it and the field's order turned by one each pass.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::ops::Range;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prism_arms::{FieldArm, program};
use prism_bench::{
    self as pb, ArmResult, Bench, Build, Calibrate, Cell, CellResult, Context, Counter, Draw, Holds, Info, Iteration, Load, Machine, Mapped, Meta,
    Order, Proc, Readings, Turn, Value, labels_on,
};
use prism_bench::rounds::Manifest;
use prism_bench::spec::NARROW;
use prism_capture::left::alive_now;
use prism_capture::{self as pc, Logged, Logger};
use prism_core::changes::Changes;
use prism_core::child::{self, Child, Ended, Output, Spawn};
use prism_core::guard::{self, Stage};
use prism_core::log;
use prism_core::paths;
use prism_core::tools;
use prism_core::user::{self, User};
use prism_host::{Cpus, Governors};
use prism_records::{Layout, Unreported};
use prism_sched::{LoadError, Loaded, SchedExt, Watch, unit};
use prism_work::Staged;

use crate::background;
use crate::beside::{self, BUSY_PCT, Edge, RANKED};
use crate::builds;
use crate::draw::{self, Draws, Placed, Reader};
use crate::json::Json;
use crate::left::{self, Stood};
use crate::maps;
use crate::rounds;
use crate::stream::{self, Stream};
use crate::{Ends, Opts, Stop, UNLOAD, VERSION, elevate, file_stdout, load_spec, print_out, setup, setup_error, take_box};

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

fn usage(msg: impl std::fmt::Display) -> Stop {
    let _ = writeln!(io::stderr(), "prism: {msg}");
    Stop(2)
}

/// Why a shell command a cell of the run runs cannot run: Its program, as
/// the shell reads it unexpanded, is one the invoking user's shell finds
/// nothing for, so every arm would read sh's 127, a test failing under every
/// build. What it holds otherwise is each warning for the log: A draw that
/// traces the command by its program's name traces none of it when that
/// program is the shell's own.
fn unfound(o: &Opts, cells: &[&Cell], field: &[FieldArm], me: &User) -> Result<Vec<String>, String> {
    let mut warnings = Vec::new();
    // An arm that records a running program runs none: What it names must
    // be running.
    if let Some(name) = &o.attach {
        return match comm_of(name).is_some_and(|comm| runs(&comm)) {
            true => Ok(warnings),
            false => Err(format!("--attach {name}: no process runs under a name that holds it")),
        };
    }
    let typed = [("cmd", &o.cmd), ("clean_cmd", &o.clean_cmd)].into_iter().filter_map(|(name, command)| {
        let flag = if o.command == "arm" { "arm".to_string() } else { format!("--{}", name.replace('_', "-")) };
        Some((name, flag, command.as_deref()?))
    });
    let builds = field.iter().filter_map(|a| Some(("cmd", format!("--arm {}", a.mode.as_deref()?), a.cmd.as_deref()?)));
    for (name, flag, command) in typed.chain(builds) {
        let runs = |c: &&&Cell| c.needs.as_deref() == Some(name) || c.phases.iter().any(|p| p.needs.as_deref() == Some(name));
        let ran: Vec<&&Cell> = cells.iter().filter(|c| runs(c)).collect();
        if ran.is_empty() {
            continue;
        }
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

/// Whether the run's arms are its --arm flags alone.
fn arms_alone(o: &Opts) -> bool {
    o.only.is_none() && o.schedulers.is_none() && !o.arms.is_empty()
}

/// Whether each --arm is a build of the program the cells run, under the
/// scheduler the box runs: Every cell of the run runs {cmd}, no --cmd gives
/// it and the arms are the whole field.
fn by_build(o: &Opts, bench: &Bench, cells: &[&Cell]) -> bool {
    arms_alone(o) && o.cmd.is_none() && bench.arm.is_none() && !cells.is_empty() && cells.iter().all(|c| c.needs.as_deref() == Some("cmd"))
}

/// What the cells run as {cmd} under each arm that is a build, by the arm.
pub(crate) fn run_by(field: &[FieldArm]) -> impl Iterator<Item = String> {
    field.iter().filter_map(|a| Some(format!("{}: {}", pb::label(&a.name, a.mode.as_deref()), a.cmd.as_ref()?)))
}

/// The file of an arm's program, where it has one: Its scheduler's, or the
/// one its command runs first, as the invoking user's shell finds it.
fn program_at(arm: &FieldArm, me: &User) -> Option<PathBuf> {
    if let Some(argv) = &arm.argv {
        return argv.first().map(PathBuf::from);
    }
    let first = crate::program_of(arm.cmd.as_ref()?).filter(|program| crate::plain(program))?;
    crate::shell_finds(&first, user::is_root().then_some(me)).filter(|found| found.contains('/')).map(PathBuf::from)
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

/// A width that lies across sockets: Its count, and how many sockets.
pub(crate) type Across = (usize, usize);

/// --cores' widths: Each one's count, and each one written SxN as it lies.
fn parse_cores(text: &str) -> Result<(Vec<usize>, Vec<Across>), String> {
    let form = || format!("--cores {text}: comma-separated widths, each a count or SxN, N CPUs of each of S sockets");
    let part = |word: &str| word.parse::<usize>().ok().filter(|&n| n > 0).ok_or_else(form);
    let mut widths: Vec<(usize, Option<usize>)> = Vec::new();
    for item in text.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (count, sockets) = match item.split_once('x') {
            Some((sockets, each)) => (part(sockets)?.checked_mul(part(each)?).ok_or_else(form)?, Some(part(sockets)?)),
            None => (item.parse::<usize>().map_err(|_| form())?, None),
        };
        match widths.iter().find(|(known, _)| *known == count) {
            Some((_, laid)) if *laid != sockets => return Err(format!("--cores {text}: {count} CPUs twice, laid two ways: A run holds one width of a count")),
            Some(_) => {}
            None => widths.push((count, sockets)),
        }
    }
    Ok((widths.iter().map(|(count, _)| *count).collect(), widths.iter().filter_map(|&(count, sockets)| sockets.map(|sockets| (count, sockets))).collect()))
}

/// How a width of `count` CPUs lies across `sockets` sockets, as a run says
/// it.
pub(crate) fn lay(count: usize, sockets: usize) -> String {
    match sockets {
        1 => "all of one socket".into(),
        _ => format!("{} of each of {sockets} sockets", count / sockets),
    }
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
    /// Each arm is the box as it stands: Nothing is loaded, and what the box
    /// runs stays up.
    standing: bool,
    /// Whether --cells named the cells, short of the whole bench.
    subset: bool,
    /// The box's CPUs, the widest the run goes.
    max: usize,
    /// The run's widths that lie across sockets, each count with how many.
    across: &'a [Across],
    /// The command line's variables alone, as the report's head names them.
    typed: &'a [(String, String)],
    /// The operator's labels on each .prom's _info.
    info: &'a [(String, String)],
    /// What the report's head says of the run's moment and its machine.
    head: &'a [(String, String)],
    /// The machine's Linux release, on each .prom's _info.
    kernel: &'a str,
    /// When the run began, which each .prom is stamped with.
    unix: u64,
    /// Where a pass in rounds keeps each round.
    rounds_dir: &'a Path,
}

impl Shared<'_> {
    /// What heads the run's report and each .prom of it, with `notes` and
    /// the widths `not_run` as they stand.
    fn meta<'m>(&'m self, notes: &'m [(String, String)], not_run: &'m [(usize, String)]) -> Meta<'m> {
        Meta { head: self.head, kernel: self.kernel, vars: self.typed, notes, info: self.info, not_run, ..meta(self.iterations, self.max, self.cells, self.subset) }
    }

    /// Where iteration `k`'s .prom is written.
    fn prom_at(&self, k: usize) -> PathBuf {
        self.layout.cache.join(format!("{}-{}.prom", self.run, k + 1))
    }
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
/// matches one: Any part of the name, the letters' case aside. A box whose
/// montauk lists none says nothing against it.
fn runs(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let alive = tools::on_path(tools::MONTAUK).and_then(|montauk| alive_now(montauk.as_os_str()).ok());
    alive.is_none_or(|alive| alive.iter().any(|p| p.name.to_ascii_lowercase().contains(&name)))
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
/// iterations, its rest taken before the recording starts, and what the
/// box's montauk reads of it. None when the width is too narrow for one.
fn draw(s: &Shared, cell: &Cell, ctx: &Context, at: &Path, title: &str, label: &str, up: &mut Up) -> Option<Draw> {
    let (Some(montauk), Some(t)) = (s.montauk, &cell.trace) else { return None };
    let placed = Placed::of(t, ctx.cpus, title)?;
    let mut d = Draw { load: placed.load.len(), drain: placed.drain, pinned: placed.pinned, dir: at.to_path_buf(), ..Draw::default() };
    if let Err(why) = pb::rest(cell, &mut up.asked(s.sx, label)) {
        d.failures.push(why);
        return Some(d);
    }
    // A program's processes are one entry, as a timed cell's are: montauk
    // ranks each process by itself.
    let ranked = pc::anomalies(montauk.as_os_str(), RANKED).and_then(|ranked| {
        let took: Vec<(String, f64)> = ranked.into_iter().filter(|a| a.comm != "prism" && Some(a.comm.as_str()) != up.comm()).map(|a| (a.comm, a.cpu_pct)).collect();
        pb::busiest(&took, BUSY_PCT, RANKED)
    });
    let others: Vec<(String, f64)> = ranked.unwrap_or_else(|e| {
        log::warn(format!("{title}: what runs beside the draw is unknown: {e}"));
        Vec::new()
    });
    let busy: Vec<String> = others.iter().map(|(comm, pct)| format!("{comm} {pct:.0}%")).collect();
    placed.open(title, &if busy.is_empty() { String::new() } else { format!(" (beside {})", busy.join(", ")) });
    let start_c = pb::thermal::cpu_max_c();
    // What runs beside PRISM before the recording and the draw's load start:
    // A thread among these is of neither, whatever the recording traces.
    let before = prism_core::threads_beside();
    let draws = Draws { montauk, sx: s.sx, governors: s.governors, probes: s.probes, maps: s.maps, bpf_lines: s.bpf_lines, me: Some(s.me), label };
    let mut recorded = match draws.record(cell, &placed, ctx, at, None, title, up) {
        Ok(recorded) => recorded,
        Err(why) => {
            d.not_recorded = Some(why);
            let _ = user::give_tree(at, Some(s.me));
            return Some(d);
        }
    };
    // A redacted draw keeps no name of what runs beside it, only its share:
    // The log, the user's own, named them.
    d.beside = if s.bench.redact { others.into_iter().map(|(_, pct)| (String::new(), pct)).collect() } else { others };
    d.thermal = [start_c, pb::thermal::cpu_max_c()];
    // What the maps held is summed up once the recording has stopped, so
    // that no process PRISM starts for it runs under montauk.
    d.mapped = maps::said(std::mem::take(&mut recorded.read), title);
    recorded.said_stop(title);
    let ejected = recorded.gone.as_deref().filter(|_| up.loads());
    Reader { bench: s.bench, montauk, me: s.me, label }.read(cell, t, recorded.run, &recorded.events, &before, ejected, title, &mut d);
    Some(d)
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

    /// Whether the arm is a scheduler the pass loaded.
    pub(crate) fn loads(&self) -> bool {
        self.loaded.is_some()
    }
}

/// The machine as its kernel shows it.
pub(crate) fn machine(cpus: &Cpus) -> Result<Machine, String> {
    let shape = cpus.shape().map_err(|e| format!("the online CPUs: {e}"))?;
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").map(|r| r.trim().to_string()).unwrap_or_default();
    Ok(Machine { release, cpus: shape.cpus, threads: shape.threads, level: shape.level, caches: shape.caches, nodes: shape.nodes })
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
        match pb::excerpt(&load.output, a.head, a.tail) {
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
                    let counted = pb::Counted::of(&c.series, each, &told).and_then(|counted| {
                        let named: Vec<String> = counted.rose.iter().map(|(name, rise)| format!("{name} {rise}")).collect();
                        log::info(format!("{title}: {}: {}", c.label.as_deref().unwrap_or(&c.series), if named.is_empty() { "none".to_string() } else { named.join(", ") }));
                        if s.bench.redact { counted.redacted() } else { Ok(counted) }
                    });
                    match counted {
                        Ok(counted) => iteration.counted.push(counted),
                        Err(e) => log::warn(format!("{title}: {}: {e}", c.series)),
                    }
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
    let own = p.arm.cmd.iter().map(|cmd| ("cmd".to_string(), cmd.clone()));
    let vars: Vec<(String, String)> = own.chain(s.vars.iter().cloned()).chain(scaled).collect();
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
            if let Some(why) = up.gone(s.sx) {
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
                let began = Instant::now();
                let drawn = draw(s, cell, &ctx, &at, &title, &label, up);
                let gone = up.gone(s.sx);
                let narrow = drawn.is_none();
                if let Some(mut d) = drawn {
                    d.took = Some(seconds_since(began, Duration::ZERO));
                    draw::close(&mut d, gone.as_deref(), &label, &title);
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
            let began = Instant::now();
            let rested = pb::rest(cell, &mut up.asked(s.sx, &label));
            let playing = audio.as_mut().is_some_and(Audio::playing);
            let counted = cell.counted(playing);
            let (logged, run, other_work, busy, read) = match rested {
                Ok(()) => {
                    let logged = record_counters(s, &counted, &dir, audio.as_ref().map(Audio::env).unwrap_or_default(), &title);
                    let reading = maps::start(&cell.mapped(s.maps), s.sx, &dir, Some(s.me), &title);
                    let edge = Edge::now();
                    let run = run_governed(s.governors, cell, &ctx, &dir, &mut up.asked(s.sx, &label));
                    let (other_work, busy) = edge.until_now(&title).map_or((None, Vec::new()), |took| (Some(took.share), took.busy));
                    (logged, run, other_work, busy, reading.map(|reading| reading.stop(&title)).unwrap_or_default())
                }
                Err(why) => (None, pb::Run { failures: vec![why], ..pb::Run::default() }, None, Vec::new(), Vec::new()),
            };
            // A redacted iteration keeps no name of what ran beside it, only
            // its share: The log, the user's own, names them.
            let beside = if s.bench.redact { busy.iter().map(|(_, pct)| (String::new(), *pct)).collect() } else { busy.clone() };
            let mut iteration = Iteration { failures: run.failures, series: run.series, statuses: run.statuses, outputs: run.outputs, other_work, beside, ..Iteration::default() };
            if let Some(logged) = logged {
                read_counters(s, logged, &counted, &dir, &mut iteration, &title);
            }
            // Summed up once the counters' montauk has stopped, as a draw's
            // are once its recording has.
            iteration.mapped = maps::said(read, &title);
            let gone = up.gone(s.sx);
            let beside = other_work.map(|share| format!(" OTHER_WORK={share:.1}%{}", beside::named(&busy))).unwrap_or_default();
            read_timed(s.bench, cell, &mut iteration, gone.as_deref(), &label, &title, &beside);
            iteration.took = Some(seconds_since(began, Duration::ZERO));
            cr.iterations.push(iteration);
            if let Some(why) = gone {
                log::error(format!("EJECTED: {label} {why}"));
                result.ejected = Some(why);
                return;
            }
        }
    }
}

/// The seconds since `began`, to the millisecond, past the `before` it took
/// elsewhere.
pub(crate) fn seconds_since(began: Instant, before: Duration) -> f64 {
    (before + began.elapsed()).as_millis() as f64 / 1e3
}

/// A timed run's readings taken into `iteration`: An arm that stopped
/// holding by its end, for `gone`, among its failures, and each of them
/// said. What it read is said whether or not it held, a cell with no column
/// of its own says it held, and `beside` follows either: What else ran
/// beside it.
pub(crate) fn read_timed(bench: &Bench, cell: &Cell, iteration: &mut Iteration, gone: Option<&str>, label: &str, title: &str, beside: &str) {
    if let Some(why) = gone {
        iteration.gone = true;
        draw::left(&mut iteration.failures, label, why);
    }
    if iteration.failures.is_empty() {
        match pb::take_readings(cell, &iteration.series, &bench.hist_edges) {
            Ok(taken) => {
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

/// Each cell an arm ran, its runs under `root`, pooled over its iterations
/// that held.
pub(crate) fn pool_cells(bench: &Bench, root: &Path, me: &User, result: &mut ArmResult) {
    let (label, n) = (result.label(), result.cores);
    for cr in result.cells.iter_mut().filter(|c| c.skipped.is_none() && !c.draw_only) {
        let Some(cell) = bench.cell(&cr.cell) else { continue };
        cr.mapped = pb::pool_mapped(&cr.iterations);
        match pb::pool_counted(&cr.iterations) {
            Ok(counted) => cr.counted = counted,
            Err(e) => log::warn(format!("{} [{label}] {n}C, pooled: its counters read by a label: {e}", cell.title)),
        }
        match pb::most_disturbed(&cr.iterations) {
            Ok(disturbed) => cr.disturbed = disturbed,
            Err(e) => log::warn(format!("{} [{label}] {n}C, pooled: its other work: {e}", cell.title)),
        }
        match pb::pool(cell, &cr.iterations, &bench.hist_edges, &root.join(&cell.name), Some(me)) {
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
        ("beside", beside::json(&d.beside)),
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
        ("took_s", num(d.took)),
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
                            ("beside", beside::json(&i.beside)),
                            ("counted", Json::Arr(i.counted.iter().map(counted_json).collect())),
                            ("served", served_json(&i.served)),
                            ("mapped", mapped_json(&i.mapped)),
                            ("took_s", i.took.map_or(Json::Null, Json::Num)),
                            ("failures", Json::Arr(i.failures.iter().map(Json::str).collect())),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// The build the program at `path` is, as it reads now: None, said, for one
/// that does not read, and for one that reads otherwise than `taken`, the
/// digest an image took of it. Its tree is the one PRISM made that the
/// program stands in, where that tree vouches for it, or the one PRISM saw
/// it built from.
fn read_at(path: &Path, taken: Option<&str>, me: &User) -> Option<Build> {
    let (binary, tree) = match prism_arms::old::build_of(path, &builds::place(me), me) {
        Ok(read) => read,
        Err(e) => {
            log::warn(format!("{}: its rows name no build: {e}", path.display()));
            return None;
        }
    };
    if taken.is_some_and(|taken| taken != binary) {
        log::warn(format!("{}: its rows name no build: It reads otherwise now than as its image took it", path.display()));
        return None;
    }
    let tree = tree.unwrap_or_else(|why| {
        log::warn(format!("{}: its rows name no tree: {why}", path.display()));
        None
    });
    Some(Build { binary, tree: tree.map(builds::tree), ..Build::default() })
}

/// The build of the scheduler at `path`, as `read_at` reads it, and its
/// version, what it answers when asked, once and here: One that gives no
/// answer has none, said.
pub(crate) fn build_at(path: &Path, taken: Option<&str>, me: &User) -> Option<Build> {
    let build = read_at(path, taken, me)?;
    let version = prism_arms::version_of(path, me, prism_arms::VERSION_BOUND).map_err(|why| log::warn(format!("{}: its rows name no version: {why}", path.display()))).ok();
    Some(Build { version, ..build })
}

/// What heads a run's report and each .prom of it: PRISM's version and how
/// like two captures must read, with nothing yet of what the run says of
/// itself.
pub(crate) fn meta<'a>(iterations: usize, max_cpus: usize, cells: &'a [&'a Cell], subset: bool) -> Meta<'a> {
    Meta {
        version: VERSION,
        head: &[],
        kernel: "",
        iterations,
        max_cpus,
        cells,
        subset,
        vars: &[],
        notes: &[],
        info: &[],
        rows: &[],
        not_run: &[],
        like: &pc::like_completeness,
        like_within: pc::LIKE_COMPLETENESS,
    }
}

/// Whether `arm`'s program reads now as `build` says it read: The same
/// digest, of the same tree.
fn still(arm: &FieldArm, build: &Build, me: &User) -> bool {
    let now = program_at(arm, me).and_then(|path| prism_arms::old::build_of(&path, &builds::place(me), me).ok());
    now.is_some_and(|(binary, tree)| binary == build.binary && tree.ok().flatten().map(|made| made.tree) == build.tree.as_ref().map(|t| t.digest.clone()))
}

pub(crate) fn build_json(b: &Build) -> Json {
    let tree = b.tree.as_ref().map_or(Json::Null, |t| Json::obj([("digest", Json::str(&t.digest)), ("commit", Json::str(&t.commit)), ("dirty", Json::Bool(t.dirty))]));
    let info = Json::obj(b.info.iter().map(|(name, value)| (name.as_str(), Json::str(value))));
    Json::obj([("binary", Json::str(&b.binary)), ("version", Json::opt_str(b.version.as_deref())), ("tree", tree), ("info", info)])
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
    tools::montauk("The recorded draws need it, so install it or run with --no-trace").map(Some)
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
        Some(_) => Some(tools::montauk("--rounds reads its rounds with it, so install it")?),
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
    match tools::montauk("The cells' counters need it, so install it") {
        Ok(path) => Ok(Some(path)),
        Err(why) if counters.iter().any(|c| !c.stream) => Err(why),
        Err(_) => Ok(None),
    }
}

/// The box's CPUs, online or not.
pub fn present(cpus: &Cpus) -> Result<Vec<u32>, String> {
    fs::read_to_string(cpus.root().join("present")).map(|text| prism_host::parse_list(&text)).map_err(|e| format!("the present CPUs: {e}"))
}

/// The widths a run of `bench` takes on a box of `max` CPUs, or why it takes
/// none: `max` alone where each arm is the box as it stands. A width --cores
/// names that the box cannot be is said.
pub fn widths_on(bench: &Bench, cores: Option<&[usize]>, standing: bool, max: usize) -> Result<Vec<usize>, String> {
    if standing {
        return Ok(vec![max]);
    }
    let widths = bench.widths(cores, max, &prism_host::core_counts(max));
    if widths.is_empty() {
        return Err(format!("no width of {} fits this box's {max} CPUs", bench.name));
    }
    let left_out: Vec<String> = cores.unwrap_or_default().iter().filter(|count| !widths.contains(count)).map(usize::to_string).collect();
    if bench.at_max() && cores.is_some() {
        log::info(format!("--cores: {} runs at the box's {max} CPUs alone", bench.name));
    } else if !left_out.is_empty() {
        log::warn(format!("--cores: {} left out: A width is from 2 to the box's {max} CPUs", left_out.join(", ")));
    }
    Ok(widths)
}

/// The widths of `widths` that --cores lays across sockets: None for a bench
/// of the box's width, which takes no --cores.
pub fn across_of(bench: &Bench, widths: &[usize], across: &[Across]) -> Vec<Across> {
    across.iter().copied().filter(|(count, _)| !bench.at_max() && widths.contains(count)).collect()
}

/// Why a width --cores lays across sockets cannot be laid on this box, which
/// lacks its sockets or their CPUs.
fn unlaid(cpus: &Cpus, bench: &Bench, across: &[Across]) -> Option<String> {
    let lacks = |&(count, sockets): &Across| cpus.across(sockets, count / sockets).err().map(|e| format!("--cores {sockets}x{}: {e}", count / sockets));
    across.iter().filter(|_| !bench.at_max()).find_map(lacks)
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
fn wrote(path: &Path, text: &str, me: &User) -> io::Result<()> {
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

/// The bench a run names, each --background load in every cell of it: A
/// usage error for a line that names none, or whose options ask for the
/// recorded draws and take them away.
fn bench_asked(o: &Opts, standing: bool) -> Result<Bench, Stop> {
    let bench = match (standing, o.target.as_deref()) {
        (true, _) => pb::parse(ARM).map_err(|e| format!("PRISM's arm bench: {e}")),
        (false, Some(target)) => load_bench(target),
        (false, None) => return Err(usage(format!("bench takes a bench: {} or a bench file's path", carried()))),
    };
    if o.bpf_lines && o.no_trace {
        return Err(usage("--bpf-lines samples the recorded draws, which --no-trace takes away"));
    }
    if !o.probes.is_empty() && o.no_trace {
        return Err(usage("--probes arms the recorded draws, which --no-trace takes away"));
    }
    let mut bench = bench.map_err(usage)?;
    for load in &o.background {
        let words = background::words(load).map_err(usage)?;
        bench.cells.iter_mut().for_each(|cell| cell.background.push(Proc::worker(words.clone())));
    }
    Ok(bench)
}

/// The cells of `bench` the run takes and whether they are other than its
/// own: A usage error where the line's options leave none of them a run.
fn cells_asked<'a>(o: &Opts, bench: &'a Bench) -> Result<(Vec<&'a Cell>, bool), Stop> {
    let (cells, subset) = select(bench, o.cells.as_deref()).map_err(usage)?;
    if cells.is_empty() && o.rounds.is_some() {
        return Err(usage(format!("--rounds reads each round's timed iterations, and {} runs no cell", bench.name)));
    }
    let given = given_vars(o);
    let lacks = |c: &&Cell| c.needs.as_deref().is_some_and(|v| given.iter().any(|(k, val)| *k == v && val.is_none()));
    if !cells.is_empty() && cells.iter().all(lacks) && !by_build(o, bench, &cells) {
        let mut flags: Vec<String> = cells.iter().filter_map(|c| c.needs.as_deref()).map(|v| format!("--{}", v.replace('_', "-"))).collect();
        flags.dedup();
        return Err(usage(format!("every cell of the run runs only with {}, and none is given", flags.join(" or "))));
    }
    if !cells.is_empty() && cells.iter().all(|c| c.draw_only) {
        if o.no_trace {
            return Err(usage("every cell of the run runs as its recorded draw alone, which --no-trace takes away"));
        }
        if o.rounds.is_some() {
            return Err(usage("--rounds reads each round's timed iterations, and every cell of the run runs as its recorded draw alone"));
        }
    }
    Ok((cells, subset))
}

/// A run's field, and what it leaves to say.
struct Fielded {
    arms: Vec<FieldArm>,
    /// Each scheduler asked for that PATH does not hold.
    missing: Vec<String>,
    /// EEVDF stood in the field of a bench that grades each load.
    unloaded: bool,
    /// What the run's shell commands leave to warn of.
    warnings: Vec<String>,
}

impl Fielded {
    /// What the field and the run's commands leave to say, in a run's log
    /// and beside a plan.
    fn notes(&self, bench: &Bench) {
        for name in &self.missing {
            log::warn(format!("{name} is not on PATH; skipping it"));
        }
        for warning in &self.warnings {
            log::warn(warning);
        }
        if self.unloaded {
            log::info(format!("EEVDF is no arm of {}: it loads nothing to hold and stop", bench.name));
        }
    }
}

/// What the command line calls `arm`.
fn called(arm: &FieldArm) -> &str {
    arm.mode.as_deref().unwrap_or(&arm.name)
}

/// Why a label of `info` stands nowhere: Its arm is none of `arms`, or one
/// that runs no program, whose sample it would stand on.
fn unplaced(info: &[Info], arms: &[FieldArm]) -> Option<String> {
    let run: Vec<&str> = arms.iter().filter(|arm| arm.argv.is_some() || arm.cmd.is_some()).map(called).collect();
    let (arm, key) = info.iter().filter_map(|label| Some((label.arm.as_deref()?, &label.key))).find(|(arm, _)| !run.contains(arm))?;
    let run = if run.is_empty() { String::new() } else { format!(" ({})", run.join(", ")) };
    Some(format!("--info {arm}:{key}: {arm} is no arm of this run with a program of its own{run}"))
}

/// The field the line asks for, held to what the bench and the run's
/// commands take: What a load or a cell would be refused for in the middle
/// of the run is refused here, ahead of it.
fn field_asked(o: &Opts, bench: &Bench, cells: &[&Cell], sx: &SchedExt, me: &User) -> Result<Fielded, Stop> {
    let found = if o.command == "arm" {
        Ok((vec![FieldArm { name: sx.arm(), mode: None, argv: None, cmd: None }], Vec::new()))
    } else if by_build(o, bench, cells) {
        prism_arms::field_of_builds(&o.arms, &sx.arm()).map(|arms| (arms, Vec::new()))
    } else {
        prism_arms::field(o.only.as_deref(), o.schedulers.as_deref(), &o.arms, &me.home)
    };
    let (mut arms, missing) = found.map_err(usage)?;
    // A bench's [arm] makes, holds and stops each load, and EEVDF loads nothing.
    let unloaded = bench.arm.is_some() && arms.iter().any(|a| a.argv.is_none());
    if bench.arm.is_some() {
        arms.retain(|a| a.argv.is_some());
        if arms.is_empty() {
            return Err(usage(format!("{} grades each load of a scheduler, and the field holds none: EEVDF loads nothing", bench.name)));
        }
    }
    let refused = |a: &FieldArm| Some(format!("{}: {}", pb::label(&a.name, a.mode.as_deref()), prism_sched::program_refusal(a.argv.as_ref()?, Some(me))?));
    if let Some(why) = arms.iter().find_map(refused) {
        return Err(usage(why));
    }
    if let Some(words) = bench.arm.as_ref().and_then(|a| a.under.as_ref())
        && !words[0].contains('/')
        && tools::on_path(&words[0]).is_none()
    {
        return Err(usage(format!("{}'s loads run under {}, and no {} is on PATH: install it", bench.name, words[0], words[0])));
    }
    let warnings = unfound(o, cells, &arms, me).map_err(usage)?;
    if let Some(why) = unplaced(&o.info, &arms) {
        return Err(usage(why));
    }
    if let Some(why) = o.rounds.and_then(|rounds| prism_arms::rounds_refusal(rounds, o.iterations.is_some(), arms_alone(o), arms.len())) {
        return Err(usage(why));
    }
    Ok(Fielded { arms, missing, unloaded, warnings })
}

/// A run as its command line asks for it, settled before the box is taken.
struct Planned<'a> {
    o: &'a Opts,
    bench: &'a Bench,
    cells: &'a [&'a Cell],
    subset: bool,
    cores: Option<Vec<usize>>,
    /// The widths --cores lays across sockets, each count with how many.
    across: Vec<Across>,
    /// The command line's variables.
    vars: Vec<(String, String)>,
    iterations: usize,
    order: Order,
    settle: Duration,
    /// Each of the run's arms is the box as it stands.
    standing: bool,
}

impl Planned<'_> {
    /// The run as its log opens with it: The `field` by `names`, the `widths`
    /// and what records its draws.
    fn opens(&self, field: &[FieldArm], names: &[String], widths: &[usize], montauk: Option<&Path>) {
        log::info(format!("Schedulers: {}", names.join(", ")));
        log::info(format!("Core counts: {widths:?}"));
        match self.cells.len() {
            0 => log::info("Cells: none, each load held alone"),
            _ => log::info(format!("Cells: {}", self.cells.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
        }
        log::info(format!("Iterations: {}", self.iterations));
        if self.order == Order::Rotate {
            log::info("Order: an iteration a pass over the field, its order turned by one each pass");
        }
        if self.o.rounds.is_some() {
            log::info("Rounds: each iteration a round, read against itself beside the pooled comparison");
        }
        match montauk {
            Some(path) => {
                let drawn: Vec<&str> = self.cells.iter().filter(|c| c.trace.is_some()).map(|c| c.name.as_str()).collect();
                log::info(format!("Recorded draws: {} ({})", drawn.join(", "), path.display()));
            }
            None if self.o.no_trace => log::info("Recorded draws: none, --no-trace"),
            None => {}
        }
        for (k, v) in &self.vars {
            log::info(format!("{k}: {v}"));
        }
        for cmd in run_by(field) {
            log::info(format!("cmd: {cmd}"));
        }
    }
}

/// What a run's widths leave as they are taken.
#[derive(Default)]
struct Took {
    results: Vec<ArmResult>,
    /// The widths the box could not be set to, each with why.
    not_run: Vec<(usize, String)>,
    /// Each arm that did not come up, by its place in the field, and the
    /// width it failed at: It runs at no width after.
    out: Vec<(usize, usize)>,
    audio: Option<Audio>,
    /// Each primed cell that has had its unread run.
    primed: Vec<String>,
    /// The rounds of a pass in rounds, each kept as it ends.
    manifest: Option<Manifest>,
}

/// The round `it` kept as it ends, at this width beside the widths before
/// it: Its .prom and the manifest that names it, should the pass be
/// stopped.
fn keep_round(s: &Shared, took: &mut Took, here: &mut Vec<ArmResult>, it: usize, turned: &[usize]) {
    let Some(manifest) = took.manifest.as_mut() else { return };
    let before = took.results.len();
    took.results.append(here);
    let prom = pb::prom(s.bench, &s.meta(&[], &took.not_run), &took.results, it, s.unix);
    *here = took.results.split_off(before);
    let at = s.prom_at(it);
    manifest.took(it, turned, here, &at);
    let kept = wrote(&at, &prom, s.me).map_err(|e| format!("{}: {e}", at.display())).and_then(|()| rounds::keep_manifest(s.rounds_dir, manifest, s.me));
    if let Err(e) = kept {
        log::warn(format!("round {} is not kept should the pass be stopped: {e}", it + 1));
    }
}

/// The field's passes at the width `n`, on the CPUs `online`: Each arm's
/// results, pooled, joined to the run's. An arm that does not come up is
/// out of the widths after.
fn at_width(s: &Shared, field: &[FieldArm], builds: &[Option<Build>], n: usize, online: &[u32], took: &mut Took) {
    let mut here: Vec<ArmResult> = field
        .iter()
        .zip(builds)
        .map(|(arm, build)| ArmResult { scheduler: arm.name.clone(), mode: arm.mode.clone(), cores: n, build: build.clone(), ..ArmResult::default() })
        .collect();
    for (i, r) in here.iter_mut().enumerate() {
        if let Some(&(_, at)) = took.out.iter().find(|(j, _)| *j == i) {
            r.not_up_at = Some(at);
            log::info(format!("{}: {}", r.label(), r.out_of_run().unwrap_or_default()));
        }
    }
    match s.order {
        Order::Arm => {
            for (arm, r) in field.iter().zip(here.iter_mut()).filter(|(_, r)| r.ran()) {
                pass(s, &Pass { arm, n, online, its: 0..s.iterations }, &mut took.audio, &mut took.primed, r);
            }
        }
        Order::Rotate => {
            for it in 0..s.iterations {
                let turned = prism_arms::rotation(field.len(), it);
                for &i in &turned {
                    if here[i].ran() && here[i].ejected.is_none() {
                        pass(s, &Pass { arm: &field[i], n, online, its: it..it + 1 }, &mut took.audio, &mut took.primed, &mut here[i]);
                    }
                }
                keep_round(s, took, &mut here, it, &turned);
            }
        }
    }
    for (i, (arm, r)) in field.iter().zip(here.iter_mut()).enumerate() {
        pool_cells(s.bench, &root(s, arm, n, r), s.me, r);
        if r.not_up.is_some() {
            log::error(format!("{} did not come up at {n} cores: out of the rest of the run", r.label()));
            took.out.push((i, n));
        }
    }
    took.results.extend(here);
}

/// Every width of the run in turn: The box set to it, the field's passes at
/// it, and the box back as it was. A width the box cannot be set to is not
/// run, and none is once no arm is left to come up.
fn widths_taken(s: &Shared, field: &[FieldArm], builds: &[Option<Build>], cpus: &Cpus, widths: &[usize], took: &mut Took) {
    for &n in widths {
        if took.out.len() == field.len() {
            log::error(format!("no arm came up: the run stops before {n} cores"));
            break;
        }
        log::blank();
        log::info(format!("[{n} CORES]"));
        let sockets = s.across.iter().find(|(count, _)| *count == n).map(|&(_, sockets)| sockets);
        let width = if n < s.max {
            let taken = match sockets {
                Some(sockets) => cpus.width_across(sockets, n / sockets),
                None => cpus.width(n),
            };
            match taken {
                Ok(width) => Some(width),
                Err(_) if guard::exiting() => guard::halt(),
                Err(e) => {
                    let why = format!("CPU hotplug for {n} cores failed: {e}");
                    log::error(format!("not run at {n} cores: {why}"));
                    took.not_run.push((n, why));
                    continue;
                }
            }
        } else {
            None
        };
        let online = cpus.online().unwrap_or_default();
        match sockets {
            Some(sockets) => {
                let listed = fs::read_to_string(cpus.root().join("online")).unwrap_or_default();
                log::info(format!("Online: {} CPUs, {} ({})", online.len(), lay(n, sockets), listed.trim()));
            }
            None => log::info(format!("Online: {} CPUs", online.len())),
        }
        if !s.bench.scaled.is_empty() {
            let numbers: Vec<String> = s.bench.scaled.iter().map(|k| format!("{}={}", k.name, k.value(online.len()))).collect();
            log::info(format!("Scaled: {}", numbers.join(", ")));
        }
        at_width(s, field, builds, n, &online, took);
        if let Some(width) = width {
            width.restore();
        }
    }
}

/// What a report's head says of a run of the box's own, and its kernel's
/// release: When the run `began`, with how far that stood from UTC, the
/// machine as its kernel shows it with every CPU the run takes online, and
/// the CPU's model where the kernel names one.
fn box_head(began: SystemTime, cpus: &Cpus) -> Result<(Vec<(String, String)>, String), String> {
    let machine = machine(cpus)?;
    let mut head = vec![("DATE".to_string(), log::date_zone(began)), ("MACHINE".to_string(), machine.said())];
    if let Some(model) = fs::read_to_string("/proc/cpuinfo").ok().as_deref().and_then(prism_host::cpu_model) {
        head.push(("CPU".to_string(), model));
    }
    Ok((head, machine.release))
}

/// What the bench's calibration gives as the run opens, said: Nothing for a
/// bench with none.
fn opening(bench: &Bench, staged: &Staged) -> Result<Vec<(String, String)>, String> {
    let Some(c) = &bench.calibrate else { return Ok(Vec::new()) };
    let values = calibrate(c, staged)?;
    let said: Vec<String> = values.iter().map(|(k, v)| format!("{k}={v}")).collect();
    log::info(format!("Calibration on EEVDF: {}", said.join(", ")));
    Ok(values)
}

/// A build is the run's whole: A program that reads otherwise at the end
/// than it did at the start ran as more than one, and its rows name none.
fn unbuild(field: &[FieldArm], builds: &[Option<Build>], me: &User, results: &mut [ArmResult]) {
    for (i, (arm, build)) in field.iter().zip(builds).enumerate() {
        if build.as_ref().is_some_and(|build| !still(arm, build, me)) {
            log::warn(format!("{}: its program changed during the run, so its rows name no build", pb::label(&arm.name, arm.mode.as_deref())));
            results.iter_mut().skip(i).step_by(field.len()).for_each(|r| r.build = None);
        }
    }
}

/// What the run says of itself in its report's head: What the cells run
/// under each arm that is a build, each width it laid across sockets, its
/// calibration, its stream and each load that ran behind its cells.
fn notes(o: &Opts, field: &[FieldArm], across: &[Across], calibrated: &[Calibrated], closed: Option<&Result<Vec<(String, String)>, String>>, audio: Option<&Audio>) -> Vec<(String, String)> {
    let mut notes: Vec<(String, String)> = run_by(field).map(|cmd| ("CMD".into(), cmd)).collect();
    notes.extend(across.iter().map(|&(count, sockets)| ("WIDTH".into(), format!("{count} cores, {}", lay(count, sockets)))));
    if !calibrated.is_empty() {
        let mut said = calibrated.iter().map(Calibrated::said).collect::<Vec<_>>().join("; ");
        if let Some(Err(e)) = closed {
            said.push_str(&format!("; the closing run failed: {e}"));
        }
        notes.push(("CALIBRATION".into(), said));
    }
    if let Some(a) = audio {
        notes.push(("STREAM".into(), a.note.clone()));
    }
    notes.extend(o.background.iter().map(|load| ("BACKGROUND".into(), load.clone())));
    notes
}

/// What the calibration gave at the run's start, `opened`, and at its end,
/// `closed`: A drift past the bench's bound is said.
fn calibrated(bench: &Bench, opened: &[(String, String)], closed: Option<&Result<Vec<(String, String)>, String>>) -> Vec<Calibrated> {
    let calibrated: Vec<Calibrated> = opened
        .iter()
        .map(|(key, start)| Calibrated {
            key: key.clone(),
            start: start.clone(),
            end: closed.and_then(|c| c.as_ref().ok()).and_then(|vs| vs.iter().find(|(k, _)| k == key)).map(|(_, v)| v.clone()),
        })
        .collect();
    if let Some(Err(e)) = closed {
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
    calibrated
}

/// A run's files: Its report at `stem`.log and a .prom an iteration beside
/// it, each the user's.
pub(crate) struct Files<'a> {
    pub(crate) bench: &'a Bench,
    pub(crate) meta: &'a Meta<'a>,
    pub(crate) arms: &'a [ArmResult],
    pub(crate) stem: PathBuf,
    pub(crate) me: &'a User,
}

impl Files<'_> {
    /// The run's report, shown and written: Where, and whether it was.
    pub(crate) fn report(&self) -> (PathBuf, bool) {
        // A redacted report is the file a user sends, so it names no
        // account: Each path under their home is written from ~.
        let report = pb::text(self.bench, self.meta, self.arms);
        let report = if self.bench.redact { self.me.tilde(&report) } else { report };
        log::report(&report);
        let path = PathBuf::from(format!("{}.log", self.stem.display()));
        let written = wrote(&path, &report, self.me).map_err(|e| log::error(format!("{}: {e}", path.display()))).is_ok();
        log::info(format!("REPORT: {}", path.display()));
        (path, written)
    }

    /// Iteration `k`'s .prom, stamped `unix`: Where, once it is written.
    pub(crate) fn prom(&self, k: usize, unix: u64) -> Option<PathBuf> {
        let path = PathBuf::from(format!("{}-{}.prom", self.stem.display(), k + 1));
        match wrote(&path, &pb::prom(self.bench, self.meta, self.arms, k, unix), self.me) {
            Ok(()) => {
                log::info(format!("METRICS: {}", path.display()));
                Some(path)
            }
            Err(e) => {
                log::error(format!("{}: {e}", path.display()));
                None
            }
        }
    }
}

/// Each iteration's .prom written, and a pass in rounds read over them by
/// `analyst`: The files, and whether that read held where there was one.
fn metrics_written(s: &Shared, files: &Files, arms: usize, manifest: Option<Manifest>, analyst: Option<&Path>) -> (Vec<PathBuf>, Option<bool>) {
    let mut proms = Vec::new();
    let mut whole = manifest.map(|m| Manifest { rounds: Vec::new(), ..m });
    for k in 0..s.iterations {
        let Some(path) = files.prom(k, s.unix) else { continue };
        if let Some(m) = whole.as_mut() {
            m.took(k, &prism_arms::rotation(arms, k), &files.arms[..arms.min(files.arms.len())], &path);
        }
        proms.push(path);
    }
    let read = |montauk: &Path, m: &Manifest| rounds::keep_manifest(s.rounds_dir, m, s.me).and_then(|()| rounds::read(s.rounds_dir, m, montauk, s.me));
    let rounds_read = analyst.zip(whole.as_ref()).map(|(montauk, m)| match read(montauk, m) {
        Ok(text) => {
            log::report(&text);
            log::info(format!("ROUNDS: {}", s.rounds_dir.display()));
            true
        }
        Err(e) => {
            log::error(format!("the rounds' read: {e}"));
            false
        }
    });
    (proms, rounds_read)
}

/// Whether the run held: Every arm at every width, and the rounds' read
/// where there was one. An arm that `records` answers for its command too,
/// recorded or not: One that did not exit 0 fails the arm, said.
fn held(took: &Took, rounds_read: Option<bool>, records: bool) -> bool {
    let held = !took.results.is_empty() && took.results.iter().all(ArmResult::held) && took.not_run.is_empty() && rounds_read != Some(false);
    let failed = took.results.iter().flat_map(|r| &r.cells).flat_map(|c| &c.draws).flat_map(|d| d.statuses.values().flatten()).find(|&&status| status != 0);
    match failed.filter(|_| records) {
        Some(&status) => {
            let ended = if status < 0 { format!("ended by signal {}", -status) } else { format!("exited {status}") };
            log::info(format!("COMMAND: {ended}"));
            false
        }
        None => held,
    }
}

/// What a run wrote, as --json names it.
struct Written<'a> {
    stamp: &'a str,
    widths: &'a [usize],
    report: &'a Path,
    proms: &'a [PathBuf],
    rounds_read: Option<bool>,
    calibrated: &'a [Calibrated],
    held: bool,
}

/// The widths laid across sockets, as a document names them.
pub(crate) fn across_json(across: &[Across]) -> Json {
    Json::Arr(across.iter().map(|&(count, sockets)| Json::obj([("cores", Json::Int(count as i64)), ("sockets", Json::Int(sockets as i64))])).collect())
}

/// The run as --json prints it.
fn doc(s: &Shared, o: &Opts, took: &Took, w: &Written) -> String {
    let value = |v: &str| v.parse::<f64>().map_or_else(|_| Json::str(v), Json::Num);
    let calibration = match s.bench.calibrate {
        Some(_) => Json::obj(w.calibrated.iter().map(|c| {
            let read = [
                ("start", value(&c.start)),
                ("end", c.end.as_deref().map_or(Json::Null, value)),
                ("drift", c.drift().map_or(Json::Null, Json::Num)),
            ];
            (c.key.as_str(), Json::obj(read))
        })),
        None => Json::Null,
    };
    let played = took.audio.as_ref().map_or(Json::Null, |a| {
        Json::obj([("node", Json::str(&a.spec.node)), ("driver", Json::opt_str(a.driver.clone())), ("note", Json::str(&a.note))])
    });
    Json::obj([
        ("bench", Json::str(&s.bench.name)),
        ("stamp", Json::str(w.stamp)),
        ("iterations", Json::Int(s.iterations as i64)),
        ("max_cpus", Json::Int(s.max as i64)),
        ("widths", Json::Arr(w.widths.iter().map(|&n| Json::Int(n as i64)).collect())),
        ("across", across_json(s.across)),
        (
            "not_run",
            Json::Arr(took.not_run.iter().map(|(n, why)| Json::obj([("cores", Json::Int(*n as i64)), ("why", Json::str(why))])).collect()),
        ),
        ("cells", Json::Arr(s.cells.iter().map(|c| Json::str(&c.name)).collect())),
        ("background", Json::Arr(o.background.iter().map(Json::str).collect())),
        ("held", Json::Bool(w.held)),
        ("report", Json::str(w.report.to_string_lossy())),
        ("proms", Json::Arr(w.proms.iter().map(|p| Json::str(p.to_string_lossy())).collect())),
        ("rounds", Json::opt_str(w.rounds_read.filter(|&read| read).map(|_| s.rounds_dir.to_string_lossy()))),
        ("calibration", calibration),
        ("stream", played),
        ("arms", Json::Arr(took.results.iter().map(arm_json).collect())),
    ])
    .render()
}

/// The run itself, once nothing is left to refuse it: The box taken, each
/// width's passes, and what they leave written.
fn ran(p: &Planned, fielded: &Fielded, found: Option<Montauks>, sx: &SchedExt) -> Ends {
    let (o, bench, cells, field) = (p.o, p.bench, p.cells, fielded.arms.as_slice());
    let command = if o.command == "arm" { "arm".to_string() } else { format!("bench {}", bench.name) };
    crate::intro(&command, None);
    if let Some(credit) = &bench.credit {
        log::info(credit);
    }
    let (me, layout) = setup(&o.command, o)?;
    fielded.notes(bench);
    let _lock = take_box(&me)?;
    let mut for_the_run = None;
    let Montauks { analyst, montauk, metrics } = match found {
        Some(found) => found,
        None => {
            for_the_run = crate::montauk::ensure(&me)?;
            montauks(o, bench, cells).map_err(setup_error)?
        }
    };
    let began = SystemTime::now();
    let stamp = log::stamp_at(began);
    let suffix: String = if p.subset { cells.iter().map(|c| format!("-{}", c.name)).collect() } else { String::new() };
    let run_name = format!("prism-{}{suffix}-{stamp}", bench.name);
    // A pass in rounds keeps each round as it ends, and one that is stopped
    // is read over those it has: The oldest of what the exit owes, so the
    // read comes once the box is back as it was.
    let rounds_dir = layout.cache.join(format!("{run_name}-rounds"));
    let owed = o.rounds.map(|_| read_if_stopped(&rounds_dir, &me)).transpose().map_err(setup_error)?;
    // The box as it stands keeps the unit that runs its scheduler.
    let restart = match p.standing {
        true => None,
        false => unit::set_aside(sx, unit::For::Bench).map_err(setup_error)?,
    };
    // /run is root's, as this run is, and boot clears it.
    let stage = paths::workloads();
    let staged = Staged::stage(&stage).map_err(|e| setup_error(format!("the workloads did not stage in {}: {e}", stage.display())))?;
    let cpus = Cpus::system();
    // The box as it stands keeps a CPU that is offline as it is.
    let max = match p.standing {
        true => cpus.online().map(|online| online.len()).map_err(|e| format!("the online CPUs: {e}")),
        false => online_all(&cpus),
    };
    let max = max.map_err(setup_error)?;
    let widths = widths_on(bench, p.cores.as_deref(), p.standing, max).map_err(setup_error)?;
    let across = across_of(bench, &widths, &p.across);
    let (head, kernel) = box_head(began, &cpus).map_err(setup_error)?;
    let names: Vec<String> = field.iter().map(|a| pb::label(&a.name, a.mode.as_deref())).collect();
    p.opens(field, &names, &widths, montauk.as_deref());
    let opened = opening(bench, &staged).map_err(|e| setup_error(format!("the calibration: {e}")))?;
    let given: Vec<(String, String)> = p.vars.iter().cloned().chain(opened.iter().cloned()).collect();
    let audio = bench.stream.as_ref().map(|st| {
        Audio::start(stream::Spec {
            node: st.node.clone(),
            montauk: metrics.clone(),
            user: me.clone(),
            log: layout.tmp.join(format!("{run_name}-stream.log")),
        })
    });
    let (governors, unreported) = (Governors::system(), Unreported::default());
    let info = labels_on(&o.info, None);
    let shared = Shared {
        bench,
        cells,
        iterations: p.iterations,
        order: p.order,
        settle: p.settle,
        run: &run_name,
        me: &me,
        layout: &layout,
        staged: &staged,
        vars: &given,
        sx,
        montauk: montauk.as_deref(),
        metrics: metrics.as_deref(),
        bpf_lines: o.bpf_lines,
        probes: &o.probes,
        maps: &o.maps,
        governors: &governors,
        unreported: &unreported,
        standing: p.standing,
        subset: p.subset,
        max,
        across: &across,
        typed: &p.vars,
        info: &info,
        head: &head,
        kernel: &kernel,
        unix: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        rounds_dir: &rounds_dir,
    };
    // A scheduler is asked its version where the operator gave none. What
    // else a command runs may take the word for none and do its work.
    let build = |arm: &FieldArm| {
        let path = program_at(arm, &me)?;
        let (given, info): (Vec<_>, Vec<_>) = labels_on(&o.info, Some(called(arm))).into_iter().partition(|(name, _)| name == "version");
        let given = given.into_iter().next().map(|(_, version)| version);
        let build = if arm.cmd.is_some() || given.is_some() { read_at(&path, None, &me) } else { build_at(&path, None, &me) }?;
        Some(Build { version: given.or(build.version), info, ..build })
    };
    let builds: Vec<Option<Build>> = field.iter().map(build).collect();
    for (name, build) in names.iter().zip(&builds) {
        if let Some(build) = build {
            log::info(format!("Build: {name}: {}", build.said()));
        }
    }
    let mut took = Took { audio, manifest: o.rounds.map(|_| Manifest::of(bench, names.clone(), pc::COMPLETENESS)), ..Took::default() };
    // Both readings are of the box with its scheduler's unit set aside.
    let stood = Stood::now(left::declared(&me), &me);
    widths_taken(&shared, field, &builds, &cpus, &widths, &mut took);
    if let Some(a) = took.audio.as_mut() {
        a.stop();
    }
    let left = stood.until_now(&paths::box_lock(&me.home));
    unbuild(field, &builds, &me, &mut took.results);
    let closed = bench.calibrate.as_ref().map(|c| calibrate(c, &staged));
    if let Some(aside) = restart {
        aside.back();
    }
    let calibrated = calibrated(bench, &opened, closed.as_ref());
    let notes = notes(o, field, &across, &calibrated, closed.as_ref(), took.audio.as_ref());
    let meta = shared.meta(&notes, &took.not_run);
    let files = Files { bench, meta: &meta, arms: &took.results, stem: layout.cache.join(&run_name), me: &me };
    let (report, reported) = files.report();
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
    let manifest = took.manifest.take();
    let (proms, rounds_read) = metrics_written(&shared, &files, field.len(), manifest, analyst.as_deref());
    if let Some(run) = for_the_run {
        crate::montauk::after(run, reported);
    }
    if let Some(left) = left {
        left.with_all_written(&stood).say();
    }
    let held = held(&took, rounds_read, o.command == "arm");
    if o.json {
        let doc = doc(&shared, o, &took, &Written { stamp: &stamp, widths: &widths, report: &report, proms: &proms, rounds_read, calibrated: &calibrated, held });
        print_out(&if bench.redact { me.tilde(&doc) } else { doc });
    }
    log::finish();
    Ok(if held { 0 } else { 1 })
}

pub fn run(o: &Opts) -> Ends {
    // An arm that records runs here with no field: Its one arm is the box
    // as it stands.
    let bench = bench_asked(o, o.command == "arm")?;
    let (cells, subset) = cells_asked(o, &bench)?;
    let builds = by_build(o, &bench, &cells);
    if builds && o.cores.is_some() {
        return Err(usage("--cores takes CPUs offline, and each --arm here is a build of the cells' program, run on the box as it stands"));
    }
    let (cores, across) = o.cores.as_deref().map(parse_cores).transpose().map_err(usage)?.unzip();
    let across = across.unwrap_or_default();
    if let Some(why) = unlaid(&Cpus::system(), &bench, &across) {
        return Err(usage(why));
    }
    let me = User::invoking().map_err(|e| usage(format!("the invoking user: {e}")))?;
    let sx = SchedExt::system();
    let fielded = field_asked(o, &bench, &cells, &sx, &me)?;
    // A bench that installs montauk finds it once its install has run.
    let found = match bench.install_montauk {
        true => None,
        false => Some(montauks(o, &bench, &cells).map_err(usage)?),
    };
    let p = Planned {
        o,
        bench: &bench,
        cells: &cells,
        subset,
        cores,
        across,
        vars: given_vars(o).into_iter().filter_map(|(k, v)| v.clone().map(|v| (k.to_string(), v))).collect(),
        iterations: o.rounds.or(o.iterations).unwrap_or(bench.iterations),
        order: if o.rounds.is_some() { Order::Rotate } else { bench.order },
        settle: o.settle.unwrap_or(Duration::from_secs_f64(bench.settle)),
        standing: builds || o.command == "arm",
    };
    if o.plan {
        fielded.notes(&bench);
        let own = fielded.arms.first().and_then(|a| a.cmd.clone()).map(|cmd| ("cmd".to_string(), cmd));
        let words: Vec<(String, String)> = p.vars.iter().cloned().chain(own).collect();
        return crate::plan::show(&crate::plan::Asked {
            o,
            bench: &bench,
            cells: &cells,
            field: &fielded.arms,
            cores: p.cores.as_deref(),
            standing: p.standing,
            across: &p.across,
            vars: &p.vars,
            words: &words,
            iterations: p.iterations,
            order: p.order,
            settle: p.settle.as_secs_f64(),
            draws: found.as_ref().map_or(!o.no_trace && cells.iter().any(|c| c.trace.is_some()), |found| found.montauk.is_some()),
            montauk: found.as_ref().and_then(|found| found.montauk.as_deref()),
        });
    }
    if !user::is_root() {
        elevate(o, builds);
    }
    ran(&p, &fielded, found, &sx)
}
