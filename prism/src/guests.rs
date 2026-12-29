//! A ticket's bench: What each cell's guest is given of it, and each
//! guest's pass read on the box into the bench's own report and .prom, a
//! kernel's schedulers the arms of one run. A guest runs the cells and
//! reads nothing: Every reading is taken here as a pass of the box's is, by
//! sublimation and the box's montauk.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use prism_bench::plan::{Ask, Plan, Span};
use prism_bench::report::{Meta, head};
use prism_bench::{self as pb, ArmResult, Bench, Build, Cell, CellResult, Draw, Iteration, Kept, Machine, Order, Tree, Unread, UnreadDraw};
use prism_capture as pc;
use prism_core::log;
use prism_core::tools;
use prism_core::user::{self, User};
use prism_records::Layout;
use prism_vm::cells::{self, Inside};
use prism_vm::rig::Rig;
use prism_vm::{Ticket, kernels, matrix, schedulers, slug};

use crate::bench;
use crate::json::Json;
use crate::maps;
use crate::plan::{self, Shown};
use crate::{VERSION, print_json, print_out};

/// The most draws one boot records: A draw's capture leaves the guest by a
/// port of its own, and QEMU gives the device they are ports of 31, the
/// cell's own among them.
const MOST_DRAWS: usize = 24;

/// What a boot's seconds leave out: The bench file gives none of it a
/// length.
const NOT_COUNTED: [&str; 4] = [
    "a guest's boot and its power-off",
    "the ticket's other phases, veristat, the attach and the detach among them",
    "montauk's start and stop around each draw",
    "each pass read on the box once its kernel's boots end",
];

/// Why a pass in a guest does not take `bench`, where it does not: What a
/// run of the box's does around its arms, which a guest's first process
/// does itself or no guest has.
pub(crate) fn unfit(bench: &Bench) -> Option<String> {
    let what = if bench.calibrate.is_some() {
        "opens and closes with a calibration under EEVDF"
    } else if bench.arm.is_some() {
        "grades each load of a scheduler it makes, holds and stops itself"
    } else if bench.stream.is_some() {
        "plays a stream through the box's audio"
    } else if bench.install_montauk {
        "installs a montauk of its own"
    } else {
        return None;
    };
    Some(format!("{} {what}, which a pass in a guest does not: It runs on the box", bench.name))
}

/// A ticket's bench, read once for its whole matrix.
pub(crate) struct Given {
    bench: Bench,
    /// The cells that run, in the bench's order, and whether they are other
    /// than those the bench runs unasked.
    cells: Vec<String>,
    subset: bool,
    iterations: usize,
    /// Whether its cells' draws are recorded, and the probe sets the ticket
    /// arms beside each cell's own.
    trace: bool,
    probes: Vec<String>,
    /// The fields of the scheduler's maps the ticket reads beside each
    /// cell's own.
    maps: Vec<String>,
    /// The CPUs a pass finds online.
    width: usize,
    /// The run's name, which each kernel's report takes its own after.
    run: String,
    inside: Inside,
}

/// What a ticket's bench left on the box.
pub(crate) struct Written {
    /// Whether each kernel's report and metrics were written and every arm
    /// of it held.
    pub held: bool,
    /// Each kernel by its label, with its report and each iteration's
    /// metrics.
    pub runs: Vec<(String, PathBuf, Vec<PathBuf>)>,
}

impl Written {
    pub(crate) fn json(&self, bench: &str) -> Json {
        let run = |(kernel, report, metrics): &(String, PathBuf, Vec<PathBuf>)| {
            Json::obj([
                ("kernel", Json::str(kernel)),
                ("report", Json::str(report.to_string_lossy())),
                ("metrics", Json::Arr(metrics.iter().map(|path| Json::str(path.to_string_lossy())).collect())),
            ])
        };
        Json::obj([("name", Json::str(bench)), ("held", Json::Bool(self.held)), ("runs", Json::Arr(self.runs.iter().map(run).collect()))])
    }
}

/// The CPUs a pass finds online in `t`'s guest: Every one, or the lower
/// half the narrow phase leaves.
fn width(t: &Ticket) -> usize {
    let smp = usize::try_from(t.run.smp).unwrap_or(0);
    if t.run.phases.iter().any(|phase| phase == "narrow") { smp.div_ceil(2) } else { smp }
}

/// The ticket's machine as it asks QEMU for it: Sockets, cores a socket and
/// threads a core.
fn lay(t: &Ticket) -> String {
    let (sockets, threads) = (t.run.socket_count(), t.run.threads.max(1));
    format!("{sockets}x{}x{threads}", t.run.smp / (sockets * threads))
}

/// The build a ticket's scheduler is, as its program reads on the box: None
/// for the kernel's own, for a program that does not read, and for one that
/// no longer reads as the image took it.
fn build_of(s: &schedulers::Built, me: &User) -> Option<Build> {
    let path = s.binary.as_deref()?;
    let (binary, tree) = match prism_arms::old::build_of(path, me) {
        Ok(read) => read,
        Err(e) => {
            log::warn(format!("{}: its rows name no build: {e}", path.display()));
            return None;
        }
    };
    if s.identity.get("binary_sha256").and_then(|taken| taken.as_str()).is_some_and(|taken| taken != binary) {
        log::warn(format!("{}: its rows name no build: It reads otherwise now than as its image took it", path.display()));
        return None;
    }
    let tree = tree.unwrap_or_else(|why| {
        log::warn(format!("{}: its rows name no tree: {why}", path.display()));
        None
    });
    Some(Build { binary, tree: tree.map(|made| Tree { digest: made.tree, commit: made.commit, dirty: made.dirty }) })
}

impl Given {
    /// The bench `t` names, held to what a pass in a guest takes: None for
    /// a ticket that names none.
    pub(crate) fn of(t: &Ticket, rig: &Rig) -> Result<Option<Given>, String> {
        let Some(b) = &t.bench else { return Ok(None) };
        let (text, source) = bench::bench_text(&b.name)?;
        let bench = pb::parse(&text).map_err(|e| format!("{source}: {e}"))?;
        if let Some(why) = unfit(&bench) {
            return Err(why);
        }
        let named = (!b.cells.is_empty()).then(|| b.cells.join(","));
        let (picked, subset) = bench::select(&bench, named.as_deref())?;
        if picked.is_empty() {
            return Err(format!("{} runs no cell", bench.name));
        }
        if !b.probes.is_empty() {
            pc::probe_sets(&b.probes.join(",")).map_err(|e| format!("--probes: {e}"))?;
        }
        let maps = if b.maps.is_empty() { Vec::new() } else { pb::map_words(&b.maps.join(",")).map_err(|e| format!("--maps: {e}"))? };
        if !b.trace && picked.iter().all(|c| c.draw_only) {
            return Err("every cell of the run runs as its recorded draw alone, which --no-trace takes away".into());
        }
        let iterations = usize::try_from(b.iterations).ok().filter(|n| *n > 0).unwrap_or(bench.iterations);
        let cells: Vec<String> = picked.iter().map(|c| c.name.clone()).collect();
        let mut words = vec!["--cells".to_string(), cells.join(","), "--iterations".into(), iterations.to_string()];
        if !b.probes.is_empty() {
            words.extend(["--probes".to_string(), b.probes.join(",")]);
        }
        if !maps.is_empty() {
            words.extend(["--maps".to_string(), maps.join(",")]);
        }
        if !b.trace {
            words.push("--no-trace".into());
        }
        let suffix: String = if subset { cells.iter().map(|c| format!("-{c}")).collect() } else { String::new() };
        let run = format!("prism-{}{suffix}-{}", bench.name, log::stamp());
        let inside = Inside { text, words, draws: 0, passes: rig.logs.join("passes").join(&run) };
        let mut given = Given { bench, cells, subset, iterations, trace: b.trace, probes: b.probes.clone(), maps, width: width(t), run, inside };
        let plan = given.plan();
        let (here, row) = (&plan.widths[0].1, &plan.rows[0]);
        if let Some(why) = here.iter().find_map(|at| at.sits_out.as_ref()).filter(|_| here.iter().all(|at| at.sits_out.is_some())) {
            return Err(format!("no cell of the run runs in a guest of {} CPUs: {} is not run, {why}", given.width, here[0].cell));
        }
        if row.draws > MOST_DRAWS {
            return Err(format!("{} would record {} draws in one boot, and a guest has ports for {MOST_DRAWS}: Name fewer cells or iterations", given.bench.name, row.draws));
        }
        // A pass no boot has the time for is reaped with nothing read.
        if row.span.least >= t.run.timeout as f64 {
            return Err(format!(
                "one boot's pass of {} lasts {} at least, and a cell's bound is {}, its boot included: Raise --timeout",
                given.bench.name,
                plan::length(row.span.least),
                plan::length(t.run.timeout as f64)
            ));
        }
        given.inside.draws = row.draws;
        Ok(Some(given))
    }

    fn cells(&self) -> Vec<&Cell> {
        self.cells.iter().filter_map(|name| self.bench.cell(name)).collect()
    }

    /// One boot's pass as the bench lane counts it: One arm, at the width
    /// the pass finds, with no scheduler of its own to load.
    fn plan(&self) -> Plan {
        pb::plan(&Ask {
            bench: &self.bench,
            cells: &self.cells(),
            vars: &[],
            arms: &[(String::new(), false)],
            widths: &[self.width],
            iterations: self.iterations,
            order: Order::Arm,
            settle: 0.0,
            draws: self.trace,
            quiet: pc::QUIET.as_secs_f64(),
        })
    }

    /// The run the ticket would make, said with nothing built or booted:
    /// Each boot's pass as the bench's own plan counts one arm at the
    /// guest's width, beside the bound the ticket gives a cell.
    pub(crate) fn show(&self, t: &Ticket, json: bool) {
        let plan = self.plan();
        match json {
            true => print_json(self.plan_doc(t, &plan)),
            false => print_out(self.plan_text(t, &plan).trim_end()),
        }
    }

    fn drawn(&self) -> Vec<&str> {
        self.cells().into_iter().filter(|c| c.trace.is_some()).map(|c| c.name.as_str()).collect()
    }

    fn plan_text(&self, t: &Ticket, plan: &Plan) -> String {
        let (cells, row, r) = (self.cells(), &plan.rows[0], &t.run);
        let mut out = format!("PRISM {}: THE PLAN, IN GUESTS\n", self.bench.title);
        let mut line = |name: &str, value: &str| {
            let _ = writeln!(out, "{}", head(name, value));
        };
        line("COMMAND", &plan::command());
        line("TICKET", &t.id);
        line("KERNELS", &t.kernels.iter().map(|k| k.label.as_str()).collect::<Vec<_>>().join(", "));
        line("SCHEDULERS", &t.schedulers.iter().map(|s| s.label.as_str()).collect::<Vec<_>>().join(", "));
        let (sockets, threads) = (r.socket_count(), r.threads.max(1));
        let online = if self.width as i64 == r.smp { String::new() } else { format!("; {} online for the pass, as the narrow phase leaves them", self.width) };
        let some = |n: i64, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
        line(
            "MACHINE",
            &format!(
                "{}, {} of {} of {}, {}, {} of memory{online}",
                some(r.smp, "CPU"),
                some(sockets, "socket"),
                some(r.smp / (sockets * threads), "core"),
                some(threads, "thread"),
                some(r.numa, "NUMA node"),
                r.mem
            ),
        );
        line("ITERATIONS", &self.iterations.to_string());
        line("DRAWS", &match (self.trace, self.drawn()) {
            (false, _) => "none, --no-trace".to_string(),
            (true, drawn) if drawn.is_empty() => "none: no cell of the run takes one".to_string(),
            (true, drawn) => format!("{}; {} a boot, each capture leaving its guest by a port of its own", drawn.join(", "), row.draws),
        });
        line("BOUND", &format!("{} a boot, the guest's start and the ticket's other phases in it", plan::length(r.timeout as f64)));
        if cells.iter().any(|c| !c.counters.is_empty()) {
            line("COUNTERS", "not read in a guest: A reading over one is missing there");
        }
        let shown = Shown { draws: self.trace, probes: &self.probes, maps: &self.maps, vars: &[] };
        for cell in &cells {
            out.push('\n');
            plan::cell_text(&mut out, &shown, cell, &[self.width], plan);
        }
        out.push_str("\nBOOTS\n");
        let wide = |labels: &mut dyn Iterator<Item = &str>, least: usize| labels.map(str::len).max().unwrap_or(0).max(least);
        let (kw, sw) = (wide(&mut t.kernels.iter().map(|k| k.label.as_str()), 6), wide(&mut t.schedulers.iter().map(|s| s.label.as_str()), 9));
        let most = |span: Span| span.most.map_or_else(|| "no bound".to_string(), plan::length);
        let _ = writeln!(out, "{:<kw$}  {:<sw$}  {:>6}  {:>5}  {:>5}  {:>12}  {:>12}  {:>12}", "KERNEL", "SCHEDULER", "PRIMED", "DRAWS", "TIMED", "AT LEAST", "AT MOST", "BOUND");
        let boots = t.cells();
        for (k, s) in &boots {
            let _ = writeln!(
                out,
                "{:<kw$}  {:<sw$}  {:>6}  {:>5}  {:>5}  {:>12}  {:>12}  {:>12}",
                k.label,
                s.label,
                row.primed,
                row.draws,
                row.timed,
                plan::length(row.span.least),
                most(row.span),
                plan::length(r.timeout as f64)
            );
        }
        let all = row.span.times(boots.len());
        let _ = writeln!(
            out,
            "{:<kw$}  {:<sw$}  {:>6}  {:>5}  {:>5}  {:>12}  {:>12}  {:>12}",
            "ALL",
            "",
            row.primed * boots.len(),
            row.draws * boots.len(),
            row.timed * boots.len(),
            plan::length(all.least),
            most(all),
            plan::length(r.timeout as f64 * boots.len() as f64)
        );
        // A pass still running at a cell's bound is stopped, and nothing of
        // it reaches the box.
        let bound = r.timeout as f64;
        if row.span.most.is_none_or(|most| most > bound) {
            let may = row.span.most.map_or_else(|| "has no bound of its own".to_string(), |most| format!("may last {}", plan::length(most)));
            let _ = writeln!(out, "\n{}", head("PAST BOUND", &format!("one boot's pass {may}, and one still running at {} is stopped with nothing of it read:", plan::length(bound))));
            let _ = writeln!(out, "{:13}--timeout SECS raises the bound", "");
        }
        out.push('\n');
        plan::listed(&mut out, "NOT COUNTED", &NOT_COUNTED);
        out
    }

    fn plan_doc(&self, t: &Ticket, plan: &Plan) -> Json {
        let (cells, row, r) = (self.cells(), &plan.rows[0], &t.run);
        let (sockets, threads) = (r.socket_count(), r.threads.max(1));
        let shown = Shown { draws: self.trace, probes: &self.probes, maps: &self.maps, vars: &[] };
        let boots = t.cells();
        let boot = |(k, s): &(&prism_vm::Kernel, &prism_vm::Scheduler)| {
            Json::obj([
                ("kernel", Json::str(&k.label)),
                ("scheduler", Json::str(&s.label)),
                ("primed", Json::Int(row.primed as i64)),
                ("draws", Json::Int(row.draws as i64)),
                ("timed", Json::Int(row.timed as i64)),
                ("least_s", Json::Num(row.span.least)),
                ("most_s", row.span.most.map_or(Json::Null, Json::Num)),
                ("bound_s", Json::Int(r.timeout)),
            ])
        };
        let all = row.span.times(boots.len());
        Json::obj([
            ("bench", Json::str(&self.bench.name)),
            ("command", Json::str(plan::command())),
            ("ticket", Json::str(&t.id)),
            ("kernels", plan::strs(t.kernels.iter().map(|k| &k.label))),
            ("schedulers", plan::strs(t.schedulers.iter().map(|s| &s.label))),
            (
                "machine",
                Json::obj([
                    ("cpus", Json::Int(r.smp)),
                    ("online", Json::Int(self.width as i64)),
                    ("sockets", Json::Int(sockets)),
                    ("cores", Json::Int(r.smp / (sockets * threads))),
                    ("threads", Json::Int(threads)),
                    ("numa", Json::Int(r.numa)),
                    ("mem", Json::str(&r.mem)),
                ]),
            ),
            ("iterations", Json::Int(self.iterations as i64)),
            ("draws", Json::Bool(self.trace)),
            ("probes", plan::strs(&self.probes)),
            ("maps", plan::strs(&self.maps)),
            ("cells", Json::Arr(cells.iter().map(|cell| plan::cell_json(&shown, cell, &[self.width], plan)).collect())),
            ("boots", Json::Arr(boots.iter().map(boot).collect())),
            ("least_s", Json::Num(all.least)),
            ("most_s", all.most.map_or(Json::Null, Json::Num)),
            ("bound_s", Json::Int(r.timeout * boots.len() as i64)),
            ("not_counted", plan::strs(NOT_COUNTED)),
        ])
    }

    /// The bench as each cell's guest takes it.
    pub(crate) fn inside(&self) -> &Inside {
        &self.inside
    }

    pub(crate) fn name(&self) -> &str {
        &self.bench.name
    }

    /// The bench and what of it runs, in a line of the log.
    pub(crate) fn said(&self) -> String {
        let draws = match self.inside.draws {
            0 => "no draw recorded".to_string(),
            1 => "1 draw recorded".to_string(),
            n => format!("{n} draws recorded"),
        };
        format!("{}, cells {}, {} iterations, {draws} a boot", self.bench.name, self.cells.join(", "), self.iterations)
    }

    /// Every kernel's passes read, each into a report and a .prom an
    /// iteration of its own.
    pub(crate) fn read(&self, t: &Ticket, built: &matrix::Built, layout: &Layout, me: &User) -> Written {
        let mut written = Written { held: true, runs: Vec::new() };
        let Some(montauk) = tools::on_path("montauk") else {
            log::error("the guests' passes are read by montauk, and no montauk is on PATH");
            written.held = false;
            return written;
        };
        for k in &built.kernels {
            written.held &= self.kernel(t, k, &built.schedulers, &montauk, layout, me, &mut written.runs);
        }
        // Each pass has left for its arm's own folder.
        let _ = fs::remove_dir(&self.inside.passes);
        written
    }

    /// One kernel's passes, each of its schedulers an arm of one run:
    /// Whether its report and metrics were written and every arm held.
    #[allow(clippy::too_many_arguments)]
    fn kernel(&self, t: &Ticket, k: &kernels::Built, schedulers: &[schedulers::Built], montauk: &Path, layout: &Layout, me: &User, runs: &mut Vec<(String, PathBuf, Vec<PathBuf>)>) -> bool {
        let cells = self.cells();
        let run = format!("{}-guest-{}", self.run, slug(&k.label));
        log::section(&format!("{} on {}", self.bench.title, k.label), "the guests' passes");
        // The kernel's own scheduler is one arm, named for itself, unless
        // the ticket has it under several labels.
        let unloaded = schedulers.iter().filter(|s| s.kind == "none").count();
        let mut arms: Vec<ArmResult> = Vec::new();
        let mut machines: Vec<(String, Machine)> = Vec::new();
        for s in schedulers {
            let mode = (s.kind != "none" || unloaded > 1).then(|| s.label.clone());
            let staged = self.inside.pass(&cells::cell_id(&k.label, &s.label, 0));
            let pass = match Unread::read(&staged) {
                Ok(pass) => pass,
                Err(why) => {
                    let program = s.binary.as_deref().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned());
                    let scheduler = if s.kind == "none" { "eevdf".to_string() } else if s.ops.is_empty() { program.unwrap_or_else(|| s.label.clone()) } else { s.ops.clone() };
                    let arm = ArmResult { scheduler, mode, cores: usize::try_from(t.run.smp).unwrap_or(0), not_up: Some(format!("its guest kept no pass: {why}")), ..ArmResult::default() };
                    log::error(format!("{}: its guest kept no pass: {why}", arm.label()));
                    arms.push(arm);
                    continue;
                }
            };
            let mut arm = ArmResult { scheduler: pass.scheduler.clone(), mode, cores: pass.machine.cpus, build: build_of(s, me), ejected: pass.ejected.clone(), ..ArmResult::default() };
            let label = arm.label();
            // The pass leaves where it was laid for the arm's own folder,
            // as a pass of the box's lies.
            let ops = (pass.scheduler != "eevdf").then_some(pass.scheduler.as_str());
            let own = Layout::arm_dir(&layout.tmp, ops, arm.mode.as_deref(), &run).join(format!("{}c", arm.cores));
            let moved = own.parent().map_or(Ok(()), |above| user::make_dirs(above, Some(me))).and_then(|()| fs::rename(&staged, &own));
            let root = match moved {
                Ok(()) => own,
                Err(e) => {
                    log::warn(format!("{label}: its pass is read where it was laid, {}: {e}", staged.display()));
                    staged
                }
            };
            log::info(format!("{label}: {}, {}", pass.machine.said(), root.display()));
            for uc in &pass.cells {
                let Some(cell) = self.bench.cell(&uc.cell) else { continue };
                let mut cr = CellResult { cell: uc.cell.clone(), draw_only: cell.draw_only, skipped: uc.skipped.clone(), ..CellResult::default() };
                let title = format!("{} [{label}] {}C", cell.title, arm.cores);
                if let Some(why) = &cr.skipped {
                    log::info(format!("{}: skipped, {why}", cell.title));
                }
                let numbered = uc.draws.len() > 1;
                for (n, ud) in uc.draws.iter().enumerate() {
                    let title = if numbered { format!("{title}, draw {}/{}", n + 1, uc.draws.len()) } else { title.clone() };
                    cr.draws.push(self.draw(cell, ud, &root, montauk, &title, &label, s.kind != "none", me));
                }
                for (n, kept) in uc.iterations.iter().enumerate() {
                    let title = format!("{title}, iteration {}/{}", n + 1, self.iterations);
                    cr.iterations.push(self.iteration(cell, kept, &root, &title, &label));
                }
                arm.cells.push(cr);
            }
            for cr in arm.cells.iter_mut().filter(|c| c.skipped.is_none() && !c.draw_only) {
                let Some(cell) = self.bench.cell(&cr.cell) else { continue };
                cr.mapped = pb::pool_mapped(&cr.iterations);
                match pb::pool(cell, &cr.iterations, &self.bench.hist_edges, &root.join(&cell.name), Some(me)) {
                    Ok((readings, spread)) => {
                        cr.pooled = Some(readings);
                        cr.spread = spread;
                    }
                    Err(failures) => {
                        for f in &failures {
                            log::error(format!("{} [{label}] {}C, pooled: {f}", cell.title, arm.cores));
                        }
                        cr.unpooled = failures;
                    }
                }
            }
            if let Some(why) = &arm.ejected {
                log::error(format!("EJECTED: {label} {why}"));
            }
            if let Err(e) = user::give_tree(&root, Some(me)) {
                log::warn(format!("{}: {e}", root.display()));
            }
            machines.push((label, pass.machine));
            arms.push(arm);
        }

        // The machine each guest's kernel showed: One line where they agree.
        let lay = lay(t);
        let mut info = vec![("ticket".to_string(), t.id.clone()), ("kernel".to_string(), k.label.clone()), ("topology".to_string(), lay.clone())];
        let mut notes: Vec<(String, String)> = Vec::new();
        if let Some((_, first)) = machines.first() {
            info.push(("guest".to_string(), first.said()));
            for (label, other) in machines.iter().skip(1).filter(|(_, other)| other != first) {
                log::warn(format!("{label}: its guest's kernel showed another machine, {}", other.said()));
                notes.push((format!("GUEST OF {}", label.to_uppercase()), other.said()));
            }
        }
        let rows = vec![("kernel".to_string(), k.label.clone()), ("topology".to_string(), lay)];
        let meta = Meta {
            version: VERSION,
            iterations: self.iterations,
            max_cpus: arms.iter().map(|a| a.cores).max().unwrap_or(0),
            cells: &cells,
            subset: self.subset,
            vars: &[],
            notes: &notes,
            info: &info,
            rows: &rows,
            not_run: &[],
            like: &pc::like_completeness,
            like_within: pc::LIKE_COMPLETENESS,
        };
        let report = pb::text(&self.bench, &meta, &arms);
        let report = if self.bench.redact { me.tilde(&report) } else { report };
        log::report(&report);
        let report_path = layout.cache.join(format!("{run}.log"));
        let mut written = match bench::wrote(&report_path, &report, me) {
            Ok(()) => true,
            Err(e) => {
                log::error(format!("{}: {e}", report_path.display()));
                false
            }
        };
        log::info(format!("REPORT: {}", report_path.display()));
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let mut metrics = Vec::new();
        for n in 0..self.iterations {
            let path = layout.cache.join(format!("{run}-{}.prom", n + 1));
            match bench::wrote(&path, &pb::prom(&self.bench, &meta, &arms, n, unix), me) {
                Ok(()) => {
                    log::info(format!("METRICS: {}", path.display()));
                    metrics.push(path);
                }
                Err(e) => {
                    log::error(format!("{}: {e}", path.display()));
                    written = false;
                }
            }
        }
        runs.push((k.label.clone(), report_path, metrics));
        written && !arms.is_empty() && arms.iter().all(ArmResult::held)
    }

    /// One timed run a guest kept, read as the box reads its own.
    fn iteration(&self, cell: &Cell, kept: &Kept, root: &Path, title: &str, label: &str) -> Iteration {
        let run = kept.run(root).unwrap_or_else(|e| pb::Run { failures: vec![e], ..pb::Run::default() });
        let mut iteration = Iteration {
            readings: None,
            failures: run.failures,
            series: run.series,
            statuses: run.statuses,
            outputs: run.outputs,
            other_work: None,
            beside: Vec::new(),
            counted: Vec::new(),
            served: Vec::new(),
            mapped: maps::said(kept.maps(root), title),
            gone: kept.gone.is_some(),
        };
        if let Some(why) = &kept.gone {
            let said = format!("{label} {why}");
            if !iteration.failures.iter().any(|f| f.ends_with(&said)) {
                iteration.failures.push(said);
            }
        }
        if iteration.failures.is_empty() {
            match pb::take(cell, &iteration.series, &self.bench.hist_edges) {
                Ok(taken) => {
                    match bench::said(cell, &taken.readings) {
                        read if !read.is_empty() => log::info(format!("{title}: {read}")),
                        _ if taken.past.is_empty() => log::info(format!("{title}: held")),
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
        iteration
    }

    /// One recorded draw a guest kept: Its capture put with its recording
    /// and read by the box's montauk, as a draw of the box's is. `loaded`
    /// is whether its arm is a scheduler the cell attached.
    #[allow(clippy::too_many_arguments)]
    fn draw(&self, cell: &Cell, ud: &UnreadDraw, root: &Path, montauk: &Path, title: &str, label: &str, loaded: bool, me: &User) -> Draw {
        let at = ud.ran.dir(root).unwrap_or_else(|_| root.to_path_buf());
        let mut d = Draw { load: ud.load, drain: ud.drain, pinned: ud.pinned, dir: at.clone(), not_recorded: ud.not_recorded.clone(), gone: ud.ran.gone.is_some(), ..Draw::default() };
        d.mapped = maps::said(ud.ran.maps(root), title);
        let gone = |d: &mut Draw| {
            if let Some(why) = &ud.ran.gone {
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
        };
        let (Some(t), Ok(run)) = (&cell.trace, ud.ran.run(root)) else {
            d.failures.push(format!("{} keeps no draw of the cell that reads", root.join(pb::PASS).display()));
            gone(&mut d);
            return d;
        };
        // The capture left the guest by a port, and lies beside what the
        // guest kept until it is put with its recording.
        let events = at.join("events.bin");
        if let Some(n) = ud.stream.filter(|_| d.not_recorded.is_none()) {
            let streamed = cells::draw_capture(root, n);
            if let Err(e) = fs::rename(&streamed, &events) {
                d.not_recorded = Some(format!("its capture did not reach the box: {}: {e}", streamed.display()));
            }
        }
        if d.not_recorded.is_some() || !events.is_file() {
            d.failures = run.failures;
            if d.not_recorded.is_none() {
                d.not_recorded = Some(format!("{} is not there", events.display()));
            }
            gone(&mut d);
            return d;
        }
        if let Some(ended) = &ud.montauk {
            log::warn(format!("{title}: the guest's montauk {ended} on its stop ({})", at.join("montauk.log").display()));
        }
        let carries = |class: &str| t.classes.as_deref().is_none_or(|held| held.split(',').any(|c| c.trim() == class));
        if carries("exec") && carries("exit") {
            bench::say_ends(montauk.as_os_str(), &events, &run.left, title);
        }
        if let (Some(reason), true) = (&ud.ran.gone, loaded)
            && let Err(e) = fs::write(at.join(bench::EJECTED), prism_sched::ejected_marker(label, reason, &cell.name, ud.load) + "\n")
        {
            log::warn(format!("{title}: the ejection's marker: {e}"));
        }
        if let Err(e) = user::give_tree(&at, Some(me)) {
            log::warn(format!("{}: {e}", at.display()));
        }
        d.statuses = run.statuses;
        d.outputs = run.outputs;
        d.served = bench::served(montauk.as_os_str(), &at, self.bench.redact, title);
        if !run.failures.is_empty() {
            d.failures = run.failures;
            bench::read_reports(&self.bench, montauk, &events, &mut d);
            bench::analyses_to(&at, me);
            gone(&mut d);
            return d;
        }
        match pb::take(cell, &run.series, &self.bench.hist_edges) {
            Ok(taken) => {
                d.readings = Some(taken.readings);
                d.failures.extend(taken.past);
            }
            Err(failures) => d.failures.extend(failures),
        }
        bench::read_capture(&self.bench, montauk, t, &run.pids, &events, &mut d);
        if carries("sched") {
            let before: BTreeSet<u32> = ud.beside.iter().copied().collect();
            d.outside = bench::outside(montauk.as_os_str(), &events, &before, self.bench.redact, title);
        }
        bench::read_reports(&self.bench, montauk, &events, &mut d);
        bench::analyses_to(&at, me);
        let said = d.readings.as_ref().map(|r| bench::said(cell, r)).filter(|read| !read.is_empty()).map_or_else(String::new, |read| format!("{read}, "));
        log::info(format!("{title}: recorded {said}{}", at.display()));
        gone(&mut d);
        d
    }
}
