//! What a bench read: Each arm at each width, and each cell's readings per
//! iteration and over every iteration that held.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use prism_core::tools::SUBLIMATION;
use prism_core::user::{self, User};

use crate::sampled::VALUE;
use crate::spec::{Cell, Pool, Reading};
use crate::stats::{self, Described, Value};

/// Each reading by name, in the cell's order.
pub type Readings = Vec<(String, Value)>;

/// Each pooled mean's sample (n-1) standard deviation over the iterations
/// that read, by its reading's name, where two or more read.
pub type Spread = Vec<(String, f64)>;

/// One iteration of a cell.
#[derive(Clone, Debug, Default)]
pub struct Iteration {
    /// Its readings: None when none could be taken. One past a reading's
    /// floor or ceiling keeps them beside its failure.
    pub readings: Option<Readings>,
    pub failures: Vec<String>,
    /// Each series' files, kept for the pool.
    pub series: BTreeMap<String, Vec<PathBuf>>,
    /// Each status series by name, as its processes' ends read.
    pub statuses: BTreeMap<String, Vec<i64>>,
    /// The output file of each process that kept one.
    pub outputs: Vec<PathBuf>,
    /// What everything outside PRISM took of a CPU while it ran, in percent:
    /// None where the kernel's accounting gave none.
    pub other_work: Option<f64>,
    /// The programs that took the most of it, each by its name with what its
    /// processes took together as a percent of one CPU, the most first: The
    /// name empty in a bench that redacts.
    pub beside: Vec<(String, f64)>,
    /// What each counter read by a label gave, in the bench file's order:
    /// None of one montauk recorded no series of.
    pub counted: Vec<Counted>,
    /// What the recording its counters are read from holds of the readings
    /// served to montauk's providers while it ran, a scheduler's own among
    /// them, as a draw's holds them: None where no counter had it recorded
    /// or no provider served.
    pub served: Vec<Served>,
    /// What it read of each field of the loaded scheduler's maps its cell
    /// names, in their order: None under an arm that loads no scheduler.
    pub mapped: Vec<Mapped>,
    /// Whether its arm stopped holding while it ran.
    pub gone: bool,
    /// How many seconds it took, from its rest to its readings.
    pub took: Option<f64>,
}

/// What a run read of one field of a loaded scheduler's map, sampled from
/// outside the scheduler while the run went.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mapped {
    /// The field as the run names it: MAP or MAP.FIELD.
    pub of: String,
    /// The file of its samples, a line a number: None where none was taken.
    pub file: Option<PathBuf>,
    /// What sublimation says of the samples: None where there are none.
    pub said: Option<Described>,
    /// Why it was not read, or not to the run's end.
    pub unread: Option<String>,
}

/// Each field of a map `iterations` read, over all of them together, in the
/// order they first name them: sublimation's describe of every iteration's
/// samples of the field as one column, and the first reason any had for
/// not reading it.
pub fn pool_mapped(iterations: &[Iteration]) -> Vec<Mapped> {
    let mut pooled: Vec<Mapped> = Vec::new();
    for word in iterations.iter().flat_map(|it| &it.mapped).map(|m| &m.of) {
        if pooled.iter().any(|m| m.of == *word) {
            continue;
        }
        let read: Vec<&Mapped> = iterations.iter().flat_map(|it| &it.mapped).filter(|m| m.of == *word).collect();
        let files: Vec<PathBuf> = read.iter().filter_map(|m| m.file.clone()).collect();
        let (said, failed) = match (files.len(), read.iter().find(|m| m.file.is_some())) {
            // One iteration's samples are the pool: What was said of them stands.
            (1, Some(one)) => (one.said.clone(), None),
            _ => match stats::described(&files, VALUE) {
                Ok(said) => (said, None),
                Err(e) => (None, Some(e)),
            },
        };
        let unread = read.iter().find_map(|m| m.unread.clone()).or(failed);
        pooled.push(Mapped { of: word.clone(), file: None, said, unread });
    }
    pooled
}

/// A counter's rise over one iteration by each value of the label it is
/// read by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counted {
    /// The counter's series, its name in the bench file.
    pub series: String,
    /// The label.
    pub each: String,
    /// Each value that rose with its rise, the largest first: The value
    /// empty in a bench that redacts.
    pub rose: Vec<(String, f64)>,
    /// Each value the recording held that did not rise, in the order of
    /// their names: None of them kept in a bench that redacts.
    pub still: Vec<String>,
    /// Every rise of it summed, which a bench that redacts keeps in its
    /// prom in place of a line a value: None in a bench that names them.
    pub summed: Option<f64>,
}

impl Counted {
    /// What the counter `series`, read by the label `each`, gave over one
    /// iteration, of `told`, each of its series by its value of that label
    /// with its rise.
    pub fn of(series: &str, each: &str, told: &[(String, f64)]) -> Result<Counted, String> {
        Ok(Counted { series: series.to_string(), each: each.to_string(), rose: risen(told)?, still: still(told)?, summed: None })
    }

    /// It as a bench that redacts keeps it: Each rise under no name, no
    /// value that did not rise, and every rise summed, which is the one
    /// group the rises make once no name parts them.
    pub fn redacted(mut self) -> Result<Counted, String> {
        self.rose.iter_mut().for_each(|(name, _)| name.clear());
        self.still.clear();
        self.summed = Some(risen(&self.rose)?.first().map_or(0.0, |(_, sum)| *sum));
        Ok(self)
    }
}

/// The names in their own order and then by their sums, the largest first:
/// A sort of sublimation's leaves equal keys as it was given them, so names
/// of one sum stay in the order of the names.
const LARGEST_FIRST: [&str; 17] =
    ["--then", "sort", "--keyed", "--field", "1", "--numeric", "--delim", "\t", "--then", "sort", "--keyed", "--field", "2", "--numeric", "--desc", "--delim", "\t"];

/// Each name of `took` with what stands under it summed, by sublimation's
/// group, and what the stages `then` make of those lines, a name and its
/// sum a line. A name goes to sublimation as its place among the names in
/// their order, so it holds any byte and the first column sorts as a
/// number. A thread that finds PRISM exiting halts.
fn by_name(took: &[(String, f64)], then: &[&str]) -> Result<Vec<(String, f64)>, String> {
    let names: Vec<&str> = took.iter().map(|(name, _)| name.as_str()).collect::<BTreeSet<_>>().into_iter().collect();
    let place = |name: &str| names.binary_search(&name).unwrap_or_default();
    let lines: String = took.iter().map(|(name, amount)| format!("{}\t{amount}\n", place(name))).collect();
    let words: Vec<&str> = ["group", "1", "sum", "2", "--delim", "\t"].into_iter().chain(then.iter().copied()).collect();
    stats::lines_of(&words, &lines)?
        .iter()
        .map(|line| {
            let read = line.split_once('\t').and_then(|(at, sum)| Some((names.get(at.parse::<usize>().ok()?)?.to_string(), sum.parse::<f64>().ok()?)));
            read.ok_or_else(|| format!("{SUBLIMATION} group: its line {line:?} is no name and sum"))
        })
        .collect()
}

/// What a counter read by a label gave, of `series`, each series by its
/// value of that label with its rise: The rises summed under a value, those
/// that rose at all, the largest first.
pub fn risen(series: &[(String, f64)]) -> Result<Vec<(String, f64)>, String> {
    let then: Vec<&str> = ["--then", "where", "2 > 0", "--delim", "\t"].into_iter().chain(LARGEST_FIRST).collect();
    by_name(series, &then)
}

/// The values of that label `risen` leaves out of `series`, those whose
/// rises summed to nothing, in the order of their names: A value read at 0
/// is told apart from one the recording did not hold.
pub fn still(series: &[(String, f64)]) -> Result<Vec<String>, String> {
    let then = ["--then", "where", "2 <= 0", "--delim", "\t", "--then", "sort", "--keyed", "--field", "1", "--numeric", "--delim", "\t"];
    Ok(by_name(series, &then)?.into_iter().map(|(name, _)| name).collect())
}

/// The programs that took the most beside a timed run, of `took`, each
/// process outside PRISM by its name with its share of one CPU: A program's
/// processes summed under its name, those that took `floor` percent or more,
/// and the `most` busiest of them, the busiest first.
pub fn busiest(took: &[(String, f64)], floor: f64, most: usize) -> Result<Vec<(String, f64)>, String> {
    let (holding, most) = (format!("2 >= {floor}"), most.to_string());
    let then: Vec<&str> = ["--then", "where", &holding, "--delim", "\t"].into_iter().chain(LARGEST_FIRST).chain(["--then", "head", &most]).collect();
    by_name(took, &then)
}

/// Each counter `iterations` read by a label, over all of them together, in
/// the order they first name them: Its rises summed under each value and
/// the largest first, which in a bench that redacts is every rise under the
/// one name they are left.
pub fn pool_counted(iterations: &[Iteration]) -> Result<Vec<Counted>, String> {
    let mut pooled: Vec<Counted> = Vec::new();
    for read in iterations.iter().flat_map(|it| &it.counted) {
        if pooled.iter().any(|k| k.series == read.series) {
            continue;
        }
        let of = iterations.iter().flat_map(|it| &it.counted).filter(|k| k.series == read.series);
        let all: Vec<(String, f64)> = of.flat_map(|k| k.rose.iter().cloned()).collect();
        pooled.push(Counted { series: read.series.clone(), each: read.each.clone(), rose: risen(&all)?, ..Counted::default() });
    }
    Ok(pooled)
}

/// The iteration of `iterations` everything outside PRISM took the most of
/// a CPU during, by its place, and the last of several that took as much:
/// sublimation's sort over each one's share and its head. None where none
/// read a share.
pub fn most_disturbed(iterations: &[Iteration]) -> Result<Option<usize>, String> {
    let lines: String = iterations.iter().enumerate().filter_map(|(at, it)| Some(format!("{at}\t{}\n", it.other_work?))).collect();
    let last_first = ["sort", "--keyed", "--field", "1", "--numeric", "--desc", "--delim", "\t"];
    let most_first = ["--then", "sort", "--keyed", "--field", "2", "--numeric", "--desc", "--delim", "\t", "--then", "head", "1"];
    let words: Vec<&str> = last_first.into_iter().chain(most_first).collect();
    match stats::lines_of(&words, &lines)?.first() {
        None => Ok(None),
        Some(line) => match line.split('\t').next().and_then(|at| at.parse::<usize>().ok()) {
            Some(at) => Ok(Some(at)),
            None => Err(format!("{SUBLIMATION} sort: its line {line:?} names no iteration")),
        },
    }
}

impl Iteration {
    /// Whether it held: It ran and its readings were taken. The report's
    /// status and the prom's held both read this.
    pub fn held(&self) -> bool {
        self.failures.is_empty() && self.readings.is_some()
    }
}

/// One cell under one arm.
#[derive(Clone, Debug, Default)]
pub struct CellResult {
    pub cell: String,
    pub iterations: Vec<Iteration>,
    /// The readings over every iteration that read.
    pub pooled: Option<Readings>,
    /// Each reading that did not pool, with why: A cell with one did not
    /// hold, its iterations read or not.
    pub unpooled: Vec<String>,
    pub spread: Spread,
    /// Why it did not run.
    pub skipped: Option<String>,
    /// Its recorded draws, when its bench gives it one and the width holds
    /// one: One ahead of its timed iterations, or a draw-only cell's one an
    /// iteration.
    pub draws: Vec<Draw>,
    /// Whether it runs as its draws alone, with no timed iteration.
    pub draw_only: bool,
    /// Each field of the loaded scheduler's maps its timed iterations read,
    /// over all of them together.
    pub mapped: Vec<Mapped>,
    /// Each counter its timed iterations read by a label, over all of them
    /// together: Its rises summed under each value, the largest first.
    pub counted: Vec<Counted>,
    /// The iteration everything outside PRISM took the most of a CPU
    /// during, by its place: None where none read a share.
    pub disturbed: Option<usize>,
}

/// A cell's recorded draw: One more run of it, ahead of the timed iterations,
/// or a draw-only cell's run in one iteration, under a montauk recording.
#[derive(Clone, Debug, Default)]
pub struct Draw {
    /// How many CPUs its load ran on.
    pub load: usize,
    /// The CPU montauk had alone.
    pub drain: Option<u32>,
    /// The CPU montauk was pinned to, the draw's affinity its own.
    pub pinned: Option<u32>,
    /// Where the recording is.
    pub dir: PathBuf,
    /// Why montauk recorded nothing: None once it attached. A draw it never
    /// attached to carries nothing else.
    pub not_recorded: Option<String>,
    /// The cell's own readings over the draw's series.
    pub readings: Option<Readings>,
    /// Each status series by name, as its processes' ends read.
    pub statuses: BTreeMap<String, Vec<i64>>,
    /// The output file of each process that kept one.
    pub outputs: Vec<PathBuf>,
    /// Each of the bench's draw readings by name, None where montauk gave none.
    pub traced: Vec<(String, Option<f64>)>,
    /// Each of the bench's draw verdicts montauk gave.
    pub verdicts: Vec<Verdict>,
    /// Each of the bench's draw reports by its label, as montauk rendered it.
    pub reports: Vec<(String, String)>,
    /// What else montauk ranked busy on the box as the draw began, each
    /// program by its name with what its processes took together as a
    /// percent of one CPU, the most first: The name empty in a bench that
    /// redacts.
    pub beside: Vec<(String, f64)>,
    /// What its recording holds of the threads outside the pass holding a
    /// CPU: None where its trace takes no sched class, or montauk gave none.
    pub outside: Option<Outside>,
    /// What its recording holds of the readings served to montauk's
    /// providers, a scheduler's own among them: None where none was served.
    pub served: Vec<Served>,
    /// The package's hottest reading at the draw's start and end.
    pub thermal: [Option<f64>; 2],
    /// What it read of each field of the loaded scheduler's maps its cell
    /// names, as an iteration reads them.
    pub mapped: Vec<Mapped>,
    pub failures: Vec<String>,
    /// Whether its arm stopped holding while it ran.
    pub gone: bool,
    /// How many seconds it took, from its rest to montauk's last report of
    /// it, as an iteration's.
    pub took: Option<f64>,
}

/// The threads outside the pass that held a CPU longest through a draw:
/// Those already running as it began, none of them PRISM's own, so none is
/// of the draw's load. A thread that began inside the draw is not among
/// them, the recording telling an outside one from the load's only where it
/// traces the load. One with no run read, none unread and no event dropped
/// is of a recording that holds no switch-in, taken without the per-switch
/// detail.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outside {
    /// The longest first, one a thread.
    pub held: Vec<Held>,
    /// How many runs montauk read, of every thread the recording holds no
    /// wake of.
    pub read: u64,
    /// How many more of theirs ended in another such thread's run, which
    /// montauk closes at nothing: A longer hold may be among them.
    pub unread: u64,
    /// The events the recording dropped: Past none it reads no run, a
    /// dropped switch lengthening the run before it.
    pub dropped: u64,
}

/// One series a provider served into a draw's recording: A _total counter's
/// rise over the draw or a gauge's mean, as montauk's rows give it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Served {
    pub family: String,
    /// Its labels, in the order of their names.
    pub labels: Vec<(String, String)>,
    pub value: f64,
}

/// One thread outside the pass and the longest it held a CPU at a stretch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Held {
    /// Its name: Empty in a bench that redacts.
    pub comm: String,
    pub cpu: u32,
    pub longest_ms: f64,
    /// How many runs of it on that CPU the recording read.
    pub runs: u64,
}

/// One of montauk's verdicts on a draw, under the bench's label for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Verdict {
    pub label: String,
    /// The sentence montauk concludes its report with.
    pub said: String,
    /// montauk's class for it, where it names one.
    pub class: Option<String>,
    /// The causes montauk ranks first, as many as the bench asks for.
    pub offenders: Vec<Offender>,
}

/// One cause montauk ranks: What it is, its kind, the object it holds or
/// waits on where montauk names one, and the metric that ranked it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offender {
    pub id: String,
    pub kind: String,
    pub obj: Option<String>,
    pub metric: String,
    pub value: Option<f64>,
}

impl CellResult {
    /// Whether its timed iterations held, or it was skipped: Its draw stands
    /// apart, as the arm's own, but for a draw-only cell, whose draws are what
    /// held or did not.
    pub fn held(&self) -> bool {
        if self.skipped.is_some() {
            return true;
        }
        if self.draw_only {
            return !self.draws.is_empty() && self.draws.iter().all(Draw::held);
        }
        self.unpooled.is_empty() && !self.iterations.is_empty() && self.iterations.iter().all(Iteration::held)
    }
}

impl Draw {
    /// Whether montauk recorded it and each part of it read.
    pub fn held(&self) -> bool {
        self.not_recorded.is_none() && self.failures.is_empty()
    }
}

/// The tree a build was made of, as PRISM's record of it reads: A project's
/// old tree, the one a kept build came from or the folder a build PRISM ran
/// was given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    /// The digest of its files, which is its name.
    pub digest: String,
    /// The commit it stood on: Empty with none.
    pub commit: String,
    /// Whether it held work that commit does not.
    pub dirty: bool,
}

/// The build an arm ran: The program its command names, as it read at the
/// run's start and again at its end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Build {
    /// The program's digest.
    pub binary: String,
    /// The tree it was built from: None for a program that stands in no tree
    /// PRISM made and that PRISM ran no build of.
    pub tree: Option<Tree>,
    /// What the program answered to --version, its first line, or what the
    /// operator gave for it: None for one that gave no answer.
    pub version: Option<String>,
    /// The operator's labels on the arm alone, as --info gave them.
    pub info: Vec<(String, String)>,
}

/// As much of a digest as names a build in a line.
const SHORT: usize = 12;

impl Build {
    /// The build in a line of a report or a log.
    pub fn said(&self) -> String {
        let short = |digest: &str| digest[..digest.len().min(SHORT)].to_string();
        let binary = match &self.version {
            Some(version) => format!("{version}, binary {}", short(&self.binary)),
            None => format!("binary {}", short(&self.binary)),
        };
        let tree = self.tree.as_ref().map_or_else(String::new, |tree| {
            let commit = if tree.commit.is_empty() { "no commit".to_string() } else { short(&tree.commit) };
            let dirty = if tree.dirty { ", with work not committed" } else { "" };
            format!(", of the tree {} at {commit}{dirty}", short(&tree.digest))
        });
        let info: String = self.info.iter().map(|(name, value)| format!(", {name}={value}")).collect();
        format!("{binary}{tree}{info}")
    }
}

/// One arm at one width.
#[derive(Clone, Debug, Default)]
pub struct ArmResult {
    /// The scheduler the kernel named, eevdf for none.
    pub scheduler: String,
    pub mode: Option<String>,
    pub cores: usize,
    /// The build it ran: None for an arm that loads nothing, and for a
    /// program that did not read the same at the run's two ends.
    pub build: Option<Build>,
    /// Why it did not come up: None when it ran.
    pub not_up: Option<String>,
    /// The earlier width it did not come up at, which keeps it out of the run
    /// at this one: It ran nothing here.
    pub not_up_at: Option<usize>,
    /// Why it stopped holding: None when it held.
    pub ejected: Option<String>,
    /// The package's hottest reading at the arm's start and end.
    pub thermal: [Option<f64>; 2],
    /// The kernel's sched_ext event counters at the arm's stop.
    pub events: Vec<(String, u64)>,
    pub cells: Vec<CellResult>,
    /// Each load of its scheduler, in the order they ran: None for EEVDF.
    pub loads: Vec<Load>,
    /// Each turn it took, in the order they ran.
    pub turns: Vec<Turn>,
}

/// One turn of an arm, from its start to its stop: Every iteration when the
/// arms run one after another, and one iteration when the bench rotates
/// them. What it read is the turn's own, so an iteration's metrics carry it
/// once, in the iteration it ended in.
#[derive(Clone, Debug, Default)]
pub struct Turn {
    /// The last iteration it ran.
    pub after: usize,
    /// The package's hottest reading at its start and end.
    pub thermal: [Option<f64>; 2],
    /// The kernel's sched_ext event counters at its stop.
    pub events: Vec<(String, u64)>,
}

/// One load of an arm's scheduler, as its stop left it.
#[derive(Clone, Debug, Default)]
pub struct Load {
    /// The last iteration it ran.
    pub after: usize,
    pub pid: u32,
    /// The file of the scheduler's output.
    pub output: PathBuf,
    /// How its process ended.
    pub ended: String,
    /// Why it did not hold at its stop: The kernel's log of the stop, and as
    /// the bench's [arm] grades it, the exit, the lines its output's scan
    /// flagged and the process the load ran under.
    pub failures: Vec<String>,
    /// How many lines the scan flagged.
    pub flagged: usize,
    /// The first and last lines of its output the bench shows, and how many
    /// lie between them.
    pub head: Vec<String>,
    pub between: usize,
    pub tail: Vec<String>,
}

impl Load {
    pub fn held(&self) -> bool {
        self.failures.is_empty()
    }
}

impl ArmResult {
    /// The arm as reports and metrics name it: The scheduler, with its mode.
    pub fn label(&self) -> String {
        label(&self.scheduler, self.mode.as_deref())
    }

    /// Whether it ran at this width: It came up here, and no earlier width
    /// put it out of the run.
    pub fn ran(&self) -> bool {
        self.not_up.is_none() && self.not_up_at.is_none()
    }

    /// What keeps it out of the run at this width, in the words the log and
    /// the report both print.
    pub fn out_of_run(&self) -> Option<String> {
        self.not_up_at.map(|at| format!("out of the run, it did not come up at {at} cores"))
    }

    /// Whether every part of it held: Its load, each cell's timed iterations,
    /// each cell's draw and each load's stop.
    pub fn held(&self) -> bool {
        self.ran()
            && self.ejected.is_none()
            && self.cells.iter().all(|c| c.held() && c.draws.iter().all(Draw::held))
            && self.loads.iter().all(Load::held)
    }

    pub fn cell(&self, name: &str) -> Option<&CellResult> {
        self.cells.iter().find(|c| c.cell == name)
    }
}

pub fn label(scheduler: &str, mode: Option<&str>) -> String {
    match mode {
        Some(m) => format!("{scheduler} ({m})"),
        None => scheduler.to_string(),
    }
}

/// The statistic `v` as `r` derives it: Times its scale over its `per`
/// reading's value among `earlier`, or, inverted, its scale times that value
/// over the statistic. Over a value missing or zero it is missing.
fn derive(r: &Reading, v: Value, earlier: &Readings) -> Value {
    let Value::Num(x) = v else { return v };
    let per = match &r.per {
        Some(per) => match earlier.iter().find(|(n, _)| n == per).and_then(|(_, v)| v.num()) {
            Some(d) if d != 0.0 => d,
            _ => return Value::Missing,
        },
        None => 1.0,
    };
    let scale = r.scale.unwrap_or(1.0);
    match r.invert {
        true if x == 0.0 => Value::Missing,
        true => Value::Num(scale * per / x),
        false => Value::Num(x * scale / per),
    }
}

/// What one iteration of a cell read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Taken {
    pub readings: Readings,
    /// Each reading under its floor or over its ceiling, in words: Any of
    /// them fails the iteration, which keeps what it read.
    pub past: Vec<String>,
}

/// Each of `cell`'s readings over one iteration's series, and each that
/// stands past its floor or its ceiling, the reading in its own digits and
/// unit. Refused, with nothing kept, when a reading cannot be taken or one
/// that voids its run stands past its gate.
pub fn take_readings(cell: &Cell, series: &BTreeMap<String, Vec<PathBuf>>, edges: &[f64]) -> Result<Taken, Vec<String>> {
    let mut readings = Vec::with_capacity(cell.readings.len());
    let mut failures = Vec::new();
    let mut void = false;
    for r in &cell.readings {
        let files = series.get(&r.of).map_or(&[][..], Vec::as_slice);
        match stats::read(r, files, edges) {
            Ok(v) => {
                let v = derive(r, v, &readings);
                let said = |x: f64| format!("{x:.digits$}{}", r.unit, digits = r.digits);
                let before = failures.len();
                match (r.at_least, &v) {
                    (Some(floor), Value::Num(x)) if *x < floor => {
                        failures.push(format!("{}: {} is under its floor of {floor}{}", r.name, said(*x), r.unit));
                    }
                    (Some(floor), Value::Missing) => failures.push(format!("{}: read nothing, and its floor is {floor}{}", r.name, r.unit)),
                    _ => {}
                }
                match (r.at_most, &v) {
                    (Some(ceiling), Value::Num(x)) if *x > ceiling => {
                        failures.push(format!("{}: {} is over its ceiling of {ceiling}{}", r.name, said(*x), r.unit));
                    }
                    (Some(ceiling), Value::Missing) => failures.push(format!("{}: read nothing, and its ceiling is {ceiling}{}", r.name, r.unit)),
                    _ => {}
                }
                void |= r.void && failures.len() > before;
                readings.push((r.name.clone(), v));
            }
            Err(e) => {
                failures.push(format!("{}: {e}", r.name));
                void = true;
            }
        }
    }
    if void { Err(failures) } else { Ok(Taken { readings, past: failures }) }
}

/// Each of `cell`'s readings over every iteration that read, one past a
/// floor or a ceiling among them: A series reading over their files
/// together, a mean reading as the mean of their own values, written to
/// `dir` for sublimation to read, with its spread.
pub fn pool(
    cell: &Cell,
    iterations: &[Iteration],
    edges: &[f64],
    dir: &Path,
    owner: Option<&User>,
) -> Result<(Readings, Spread), Vec<String>> {
    let read: Vec<&Iteration> = iterations.iter().filter(|i| i.readings.is_some()).collect();
    let mut readings = Vec::with_capacity(cell.readings.len());
    let mut spread = Spread::new();
    let mut failures = Vec::new();
    for (k, r) in cell.readings.iter().enumerate() {
        let value = match r.pool {
            Pool::Series => {
                let files: Vec<PathBuf> =
                    read.iter().flat_map(|i| i.series.get(&r.of).into_iter().flatten().cloned()).collect();
                stats::read(r, &files, edges).map(|v| derive(r, v, &readings))
            }
            Pool::Mean => {
                let values: Vec<f64> =
                    read.iter().filter_map(|i| i.readings.as_ref().and_then(|rs| rs[k].1.num())).collect();
                if values.is_empty() {
                    Ok(Value::Missing)
                } else {
                    let file = dir.join(format!("{}-iterations.txt", r.name));
                    let text: String = values.iter().map(|v| format!("{v}\n")).collect();
                    let _ = std::fs::remove_file(&file);
                    let written = user::new_file(&file, owner)
                        .and_then(|mut f| f.write_all(text.as_bytes()))
                        .map_err(|e| format!("{}: {e}", file.display()));
                    written.and_then(|()| stats::mean_and_spread(&file)).map(|said| match said {
                        Some((mean, sd)) => {
                            spread.extend(sd.map(|sd| (r.name.clone(), sd)));
                            Value::Num(mean)
                        }
                        None => Value::Missing,
                    })
                }
            }
        };
        match value {
            Ok(v) => readings.push((r.name.clone(), v)),
            Err(e) => failures.push(format!("{}: {e}", r.name)),
        }
    }
    if failures.is_empty() { Ok((readings, spread)) } else { Err(failures) }
}
