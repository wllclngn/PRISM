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
use std::path::{Path, PathBuf};
use std::time::Instant;

use prism_bench::spec::NARROW;
use prism_bench::{self as pb, Cell, Context, Kept, Unread, UnreadCell, UnreadDraw};
use prism_capture as pc;
use prism_core::log::{self, Level};
use prism_core::paths;
use prism_core::tools;
use prism_host::{Cpus, Governors};
use prism_sched::SchedExt;
use prism_work::Staged;

use crate::bench::{self, Up};
use crate::draw::{Draws, Placed};
use crate::maps;
use crate::words::{self, Flag};

const USAGE_HEAD: &str = "usage: prism vm inside BENCH.toml --into DIR [OPTIONS]

  One arm's pass over a bench file's cells on the machine as it stands, under whatever
  scheduler it runs, read by nothing: PRISM's own word to itself inside a ticket's guest,
  where prism vm run TICKET --bench starts it. Each cell's recorded draw and its timed runs
  are kept under DIR beside pass.json, the pass as the box that booted the guest reads it.

options:";

const USAGE_TAIL: &str = "
exit status: 0 where the pass ran and is kept, whatever held in it, and 2 where it could not
start.";

#[derive(Default)]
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

/// Every option, in the usage text's order, and after them the one the
/// usage line itself names.
const FLAGS: &[Flag<Asked>] = &[
    Flag::valued(&["--cells"], (), |a, v| words::set(&mut a.cells, v), "      --cells LIST            these of the bench's cells"),
    Flag::valued(&["--iterations"], (), |a, v| words::set(&mut a.iterations, v.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("--iterations {v}: a whole number, 1 or more"))?), "      --iterations N          timed runs of each cell, the bench's own unless given"),
    Flag::valued(&["--probes"], (), |a, v| pc::probe_sets(&v).map(|sets| a.probes = sets).map_err(|e| format!("--probes: {e}")), "      --probes LIST           montauk's probe sets each recorded draw arms beside its cell's own"),
    Flag::valued(&["--maps"], (), |a, v| pb::map_words(&v).map(|maps| a.maps = maps).map_err(|e| format!("--maps: {e}")), "      --maps LIST             fields of the scheduler's BPF maps each run reads once a second
                              beside its cell's own, each MAP or MAP.FIELD"),
    Flag::alone(&["--no-trace"], (), |a| a.no_trace = true, "      --no-trace              no recorded draw"),
    Flag::valued(&["--scheduler-pid"], (), |a, v| words::set(&mut a.scheduler_pid, v.parse().map_err(|_| format!("--scheduler-pid {v}: a process's number"))?), "      --scheduler-pid PID     the scheduler's process, whose name a draw's {scheduler} traces;
                              the pass is refused where sched_ext runs none"),
    Flag::valued(&["--label"], (), |a, v| words::set(&mut a.label, v), "      --label NAME            the arm, in each reason a run gives"),
    Flag::valued(&["--draw-port"], (), |a, v| words::add(&mut a.ports, PathBuf::from(v)), "      --draw-port DEVICE      where a draw's events leave by as montauk writes them, in the
                              place of events.bin in its folder; repeatable, the first draw's
                              first"),
    Flag::alone(&["-q", "--quiet"], (), |a| a.floor = Level::Warn, "  -q, --quiet                 warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], (), |a| a.floor = Level::Debug, "  -v, --verbose               debug lines too"),
    Flag::help(&["-h", "--help"], (), "  -h, --help                  this text"),
    Flag::valued(
        &["--into"],
        (),
        |a, v| {
            a.into = PathBuf::from(v);
            Ok(())
        },
        "",
    ),
];

fn usage() -> String {
    format!("{USAGE_HEAD}\n{}\n{USAGE_TAIL}", words::lines(FLAGS))
}

fn parse(args: &[OsString]) -> Result<Option<Asked>, String> {
    let mut a = Asked::default();
    let mut bench = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let text = arg.to_str().ok_or_else(|| format!("{} is not UTF-8", arg.to_string_lossy()))?;
        match words::read(FLAGS, text, &mut rest, &mut a)? {
            Some(flag) if flag.helps() => return Ok(None),
            Some(_) => {}
            None if text.starts_with('-') => return Err(format!("unknown option {}", words::option(text).0)),
            None if bench.is_none() => bench = Some(PathBuf::from(text)),
            None => return Err(format!("unexpected argument {text}")),
        }
    }
    a.bench = bench.ok_or("inside takes a bench file")?;
    if a.into.as_os_str().is_empty() {
        return Err("inside takes --into DIR, the folder the pass is kept in".into());
    }
    if !a.probes.is_empty() && a.no_trace {
        return Err("--probes arms the recorded draws, which --no-trace takes away".into());
    }
    Ok(Some(a))
}

/// prism vm inside.
pub fn run(args: &[OsString]) -> crate::Ends {
    let a = words::asked("prism vm inside", &usage(), parse(args))?;
    let _guard = crate::open(false, Some(a.floor), None);
    crate::intro("vm inside", None);
    let ends = pass(&a).map(|()| 0).map_err(crate::setup_error);
    log::finish();
    ends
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

/// One recorded draw of `cell` into `at`, the pass's `nth` from 0: Its rest
/// and its recording, with nothing of it read. None at a width too narrow
/// for one.
fn drawn(p: &Pass, cell: &Cell, ctx: &Context, at: &Path, nth: usize, title: &str, up: &mut Up) -> Result<Option<UnreadDraw>, String> {
    let (Some(montauk), Some(t)) = (p.montauk, &cell.trace) else { return Ok(None) };
    let Some(placed) = Placed::of(t, ctx.cpus, title) else { return Ok(None) };
    let unrun = |failures: Vec<String>| Kept::of(&pb::Run { failures, ..pb::Run::default() }, at, p.root, None);
    let mut d = UnreadDraw { load: placed.load.len(), drain: placed.drain, pinned: placed.pinned, ..UnreadDraw::default() };
    if let Err(why) = pb::rest(cell, &mut up.asked(p.sx, p.label)) {
        d.ran = unrun(vec![why])?;
        return Ok(Some(d));
    }
    let port = p.ports.get(nth).map(PathBuf::as_path);
    if port.is_none() && !p.ports.is_empty() {
        d.not_recorded = Some(format!("no port is left for its capture to leave by: The pass was given {} and this is its draw {}", p.ports.len(), nth + 1));
        d.ran = unrun(Vec::new())?;
        return Ok(Some(d));
    }
    d.stream = port.map(|_| nth);
    placed.open(title, "");
    d.beside = prism_core::threads_beside().into_iter().collect();
    let draws = Draws { montauk, sx: p.sx, governors: p.governors, probes: p.probes, maps: p.maps, bpf_lines: false, me: None, label: p.label };
    let recorded = match draws.record(cell, &placed, ctx, at, port, title, up) {
        Ok(recorded) => recorded,
        Err(why) => {
            log::error(format!("{title}, draw: not recorded: {why}"));
            d.not_recorded = Some(why);
            d.ran = unrun(Vec::new())?;
            return Ok(Some(d));
        }
    };
    recorded.said_stop(title);
    for f in &recorded.run.failures {
        log::error(format!("{title}, draw: {f}"));
    }
    d.ran = Kept::of(&recorded.run, at, p.root, recorded.gone)?.with_maps(&recorded.read, p.root)?;
    d.montauk = recorded.montauk;
    log::info(format!("{title}: drawn, {}", at.display()));
    Ok(Some(d))
}

/// How many milliseconds ago `began` was.
fn millis(began: Instant) -> Option<u64> {
    u64::try_from(began.elapsed().as_millis()).ok()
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
        true => Some(tools::montauk("The recorded draws need it, so run with --no-trace")?),
        false => None,
    };
    let staged = Staged::stage(&paths::workloads()).map_err(|e| format!("the workloads did not stage: {e}"))?;
    let cpus = Cpus::system();
    let online = cpus.online().map_err(|e| format!("the online CPUs: {e}"))?;
    let machine = bench::machine(&cpus)?;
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
                let began = Instant::now();
                let Some(mut d) = drawn(&p, cell, &ctx, &at, nth, &title, &mut up)? else { break };
                d.ran.took_ms = millis(began);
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
            let began = Instant::now();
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
            uc.iterations.push(Kept { took_ms: millis(began), ..Kept::of(&run, &dir, root, gone.clone())?.with_maps(&read, root)? });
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
