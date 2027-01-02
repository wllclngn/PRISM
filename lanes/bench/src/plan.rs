//! A run of a bench as its file and its command line make it, with nothing
//! run: How long a cell's phases last, and the loads, recorded draws and
//! timed runs a field makes of the cells at each width. A phase that waits
//! for a process lasts as long as that process takes, so a length is two
//! numbers, the least the file allows and the most. What the file gives no
//! length is in neither: A scheduler's own start and stop, the CPUs a width
//! takes offline, montauk's start and its reports, and a calibration. What
//! each cell took as it last ran stands beside them, montauk's part of a
//! draw in it.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::spec::{Bench, Cell, NARROW, Order, Phase, gives};

/// How long something lasts, in seconds: `least` at least and `most` at
/// most, None where the file bounds no process a phase waits for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub least: f64,
    pub most: Option<f64>,
}

impl Span {
    pub const NONE: Span = Span { least: 0.0, most: Some(0.0) };

    pub fn of(seconds: f64) -> Span {
        Span { least: seconds, most: Some(seconds) }
    }

    /// This and then `next`.
    pub fn then(self, next: Span) -> Span {
        Span { least: self.least + next.least, most: self.most.zip(next.most).map(|(a, b)| a + b) }
    }

    /// This `n` times over.
    pub fn times(self, n: usize) -> Span {
        Span { least: self.least * n as f64, most: self.most.map(|most| most * n as f64) }
    }

    /// This, or `floor` where it is shorter.
    pub fn no_less_than(self, floor: f64) -> Span {
        Span { least: self.least.max(floor), most: self.most.map(|most| most.max(floor)) }
    }

    /// Whether it is one length, its least its most.
    pub fn fixed(self) -> bool {
        self.most == Some(self.least)
    }
}

impl Phase {
    /// How long the phase lasts at a width of `cpus` under `vars`: Its
    /// seconds and its last start at least, and at most the last timeout of
    /// the processes it waits for, each counted from its own start. One it
    /// waits for with no timeout leaves it no bound.
    pub fn span(&self, cpus: usize, vars: &[(String, String)]) -> Span {
        let procs = || self.procs.iter().filter(|p| p.count(cpus) > 0);
        let seconds = self.seconds.as_ref().and_then(|s| s.given(vars)).unwrap_or(0.0);
        let least = procs().map(|p| p.at).fold(seconds, f64::max);
        let mut ends = procs().filter(|p| !p.stop).map(|p| p.timeout.as_ref().and_then(|t| t.given(vars)).map(|t| p.at + t));
        Span { least, most: ends.try_fold(least, |most, end| end.map(|end| most.max(end))) }
    }
}

impl Cell {
    /// One run of the cell at a width of `cpus`: Each phase `vars` gives
    /// what it runs only with, one after the other.
    pub fn span(&self, cpus: usize, vars: &[(String, String)]) -> Span {
        self.phases.iter().filter(|p| gives(vars, &p.needs)).fold(Span::NONE, |sum, p| sum.then(p.span(cpus, vars)))
    }

    /// Whether a run of it starts a process: A recording runs on past one
    /// that did.
    pub fn starts(&self) -> bool {
        !self.background.is_empty() || self.phases.iter().any(|p| !p.procs.is_empty())
    }
}

/// What one run of a cell took as it last ran at a width, in seconds: A timed
/// run and a recorded draw, each with its rest and what read it. None where
/// no run says.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Took {
    pub timed: Option<f64>,
    pub draw: Option<f64>,
}

/// What a plan is asked of.
pub struct Ask<'a> {
    pub bench: &'a Bench,
    pub cells: &'a [&'a Cell],
    /// What the command line gives the bench's words.
    pub vars: &'a [(String, String)],
    /// Each arm by its label, and whether a scheduler is loaded for it.
    pub arms: &'a [(String, bool)],
    pub widths: &'a [usize],
    pub iterations: usize,
    pub order: Order,
    /// Seconds a loaded scheduler settles.
    pub settle: f64,
    /// Whether the run takes recorded draws.
    pub draws: bool,
    /// Seconds a recording runs on once its draw ends.
    pub quiet: f64,
    /// What each cell took as it last ran at each width, where one did.
    pub took: &'a BTreeMap<(String, usize), Took>,
}

/// One cell at one width.
#[derive(Clone, Debug)]
pub struct At {
    pub cell: String,
    /// Why it sits the width out, where it does.
    pub sits_out: Option<String>,
    /// One run of it, its phases alone.
    pub run: Span,
    /// One timed run with its rest: None of a cell that runs as its recorded
    /// draw alone.
    pub timed: Option<Span>,
    /// One recorded draw, with its rest and the recording's quiet end: None
    /// where it takes none.
    pub draw: Option<Span>,
    /// Whether the width is too narrow for the draw it would take.
    pub narrow: bool,
    /// What it took as it last ran at the width: Nothing of a cell that runs
    /// what the command line gives it, whose last run was of other work, nor
    /// of one that ended sooner than the file now allows.
    pub took: Took,
}

/// One arm at one width.
#[derive(Clone, Debug)]
pub struct Row {
    pub cores: usize,
    pub arm: String,
    /// How many times its scheduler is loaded.
    pub loads: usize,
    /// Runs nothing reads, ahead of a primed cell's first.
    pub primed: usize,
    pub draws: usize,
    pub timed: usize,
    pub span: Span,
    /// About how many seconds it lasts, each run as long as its cell last
    /// took at the width or as its file fixes: None where either is not
    /// known of every run.
    pub about: Option<f64>,
}

/// A run, as planned.
#[derive(Clone, Debug)]
pub struct Plan {
    /// Each width with its cells, in the bench's order.
    pub widths: Vec<(usize, Vec<At>)>,
    /// Each width's arms, in the field's order.
    pub rows: Vec<Row>,
}

impl Plan {
    /// The whole run: Its rows one after the other.
    pub fn span(&self) -> Span {
        self.rows.iter().fold(Span::NONE, |sum, row| sum.then(row.span))
    }

    /// About how many seconds the whole run lasts: None where that is not
    /// known of every row.
    pub fn about(&self) -> Option<f64> {
        self.rows.iter().map(|row| row.about).sum()
    }
}

/// The words of `a` with each scaled number's value at a width of `cpus`.
fn vars_at(a: &Ask, cpus: usize) -> Vec<(String, String)> {
    let scaled = a.bench.scaled.iter().map(|k| (k.name.clone(), k.value(cpus).to_string()));
    a.vars.iter().cloned().chain(scaled).collect()
}

fn at(a: &Ask, cell: &Cell, cpus: usize, vars: &[(String, String)]) -> At {
    let rest = Span::of(cell.rest.unwrap_or(0.0));
    let run = cell.span(cpus, vars);
    let load = cell.trace.as_ref().filter(|_| a.draws).map(|t| t.load(cpus));
    let narrow = load == Some(None);
    let sits_out = cell.sits_out(cpus, vars, a.draws).or_else(|| (cell.draw_only && narrow).then(|| NARROW.to_string()));
    let quiet = Span::of(if cell.starts() { a.quiet } else { 0.0 });
    let timed = (!cell.draw_only).then(|| rest.then(run));
    let draw = load.flatten().map(|load| rest.then(cell.span(load, vars)).then(quiet));
    let given = cell.needs.is_some() || cell.phases.iter().any(|p| p.needs.is_some());
    let last = a.took.get(&(cell.name.clone(), cpus)).copied().filter(|_| !given).unwrap_or_default();
    let allowed = |took: Option<f64>, span: Option<Span>| took.zip(span).filter(|(took, span)| *took >= span.least).map(|(took, _)| took);
    At {
        cell: cell.name.clone(),
        sits_out,
        run,
        timed,
        draw,
        narrow,
        took: Took { timed: allowed(last.timed, timed), draw: allowed(last.draw, draw) },
    }
}

/// One load of an arm and what it runs of the iterations `its`, added to
/// `row`: Each cell's run nothing reads where it is the run's first, its
/// recorded draws, then its timed runs, held as long as the bench's [arm]
/// holds a load.
fn pass(a: &Ask, here: &[At], its: Range<usize>, loads: bool, primed: &mut Vec<String>, row: &mut Row) {
    let settle = if loads { a.settle } else { 0.0 };
    let (mut span, mut about) = (Span::of(settle), Some(settle));
    let mut runs = |one: Span, took: Option<f64>, times: usize| {
        span = span.then(one.times(times));
        if times > 0 {
            about = about.zip(took.or(one.fixed().then_some(one.least))).map(|(sum, took)| sum + took * times as f64);
        }
    };
    for (cell, at) in a.cells.iter().zip(here).filter(|(_, at)| at.sits_out.is_none()) {
        if cell.primed && !primed.contains(&cell.name) {
            primed.push(cell.name.clone());
            row.primed += 1;
            runs(at.run, at.took.timed.map(|took| took - cell.rest.unwrap_or(0.0)), 1);
        }
        if let Some(draw) = at.draw {
            let draws = if cell.draw_only { its.len() } else { usize::from(its.start == 0) };
            row.draws += draws;
            runs(draw, at.took.draw, draws);
        }
        if let Some(timed) = at.timed {
            row.timed += its.len();
            runs(timed, at.took.timed, its.len());
        }
    }
    row.loads += usize::from(loads);
    let hold = a.bench.arm.as_ref().and_then(|arm| arm.hold).filter(|_| loads).unwrap_or(0.0);
    row.span = row.span.then(span.no_less_than(hold));
    row.about = row.about.zip(about).map(|(sum, about)| sum + about.max(hold));
}

/// The run `a` asks for. A bench in its arms' order loads each arm once a
/// width for all its iterations, and one that rotates loads it once an
/// iteration.
pub fn plan(a: &Ask) -> Plan {
    let mut primed = Vec::new();
    let mut rows = Vec::new();
    let mut widths = Vec::new();
    for &cores in a.widths {
        let vars = vars_at(a, cores);
        let here: Vec<At> = a.cells.iter().map(|cell| at(a, cell, cores, &vars)).collect();
        let mut at_width: Vec<Row> = a
            .arms
            .iter()
            .map(|(arm, _)| Row { cores, arm: arm.clone(), loads: 0, primed: 0, draws: 0, timed: 0, span: Span::NONE, about: (!a.took.is_empty()).then_some(0.0) })
            .collect();
        match a.order {
            Order::Arm => {
                for (row, (_, loads)) in at_width.iter_mut().zip(a.arms) {
                    pass(a, &here, 0..a.iterations, *loads, &mut primed, row);
                }
            }
            Order::Rotate => {
                for it in 0..a.iterations {
                    for (row, (_, loads)) in at_width.iter_mut().zip(a.arms) {
                        pass(a, &here, it..it + 1, *loads, &mut primed, row);
                    }
                }
            }
        }
        rows.append(&mut at_width);
        widths.push((cores, here));
    }
    Plan { widths, rows }
}
