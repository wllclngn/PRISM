//! prism vm inside: One arm's pass over a bench's cells on the machine as
//! it stands, read by nothing. A ticket's guest runs it: The scheduler its
//! first process attached is the arm, each named cell takes its recorded
//! draw and its timed runs as the bench file spells them, and what they
//! left is kept in one folder, which the box that booted the guest reads as
//! it reads a pass of its own. No statistic is taken here and no capture is
//! read: A guest holds neither sublimation nor the room for a capture,
//! which leaves by a port as montauk writes it. What a run reads of its
//! scheduler's maps is kept as the samples it took, for the box to sum up.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use prism_bench::spec::NARROW;
use prism_bench::{self as pb, Cell, Context, Kept, Machine, Unread, UnreadCell, UnreadDraw};
use prism_capture::{self as pc, Recorder, Recording};
use prism_core::affinity::Pinned;
use prism_core::guard;
use prism_core::log::{self, Level};
use prism_core::tools;
use prism_core::user;
use prism_host::{Cpus, Governors};
use prism_sched::SchedExt;
use prism_work::Staged;

use crate::bench::{self, Up};
use crate::maps;
use crate::words;

const USAGE: &str = "usage: prism vm inside BENCH.toml --into DIR [OPTIONS]

  One arm's pass over a bench file's cells on the machine as it stands, under whatever
  scheduler it runs, read by nothing: PRISM's own word to itself inside a ticket's guest,
  where prism vm run TICKET --bench starts it. Each cell's recorded draw and its timed runs
  are kept under DIR beside pass.json, the pass as the box that booted the guest reads it.

options:
      --cells LIST            these of the bench's cells
      --iterations N          timed runs of each cell, the bench's own unless given
      --probes LIST           montauk's probe sets each recorded draw arms beside its cell's own
      --maps LIST             fields of the scheduler's BPF maps each run reads once a second
                              beside its cell's own, each MAP or MAP.FIELD
      --no-trace              no recorded draw
      --scheduler-pid PID     the scheduler's process, whose name a draw's {scheduler} traces;
                              the pass is refused where sched_ext runs none
      --label NAME            the arm, in each reason a run gives
      --draw-port DEVICE      where a draw's events leave by as montauk writes them, in the
                              place of events.bin in its folder; repeatable, the first draw's
                              first
  -q, --quiet                 warnings and errors only
  -v, --verbose               debug lines too
  -h, --help                  this text

exit status: 0 where the pass ran and is kept, whatever held in it, and 2 where it could not
start.";

struct Asked {
    bench: PathBuf,
    into: PathBuf,
    cells: Option<String>,
    iterations: Option<usize>,
    probes: Vec<String>,
    maps: Vec<String>,
    no_trace: bool,
    scheduler_pid: Option<u32>,
    label: Option<String>,
    ports: Vec<PathBuf>,
    floor: Level,
}

fn parse(args: &[OsString]) -> Result<Option<Asked>, String> {
    let mut a = Asked {
        bench: PathBuf::new(),
        into: PathBuf::new(),
        cells: None,
        iterations: None,
        probes: Vec::new(),
        maps: Vec::new(),
        no_trace: false,
        scheduler_pid: None,
        label: None,
        ports: Vec::new(),
        floor: Level::Info,
    };
    let (mut bench, mut into) = (None, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let text = arg.to_str().ok_or_else(|| format!("{} is not UTF-8", arg.to_string_lossy()))?;
        let (flag, written) = words::option(text);
        let mut value = |name: &str| words::value(name, written, &mut rest);
        match flag {
            "-h" | "--help" => return Ok(None),
            "-q" | "--quiet" => a.floor = Level::Warn,
            "-v" | "--verbose" => a.floor = Level::Debug,
            "--into" => into = Some(PathBuf::from(value(flag)?)),
            "--cells" => a.cells = Some(value(flag)?),
            "--iterations" => {
                let given = value(flag)?;
                a.iterations = Some(given.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("--iterations {given}: a whole number, 1 or more"))?);
            }
            "--probes" => a.probes = pc::probe_sets(&value(flag)?).map_err(|e| format!("--probes: {e}"))?,
            "--maps" => a.maps = pb::map_words(&value(flag)?).map_err(|e| format!("--maps: {e}"))?,
            "--no-trace" => a.no_trace = true,
            "--scheduler-pid" => {
                let given = value(flag)?;
                a.scheduler_pid = Some(given.parse().map_err(|_| format!("--scheduler-pid {given}: a process's number"))?);
            }
            "--label" => a.label = Some(value(flag)?),
            "--draw-port" => a.ports.push(PathBuf::from(value(flag)?)),
            f if f.starts_with('-') => return Err(format!("unknown option {f}")),
            _ if bench.is_none() => bench = Some(PathBuf::from(text)),
            w => return Err(format!("unexpected argument {w}")),
        }
    }
    a.bench = bench.ok_or("inside takes a bench file")?;
    a.into = into.ok_or("inside takes --into DIR, the folder the pass is kept in")?;
    if !a.probes.is_empty() && a.no_trace {
        return Err("--probes arms the recorded draws, which --no-trace takes away".into());
    }
    Ok(Some(a))
}

/// prism vm inside: Its exit code.
pub fn run(args: &[OsString]) -> i32 {
    let a = match parse(args) {
        Ok(Some(a)) => a,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "prism vm inside: {e}\n\n{USAGE}");
            return 2;
        }
    };
    log::set_floor(a.floor);
    let _guard = guard::install();
    if let Err(e) = guard::stop_with_parent() {
        log::warn(format!("PRISM will not stop with its launcher: {e}"));
    }
    crate::intro("vm inside", None);
    let code = match pass(&a) {
        Ok(()) => 0,
        Err(e) => crate::setup_error(e),
    };
    log::finish();
    code
}

/// The machine as its kernel shows it.
fn machine(cpus: &Cpus) -> Result<Machine, String> {
    let shape = cpus.shape().map_err(|e| format!("the online CPUs: {e}"))?;
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").map(|r| r.trim().to_string()).unwrap_or_default();
    Ok(Machine { release, cpus: shape.cpus, threads: shape.threads, level: shape.level, caches: shape.caches, nodes: shape.nodes })
}

/// What every run of the pass shares.
struct Pass<'a> {
    root: &'a Path,
    sx: &'a SchedExt,
    label: &'a str,
    governors: &'a Governors,
    montauk: Option<&'a Path>,
    /// The probe sets each draw arms beside its cell's own.
    probes: &'a [String],
    /// The fields of the scheduler's maps each run reads beside its cell's
    /// own.
    maps: &'a [String],
    ports: &'a [PathBuf],
}

/// One recorded draw of `cell` into `at`, the pass's `nth` from 0: Its rest,
/// montauk up under the cell's own trace table, the cell's drawn form run
/// once and montauk stopped past its quiet. None at a width too narrow for
/// one.
fn drawn(p: &Pass, cell: &Cell, ctx: &Context, at: &Path, nth: usize, title: &str, up: &mut Up) -> Result<Option<UnreadDraw>, String> {
    let (Some(montauk), Some(t)) = (p.montauk, &cell.trace) else { return Ok(None) };
    let Some(taken) = t.load(ctx.cpus.len()) else {
        log::info(format!("{title}: not recorded, {NARROW}"));
        return Ok(None);
    };
    let (load, drain) = (&ctx.cpus[..taken], ctx.cpus[taken..].last().copied());
    let beside_load = ctx.cpus.last().copied().filter(|_| t.pinned);
    let unrun = |failures: Vec<String>| Kept::of(&pb::Run { failures, ..pb::Run::default() }, at, p.root, None);
    let mut d = UnreadDraw { load: load.len(), drain, pinned: beside_load, ..UnreadDraw::default() };
    if let Err(why) = pb::rest(cell, &mut up.asked(p.sx, p.label)) {
        d.ran = unrun(vec![why])?;
        return Ok(Some(d));
    }
    let mut spec = Recorder::new(montauk, bench::pattern(&t.pattern, up.comm(), ctx.vars));
    spec.classes = t.classes.clone();
    spec.sched_detail = t.sched_detail;
    spec.probes = t.probes.iter().chain(p.probes.iter().filter(|set| !t.probes.contains(set))).cloned().collect();
    spec.syscalls = t.syscalls.clone();
    spec.cpus = drain.or(beside_load).map(|c| vec![c]);
    if !p.ports.is_empty() {
        let Some(port) = p.ports.get(nth) else {
            d.not_recorded = Some(format!("no port is left for its capture to leave by: The pass was given {} and this is its draw {}", p.ports.len(), nth + 1));
            d.ran = unrun(Vec::new())?;
            return Ok(Some(d));
        };
        spec.stream = Some(port.clone());
        d.stream = Some(nth);
    }
    let on = match (drain, beside_load) {
        (Some(c), _) => format!(", montauk alone on cpu{c}"),
        (None, Some(c)) => format!(", montauk on cpu{c}"),
        (None, None) => String::new(),
    };
    log::info(format!("{title}: recording one draw, its load on {} CPUs{on}", load.len()));
    // PRISM keeps off montauk's CPU with the draw's load.
    let pinned = match drain.map(|_| Pinned::to(load)) {
        Some(Err(e)) => {
            log::warn(format!("{title}: PRISM may run on montauk's CPU: {e}"));
            None
        }
        pinned => pinned.and_then(Result::ok),
    };
    d.beside = prism_core::threads_beside().into_iter().collect();
    let recording = match Recording::start(&spec, at, None) {
        Ok(recording) => recording,
        Err(e) if e.kind() == io::ErrorKind::Interrupted => guard::halt(),
        Err(e) => {
            drop(pinned);
            log::error(format!("{title}, draw: not recorded: {e}"));
            d.not_recorded = Some(e.to_string());
            d.ran = unrun(Vec::new())?;
            return Ok(Some(d));
        }
    };
    let said_log = recording.log.clone();
    let draw_ctx = Context { cpus: load, mask: drain.is_some().then_some(load), ..*ctx };
    let reading = maps::start(&cell.mapped(p.maps), p.sx, at, None, title);
    let (run, left, read) = {
        let mut asked = up.asked(p.sx, p.label);
        let run = bench::run_governed(p.governors, &cell.drawn(), &draw_ctx, at, &mut asked);
        (run, asked.first, reading.map(|reading| reading.stop(title)).unwrap_or_default())
    };
    let ended = recording.stop(if cell.starts() { pc::QUIET } else { Duration::ZERO });
    drop(pinned);
    if ended.code != Some(0) {
        log::warn(format!("{title}: montauk {ended} on its stop ({})", said_log.display()));
        d.montauk = Some(ended.to_string());
    }
    for f in &run.failures {
        log::error(format!("{title}, draw: {f}"));
    }
    let gone = left.or_else(|| up.gone(p.sx));
    d.ran = Kept::of(&run, at, p.root, gone)?.with_maps(&read, p.root)?;
    log::info(format!("{title}: drawn, {}", at.display()));
    Ok(Some(d))
}

/// The pass, kept under the folder asked for: An error is one that could
/// not start, or could not be kept.
fn pass(a: &Asked) -> Result<(), String> {
    let text = fs::read_to_string(&a.bench).map_err(|e| format!("{}: {e}", a.bench.display()))?;
    let bench = pb::parse(&text).map_err(|e| format!("{}: {e}", a.bench.display()))?;
    let (cells, _) = bench::select(&bench, a.cells.as_deref())?;
    if let Some(why) = crate::guests::unfit(&bench) {
        return Err(why);
    }
    let traced = !a.no_trace && cells.iter().any(|c| c.trace.is_some());
    let montauk = match traced {
        true => Some(tools::on_path("montauk").ok_or("the recorded draws need montauk, and no montauk is on PATH: run with --no-trace")?),
        false => None,
    };
    let staged = Staged::stage(&user::runtime().join("bin")).map_err(|e| format!("the workloads did not stage: {e}"))?;
    let cpus = Cpus::system();
    let online = cpus.online().map_err(|e| format!("the online CPUs: {e}"))?;
    let machine = machine(&cpus)?;
    log::info(format!("MACHINE: {}", machine.said()));
    let sx = SchedExt::system();
    let comm = a.scheduler_pid.and_then(|pid| match fs::read_to_string(format!("/proc/{pid}/comm")) {
        Ok(name) => Some(name.trim().to_string()),
        Err(e) => {
            log::warn(format!("the scheduler's process {pid} has no name to read, so no draw traces it: {e}"));
            None
        }
    });
    // A scheduler that left before the pass began would be timed as itself.
    if let Some(pid) = a.scheduler_pid.filter(|_| sx.ops().is_none()) {
        return Err(format!("the scheduler's process {pid} is named and sched_ext runs no scheduler: The pass would time the kernel's own under its name"));
    }
    // The pass's folder is made once nothing is left to refuse it.
    let root = a.into.as_path();
    fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let root = &fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
    let mut up = Up::standing(&sx, bench::watched(bench.redact), comm);
    let label = a.label.clone().unwrap_or_else(|| sx.arm());
    log::info(format!("ARM: {label}, sched_ext runs {}", sx.arm()));
    let iterations = a.iterations.unwrap_or(bench.iterations);
    log::info(format!("Cells: {}", cells.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")));
    log::info(format!("Iterations: {iterations}"));
    let scaled = bench.scaled.iter().map(|k| (k.name.clone(), k.value(online.len()).to_string()));
    let vars: Vec<(String, String)> = scaled.collect();
    let governors = Governors::system();
    let workload = |name: &str| staged.path(name);
    let ctx = Context { cpus: &online, workload: &workload, vars: &vars, user: None, mask: None };
    let p = Pass { root, sx: &sx, label: &label, governors: &governors, montauk: montauk.as_deref(), probes: &a.probes, maps: &a.maps, ports: &a.ports };
    let n = online.len();
    let mut kept = Unread { machine, scheduler: sx.arm(), cells: Vec::new(), ejected: None };
    let mut nth = 0;
    'cells: for cell in &cells {
        let mut uc = UnreadCell { cell: cell.name.clone(), ..UnreadCell::default() };
        if let Some(why) = cell.sits_out(n, &vars, montauk.is_some()) {
            log::info(format!("{}: skipped, {why}", cell.title));
            uc.skipped = Some(why);
            kept.cells.push(uc);
            continue;
        }
        let title = format!("{} [{label}] {n}C", cell.title);
        if !cell.counters.is_empty() {
            log::info(format!("{title}: its counters are not read here"));
        }
        let of_cell = root.join(&cell.name);
        if cell.primed {
            log::info(format!("{title}, one run nothing reads, ahead of the pass's first"));
            let primed = of_cell.join("primed");
            let run = bench::run_governed(&governors, cell, &ctx, &primed, &mut up.asked(&sx, &label));
            for f in &run.failures {
                log::warn(format!("{title}, the run nothing reads: {f}"));
            }
            let _ = fs::remove_dir_all(&primed);
            if let Some(why) = up.gone(&sx) {
                log::error(format!("EJECTED: {label} {why}"));
                kept.ejected = Some(why);
                kept.cells.push(uc);
                break 'cells;
            }
        }
        // A cell with timed runs draws once, ahead of the first; a draw-only
        // cell draws once an iteration, its draws its runs.
        let draws = if cell.draw_only { 0..iterations } else { 0..1 };
        let numbered = cell.draw_only && iterations > 1;
        if cell.trace.is_some() && montauk.is_some() {
            for k in draws {
                let (at, title) = match numbered {
                    true => (of_cell.join(format!("draw-{}", k + 1)), format!("{title}, draw {}/{iterations}", k + 1)),
                    false => (of_cell.join("draw"), title.clone()),
                };
                let Some(d) = drawn(&p, cell, &ctx, &at, nth, &title, &mut up)? else { break };
                nth += 1;
                let gone = d.ran.gone.clone();
                uc.draws.push(d);
                if let Some(why) = gone {
                    log::error(format!("EJECTED: {label} {why}"));
                    kept.ejected = Some(why);
                    kept.cells.push(uc);
                    break 'cells;
                }
            }
        }
        if cell.draw_only {
            if uc.draws.is_empty() {
                uc.skipped = Some(NARROW.into());
            }
            kept.cells.push(uc);
            continue;
        }
        for it in 0..iterations {
            log::info(format!("{title}, iteration {}/{iterations}", it + 1));
            let dir = of_cell.join((it + 1).to_string());
            let (run, read) = match pb::rest(cell, &mut up.asked(&sx, &label)) {
                Ok(()) => {
                    let reading = maps::start(&cell.mapped(&a.maps), &sx, &dir, None, &title);
                    let run = bench::run_governed(&governors, cell, &ctx, &dir, &mut up.asked(&sx, &label));
                    (run, reading.map(|reading| reading.stop(&title)).unwrap_or_default())
                }
                Err(why) => (pb::Run { failures: vec![why], ..pb::Run::default() }, Vec::new()),
            };
            for f in &run.failures {
                log::error(format!("{title}: {f}"));
            }
            let gone = up.gone(&sx);
            uc.iterations.push(Kept::of(&run, &dir, root, gone.clone())?.with_maps(&read, root)?);
            if let Some(why) = gone {
                log::error(format!("EJECTED: {label} {why}"));
                kept.ejected = Some(why);
                kept.cells.push(uc);
                break 'cells;
            }
        }
        kept.cells.push(uc);
    }
    let file = root.join(pb::PASS);
    fs::write(&file, kept.text()).map_err(|e| format!("{}: {e}", file.display()))?;
    log::info(format!("PASS: {}", file.display()));
    Ok(())
}
