//! prism bench --plan: The run a command line would make, said with nothing
//! loaded and the box not taken. What the bench lane counts of the file is
//! set out here beside each cell's loads, probes and readings, as text or as
//! one JSON document.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use prism_arms::FieldArm;
use prism_bench::plan::{Ask, At, Plan, Span, Took};
use prism_bench::report::head;
use prism_bench::spec::{NARROW, gives};
use prism_bench::{self as pb, Bench, Cell, Order, Phase, Proc, Trace};
use prism_capture as pc;
use prism_core::table::{self, left, right};
use prism_core::{log, tools};
use prism_host::Cpus;
use prism_records::Layout;

use crate::json::Json;
use crate::{Opts, print_json, print_out, setup_error};

/// What a plan's seconds leave out: The file gives none of it a length.
const NOT_COUNTED: [&str; 4] = [
    "a scheduler's own start and stop",
    "the CPUs a width takes offline and brings back",
    "montauk's start and the reports it writes of each draw",
    "a calibration and the comparison at the run's end",
];

/// How wide a line of the plan runs, as the usage's do.
const WIDTH: usize = 96;

/// The column a header's value starts at.
const VALUE: usize = 13;

/// A bench run's command line, as `bench::run` read it.
pub struct Asked<'a> {
    pub o: &'a Opts,
    pub bench: &'a Bench,
    pub cells: &'a [&'a Cell],
    pub field: &'a [FieldArm],
    pub cores: Option<&'a [usize]>,
    /// Each arm is the box as it stands, at its one width.
    pub standing: bool,
    /// The widths --cores lays across sockets, each count with how many.
    pub across: &'a [crate::bench::Across],
    /// The command line's variables.
    pub vars: &'a [(String, String)],
    /// What the bench's words are given: The line's, and an arm's own.
    pub words: &'a [(String, String)],
    pub iterations: usize,
    pub order: Order,
    pub settle: f64,
    /// Whether the run takes recorded draws.
    pub draws: bool,
    /// The montauk that records them, where the box has it already.
    pub montauk: Option<&'a Path>,
}

/// What a cell is shown under: Whether the run takes recorded draws, the
/// probe sets its command line arms beside a cell's own, the fields of the
/// scheduler's maps it reads beside a cell's own, and what it gives the
/// bench's words.
pub(crate) struct Shown<'a> {
    pub draws: bool,
    pub probes: &'a [String],
    pub maps: &'a [String],
    pub vars: &'a [(String, String)],
}

impl Asked<'_> {
    fn shown(&self) -> Shown<'_> {
        Shown { draws: self.draws, probes: &self.o.probes, maps: &self.o.maps, vars: self.words }
    }
}

/// What each cell of `bench` took as it last ran at each width on this box,
/// by montauk's rows of the .prom files at `cache`, a guest's left out: The
/// median over that run's arms and iterations.
fn last_took(bench: &Bench, cache: &Path) -> Result<BTreeMap<(String, usize), Took>, String> {
    let lead = format!("prism-{}-", bench.name);
    let of_bench = |path: &PathBuf| path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&lead)) && path.extension().is_some_and(|end| end == "prom");
    let proms: Vec<PathBuf> = std::fs::read_dir(cache).into_iter().flatten().flatten().map(|entry| entry.path()).filter(of_bench).collect();
    if proms.is_empty() {
        return Ok(BTreeMap::new());
    }
    let [timed, drawn] = pb::took_families(bench);
    let montauk = tools::montauk("It reads how long the last runs took")?;
    // Each cell's last run at each width, by the stamp in its files' names.
    let mut last: BTreeMap<(String, usize, bool), (String, Vec<f64>)> = BTreeMap::new();
    let rows = crate::compare::readings(montauk.as_os_str(), &proms, Some("took_s"))?;
    for row in rows.iter().filter(|row| (row.metric == timed || row.metric == drawn) && !row.labels.contains_key(crate::guests::TOPOLOGY)) {
        let (Some(cell), Some(cores), Some(took)) = (row.labels.get("cell"), row.labels.get("cores").and_then(|n| n.parse().ok()), row.value) else { continue };
        let (run, values) = last.entry((cell.clone(), cores, row.metric == drawn)).or_default();
        if row.capture > *run {
            (*run, *values) = (row.capture.clone(), Vec::new());
        }
        if row.capture == *run {
            values.push(took);
        }
    }
    let values: Vec<Vec<f64>> = last.values().map(|(_, values)| values.clone()).collect();
    let mut took: BTreeMap<(String, usize), Took> = BTreeMap::new();
    for ((cell, cores, drawn), median) in last.into_keys().zip(pb::stats::medians(&values)?) {
        let cell = took.entry((cell, cores)).or_default();
        *if drawn { &mut cell.draw } else { &mut cell.timed } = Some(median);
    }
    Ok(took)
}

pub fn show(a: &Asked) -> crate::Ends {
    let max = crate::bench::present(&Cpus::system()).map_err(setup_error)?.len();
    let widths = crate::bench::widths_on(a.bench, a.cores, a.standing, max).map_err(setup_error)?;
    let across = crate::bench::across_of(a.bench, &widths, a.across);
    let arms: Vec<(String, bool)> = a.field.iter().map(|arm| (pb::label(&arm.name, arm.mode.as_deref()), arm.argv.is_some())).collect();
    let took = last_took(a.bench, &Layout::for_user(&crate::invoking()?).cache).unwrap_or_else(|why| {
        log::warn(format!("the plan says no ABOUT: {why}"));
        BTreeMap::new()
    });
    let plan = pb::plan(&Ask {
        bench: a.bench,
        cells: a.cells,
        vars: a.words,
        arms: &arms,
        widths: &widths,
        iterations: a.iterations,
        order: a.order,
        settle: a.settle,
        draws: a.draws,
        quiet: pc::QUIET.as_secs_f64(),
        took: &took,
    });
    match a.o.json {
        true => print_json(doc(a, &arms, (&widths, &across), &plan)),
        false => print_out(text(a, &arms, (&widths, &across), &plan).trim_end()),
    }
    Ok(0)
}

/// The command line without the words that ask for a plan of it, each word
/// as a shell takes it.
pub(crate) fn command() -> String {
    let words = std::env::args().skip(1).filter(|word| word != "--plan" && word != "--json");
    std::iter::once("prism".to_string()).chain(words.map(|word| tools::quote(&word))).collect::<Vec<_>>().join(" ")
}

/// A length in seconds, as a person reads one.
pub(crate) fn length(seconds: f64) -> String {
    if seconds < 60.0 && seconds.fract() != 0.0 {
        return format!("{seconds:.1}s");
    }
    let whole = seconds.round() as u64;
    match (whole / 3600, whole % 3600 / 60, whole % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s:02}s"),
        (h, m, s) => format!("{h}h {m:02}m {s:02}s"),
    }
}

fn lasts(span: Span) -> String {
    match (span.least > 0.0, span.most) {
        (_, Some(_)) if span.fixed() => length(span.least),
        (true, Some(most)) => format!("{} at least, {} at most", length(span.least), length(most)),
        (false, Some(most)) => format!("as long as its work takes, {} at most", length(most)),
        (true, None) => format!("{} at least, then as long as its work takes", length(span.least)),
        (false, None) => "as long as its work takes".into(),
    }
}

/// One run of a cell: Its bounds, and what it took as it last ran.
fn one_run(span: Span, took: Option<f64>) -> String {
    took.map_or_else(|| lasts(span), |took| format!("{}, about {} as it last ran", lasts(span), length(took)))
}

/// How many copies of a process run, where it is not one at every width.
fn copies(p: &Proc, widths: &[usize]) -> String {
    let counts: Vec<usize> = widths.iter().map(|&cores| p.count(cores)).collect();
    match counts.as_slice() {
        _ if p.each_cpu && p.first_cpus.is_none() => ", a copy a CPU".into(),
        all if all.iter().all(|&count| count == 1) => String::new(),
        all if all.windows(2).all(|pair| pair[0] == pair[1]) => format!(", {} copies", all[0]),
        all => format!(", {} copies by width", all.iter().map(usize::to_string).collect::<Vec<_>>().join("/")),
    }
}

/// A process of a phase: Its words, its copies, and when it starts and ends.
fn process(p: &Proc, widths: &[usize], vars: &[(String, String)]) -> String {
    let mut said = format!("{}{}", p.run.join(" "), copies(p, widths));
    if p.at > 0.0 {
        let _ = write!(said, ", from {}", length(p.at));
    }
    let timeout = p.timeout.as_ref().and_then(|t| t.given(vars));
    said.push_str(&match (p.stop, p.until, timeout) {
        (true, Some(until), _) => format!(", stopped at {}", length(until)),
        (true, None, _) => ", stopped as the phase ends".into(),
        (false, _, Some(timeout)) => format!(", {} at most", length(timeout)),
        (false, _, None) => ", as long as it takes".into(),
    });
    said
}

/// What a cell's recorded draw traces, and where montauk runs for it.
fn traced(t: &Trace) -> String {
    let mut said = vec![t.pattern.clone()];
    said.extend(t.classes.iter().map(|classes| format!("classes {classes}")));
    said.extend(t.sched_detail.then(|| "sched_detail".to_string()));
    said.extend(t.syscalls.iter().map(|calls| format!("syscalls {calls}")));
    said.extend(t.drain.then(|| "montauk alone on the last CPU".to_string()));
    said.extend(t.pinned.then(|| "montauk on the last CPU".to_string()));
    said.join(", ")
}

/// The probe sets a cell's draw arms: Its trace table's, then --probes'.
fn probes<'a>(t: &'a Trace, asked: &'a [String]) -> Vec<&'a str> {
    t.probes.iter().chain(asked.iter().filter(|set| !t.probes.contains(set))).map(String::as_str).collect()
}

/// A line under a header's value.
fn under(out: &mut String, text: &str) {
    let _ = writeln!(out, "{:VALUE$}{text}", "");
}

/// `words` under a header, comma-separated and wrapped, each line after the
/// first under the first's value.
pub(crate) fn listed(out: &mut String, name: &str, words: &[&str]) {
    let mut lines = vec![String::new()];
    for (i, word) in words.iter().enumerate() {
        let piece = if i + 1 < words.len() { format!("{word}, ") } else { word.to_string() };
        let last = lines.last_mut().expect("a line");
        match !last.is_empty() && VALUE + last.len() + piece.trim_end().len() > WIDTH {
            true => lines.push(piece),
            false => last.push_str(&piece),
        }
    }
    for (i, line) in lines.iter().enumerate() {
        match i {
            0 => {
                let _ = writeln!(out, "{}", head(name, line.trim_end()));
            }
            _ => under(out, line.trim_end()),
        }
    }
}

/// The cell `cell` at each width, as the plan counted it.
fn at_widths<'a>(plan: &'a Plan, cell: &'a Cell) -> impl Iterator<Item = (usize, &'a At)> {
    plan.widths.iter().filter_map(|(cores, here)| here.iter().find(|at| at.cell == cell.name).map(|at| (*cores, at)))
}

/// Why a phase is not run, where the run gives it nothing it needs.
fn not_run(phase: &Phase, vars: &[(String, String)]) -> Option<String> {
    (!gives(vars, &phase.needs)).then(|| format!("no --{} given", phase.needs.as_deref().unwrap_or("").replace('_', "-")))
}

pub(crate) fn cell_text(out: &mut String, a: &Shown, cell: &Cell, widths: &[usize], plan: &Plan) {
    let widest = *widths.last().expect("a width");
    let kind = match (cell.draw_only, cell.primed) {
        (true, _) => ", its recorded draw alone",
        (false, true) => ", primed: one run nothing reads goes ahead of the run's first",
        (false, false) => "",
    };
    let mut line = |name: &str, value: &str| {
        let _ = writeln!(out, "{}", head(name, value));
    };
    line("CELL", &format!("{} ({}){kind}", cell.name, cell.title));
    if let Some(rest) = cell.rest {
        line("REST", &format!("{} ahead of each run", length(rest)));
    }
    if let Some(governor) = &cell.governor {
        line("GOVERNOR", governor);
    }
    for p in &cell.background {
        line("BESIDE IT", &format!("{}{}", p.run.join(" "), copies(p, widths)));
    }
    if let Some(t) = cell.trace.as_ref().filter(|_| a.draws) {
        line("TRACE", &traced(t));
        let armed = probes(t, a.probes);
        line("PROBES", &if armed.is_empty() { "none".to_string() } else { armed.join(", ") });
    }
    for phase in &cell.phases {
        match not_run(phase, a.vars) {
            Some(why) => {
                let _ = writeln!(out, "{}", head("PHASE", &format!("{}, not run: {why}", phase.name)));
            }
            None => {
                let _ = writeln!(out, "{}", head("PHASE", &format!("{}, {}", phase.name, lasts(phase.span(widest, a.vars)))));
            }
        }
        for p in &phase.procs {
            under(out, &process(p, widths, a.vars));
            if let Some(draw) = &p.draw {
                under(out, &format!("  in a draw: {}", draw.join(" ")));
            }
        }
    }
    let readings: Vec<&str> = cell.readings.iter().map(|r| r.name.as_str()).collect();
    if !readings.is_empty() {
        listed(out, "READINGS", &readings);
    }
    let counters: Vec<&str> = cell.counters.iter().map(|c| c.series.as_str()).collect();
    if !counters.is_empty() {
        listed(out, "COUNTERS", &counters);
    }
    let maps = cell.mapped(a.maps);
    if !maps.is_empty() {
        listed(out, "MAPS", &maps.iter().map(String::as_str).collect::<Vec<_>>());
    }
    for (cores, at) in at_widths(plan, cell) {
        let said = match (&at.sits_out, at.narrow) {
            (Some(why), _) => format!("not run: {why}"),
            (None, true) => format!("no draw: {NARROW}"),
            (None, false) => continue,
        };
        let _ = writeln!(out, "{}", head(&format!("AT {cores} CORES"), &said));
    }
    let Some((_, at)) = at_widths(plan, cell).last() else { return };
    if let Some(timed) = at.timed {
        let _ = writeln!(out, "{}", head("ONE RUN", &one_run(timed, at.took.timed)));
    }
    if let Some(draw) = at.draw {
        let _ = writeln!(out, "{}", head("ONE DRAW", &one_run(draw, at.took.draw)));
    }
}

/// What the run's recorded draws are, in a word.
fn draws_said(a: &Asked) -> String {
    let drawn: Vec<&str> = a.cells.iter().filter(|c| c.trace.is_some()).map(|c| c.name.as_str()).collect();
    match (a.draws, a.montauk) {
        (true, Some(montauk)) => format!("{} ({})", drawn.join(", "), montauk.display()),
        (true, None) => format!("{} (the montauk the bench installs)", drawn.join(", ")),
        (false, _) if a.o.no_trace => "none, --no-trace".into(),
        (false, _) => "none: no cell of the run takes one".into(),
    }
}

/// Whether the plan says ABOUT of any of its rows.
fn timed(plan: &Plan) -> bool {
    plan.rows.iter().any(|row| row.about.is_some())
}

/// The run's rows, each arm's at each width and the whole run's.
fn runs_text(out: &mut String, plan: &Plan) {
    let most = |span: Span| span.most.map_or_else(|| "no bound".to_string(), length);
    let about = |about: Option<f64>| about.map_or_else(|| "not known".to_string(), length);
    let row = |cores: String, arm: &str, counts: [usize; 4], known: Option<f64>, span: Span| {
        let [loads, primed, draws, timed] = counts.map(|n| n.to_string());
        vec![cores, arm.to_string(), loads, primed, draws, timed, about(known), length(span.least), most(span)]
    };
    let sum = |of: fn(&pb::plan::Row) -> usize| plan.rows.iter().map(of).sum::<usize>();
    let mut rows: Vec<Vec<String>> = plan.rows.iter().map(|r| row(r.cores.to_string(), &r.arm, [r.loads, r.primed, r.draws, r.timed], r.about, r.span)).collect();
    rows.push(row("ALL".into(), "", [sum(|r| r.loads), sum(|r| r.primed), sum(|r| r.draws), sum(|r| r.timed)], plan.about(), plan.span()));
    let mut columns = vec![right(0, 0), left(2, 0), right(2, 0), right(2, 0), right(2, 0), right(2, 0), right(2, 12), right(2, 12), right(2, 12)];
    let mut header = vec!["CORES", "ARM", "LOADS", "PRIMED", "DRAWS", "TIMED", "ABOUT", "AT LEAST", "AT MOST"];
    if !timed(plan) {
        columns.remove(6);
        header.remove(6);
        rows.iter_mut().for_each(|row| drop(row.remove(6)));
    }
    for line in table::laid(&columns, &header, &rows) {
        let _ = writeln!(out, "{line}");
    }
}

fn text(a: &Asked, arms: &[(String, bool)], (widths, across): (&[usize], &[crate::bench::Across]), plan: &Plan) -> String {
    let width = |&cores: &usize| match across.iter().find(|(count, _)| *count == cores) {
        Some(&(_, sockets)) => format!("{cores} ({})", crate::bench::lay(cores, sockets)),
        None => cores.to_string(),
    };
    let mut out = format!("PRISM {}: THE PLAN\n", a.bench.title);
    if let Some(credit) = &a.bench.credit {
        let _ = writeln!(out, "{credit}");
    }
    let mut line = |name: &str, value: &str| {
        let _ = writeln!(out, "{}", head(name, value));
    };
    line("COMMAND", &command());
    line("ARMS", &arms.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>().join(", "));
    line("CORES", &widths.iter().map(width).collect::<Vec<_>>().join(", "));
    line("ITERATIONS", &a.iterations.to_string());
    match (a.order, a.o.rounds) {
        (_, Some(_)) => line("ORDER", "a round an iteration: each arm loaded once in it, the order turned by one a round"),
        (Order::Rotate, None) => line("ORDER", "a pass an iteration: each arm loaded once in it, the order turned by one a pass"),
        (Order::Arm, None) => line("ORDER", "an arm loaded once a width, for every iteration of every cell"),
    }
    if a.settle > 0.0 && arms.iter().any(|(_, loads)| *loads) {
        line("SETTLE", &format!("{} after each load", length(a.settle)));
    }
    if let Some(hold) = a.bench.arm.as_ref().and_then(|arm| arm.hold) {
        line("HOLD", &format!("{} from each load's start at least", length(hold)));
    }
    line("DRAWS", &draws_said(a));
    if a.o.bpf_lines && a.draws {
        line("BPF LINES", "each draw samples where the cycles go inside each BPF program");
    }
    for (name, value) in a.vars {
        line(&name.to_uppercase(), value);
    }
    for cmd in crate::bench::run_by(a.field) {
        line("CMD", &cmd);
    }
    for cell in a.cells {
        out.push('\n');
        cell_text(&mut out, &a.shown(), cell, widths, plan);
    }
    out.push_str("\nRUNS\n");
    runs_text(&mut out, plan);
    out.push('\n');
    if timed(plan) {
        let _ = writeln!(out, "{}", head("ABOUT", "each run as long as its cell last took at the width, montauk's start and reports in it"));
    }
    listed(&mut out, "NOT COUNTED", &NOT_COUNTED);
    out
}

fn span_json(span: Span) -> Json {
    Json::obj(lengths(span))
}

fn lengths(span: Span) -> [(&'static str, Json); 2] {
    [("least_s", Json::Num(span.least)), ("most_s", span.most.map_or(Json::Null, Json::Num))]
}

fn about_s(about: Option<f64>) -> (&'static str, Json) {
    ("about_s", about.map_or(Json::Null, Json::Num))
}

pub(crate) fn strs<S: AsRef<str>>(words: impl IntoIterator<Item = S>) -> Json {
    Json::Arr(words.into_iter().map(|word| Json::str(word.as_ref())).collect())
}

fn proc_json(p: &Proc, widths: &[usize], vars: &[(String, String)]) -> Json {
    Json::obj([
        ("run", strs(&p.run)),
        ("draw", p.draw.as_ref().map_or(Json::Null, strs)),
        ("copies", Json::Arr(widths.iter().map(|&cores| Json::Int(p.count(cores) as i64)).collect())),
        ("at_s", Json::Num(p.at)),
        ("stop", Json::Bool(p.stop)),
        ("until_s", p.until.map_or(Json::Null, Json::Num)),
        ("timeout_s", p.timeout.as_ref().and_then(|t| t.given(vars)).map_or(Json::Null, Json::Num)),
    ])
}

pub(crate) fn cell_json(a: &Shown, cell: &Cell, widths: &[usize], plan: &Plan) -> Json {
    let widest = *widths.last().expect("a width");
    let trace = cell.trace.as_ref().filter(|_| a.draws).map_or(Json::Null, |t| {
        Json::obj([
            ("pattern", Json::str(&t.pattern)),
            ("classes", Json::opt_str(t.classes.as_deref())),
            ("sched_detail", Json::Bool(t.sched_detail)),
            ("syscalls", Json::opt_str(t.syscalls.as_deref())),
            ("drain", Json::Bool(t.drain)),
            ("pinned", Json::Bool(t.pinned)),
            ("probes", strs(probes(t, a.probes))),
        ])
    });
    let phases = cell.phases.iter().map(|phase| {
        let skipped = not_run(phase, a.vars);
        Json::obj([
            ("name", Json::str(&phase.name)),
            ("not_run", Json::opt_str(skipped.clone())),
            ("lasts", if skipped.is_some() { Json::Null } else { span_json(phase.span(widest, a.vars)) }),
            ("procs", Json::Arr(phase.procs.iter().map(|p| proc_json(p, widths, a.vars)).collect())),
        ])
    });
    let one = |span: Option<Span>, took: Option<f64>| span.map_or(Json::Null, |span| Json::obj(lengths(span).into_iter().chain([about_s(took)])));
    let at = at_widths(plan, cell).map(|(cores, at)| {
        Json::obj([
            ("cores", Json::Int(cores as i64)),
            ("not_run", Json::opt_str(at.sits_out.clone())),
            ("no_draw", Json::opt_str(at.narrow.then_some(NARROW))),
            ("run", one(at.timed, at.took.timed)),
            ("draw", one(at.draw, at.took.draw)),
        ])
    });
    Json::obj([
        ("name", Json::str(&cell.name)),
        ("title", Json::str(&cell.title)),
        ("draw_only", Json::Bool(cell.draw_only)),
        ("primed", Json::Bool(cell.primed)),
        ("rest_s", cell.rest.map_or(Json::Null, Json::Num)),
        ("governor", Json::opt_str(cell.governor.as_deref())),
        ("background", Json::Arr(cell.background.iter().map(|p| proc_json(p, widths, a.vars)).collect())),
        ("trace", trace),
        ("phases", Json::Arr(phases.collect())),
        ("readings", strs(cell.readings.iter().map(|r| &r.name))),
        ("counters", strs(cell.counters.iter().map(|c| &c.series))),
        ("maps", strs(cell.mapped(a.maps))),
        ("at", Json::Arr(at.collect())),
    ])
}

fn doc(a: &Asked, arms: &[(String, bool)], (widths, across): (&[usize], &[crate::bench::Across]), plan: &Plan) -> Json {
    let whole = plan.span();
    let rows = plan.rows.iter().map(|row| {
        Json::obj([
            ("cores", Json::Int(row.cores as i64)),
            ("arm", Json::str(&row.arm)),
            ("loads", Json::Int(row.loads as i64)),
            ("primed", Json::Int(row.primed as i64)),
            ("draws", Json::Int(row.draws as i64)),
            ("timed", Json::Int(row.timed as i64)),
            ("least_s", Json::Num(row.span.least)),
            ("most_s", row.span.most.map_or(Json::Null, Json::Num)),
            about_s(row.about),
        ])
    });
    Json::obj([
        ("bench", Json::str(&a.bench.name)),
        ("command", Json::str(command())),
        ("arms", Json::Arr(arms.iter().zip(a.field).map(|((label, loads), arm)| Json::obj([("arm", Json::str(label)), ("loads", Json::Bool(*loads)), ("cmd", Json::opt_str(arm.cmd.as_deref()))])).collect())),
        ("widths", Json::Arr(widths.iter().map(|&cores| Json::Int(cores as i64)).collect())),
        ("across", crate::bench::across_json(across)),
        ("iterations", Json::Int(a.iterations as i64)),
        ("rounds", Json::Bool(a.o.rounds.is_some())),
        ("rotates", Json::Bool(a.order == Order::Rotate)),
        ("settle_s", Json::Num(a.settle)),
        ("hold_s", a.bench.arm.as_ref().and_then(|arm| arm.hold).map_or(Json::Null, Json::Num)),
        ("draws", Json::Bool(a.draws)),
        ("montauk", Json::opt_str(a.montauk.map(|path| path.to_string_lossy()))),
        ("bpf_lines", Json::Bool(a.o.bpf_lines && a.draws)),
        ("vars", Json::obj(a.vars.iter().map(|(name, value)| (name.as_str(), Json::str(value))))),
        ("cells", Json::Arr(a.cells.iter().map(|cell| cell_json(&a.shown(), cell, widths, plan)).collect())),
        ("runs", Json::Arr(rows.collect())),
        ("least_s", Json::Num(whole.least)),
        ("most_s", whole.most.map_or(Json::Null, Json::Num)),
        about_s(plan.about()),
        ("not_counted", strs(NOT_COUNTED)),
    ])
}
