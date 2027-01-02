//! A bench file: Its cells, each spelled out as background workers and
//! phases of processes, and the readings taken from what those print.

use std::collections::{BTreeMap, BTreeSet};

use prism_core::montauk::{INTERSECT, JSON, SELECT, STATS, SUBTRACT};
use prism_core::tools::identifier;
use serde::Deserialize;

/// What a process's words may name beside {cpu} and {cpus}: What the
/// command line gives a run.
pub const VARIABLES: [&str; 3] = ["cmd", "clean_cmd", "duration"];

/// The variable a phase's seconds may name: --duration's seconds.
pub const DURATION: &str = "duration";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bench {
    /// Its metrics are prism_NAME_* and its files prism-NAME-*.
    pub name: String,
    /// The report's heading.
    pub title: String,
    /// Whose work the bench stands on, in one sentence: Its run says it as
    /// it starts, and its plan and its report under their headings.
    #[serde(default)]
    pub credit: Option<String>,
    #[serde(default = "one")]
    pub iterations: usize,
    #[serde(default)]
    pub widths: Widths,
    /// How the iterations meet the field's loads.
    #[serde(default)]
    pub order: Order,
    /// Seconds a loaded scheduler settles before the first cell runs.
    #[serde(default = "five")]
    pub settle: f64,
    /// The bucket edges every `hist` reading counts at, ascending.
    #[serde(default)]
    pub hist_edges: Vec<f64>,
    /// What a cell's table puts in its columns.
    #[serde(default)]
    pub columns: Columns,
    /// Numbers scaled from the width, each a word's {NAME}.
    #[serde(default, rename = "scaled")]
    pub scaled: Vec<Number>,
    /// A process run before the first arm loads and again once the last is
    /// down, on EEVDF: The KEY=VALUE lines its first run prints of `gives`
    /// are each a word's {KEY}.
    #[serde(default)]
    pub calibrate: Option<Calibrate>,
    /// A silent PipeWire stream PRISM plays for the whole run.
    #[serde(default)]
    pub stream: Option<Stream>,
    /// Readings every cell takes ahead of its own: A parse moves them into
    /// each cell, so none is left here.
    #[serde(default, rename = "reading")]
    pub readings: Vec<Reading>,
    /// Counters every cell reads ahead of its own, moved as the readings are.
    #[serde(default, rename = "counter")]
    pub counters: Vec<Counter>,
    #[serde(default, rename = "cell")]
    pub cells: Vec<Cell>,
    /// What every recorded draw reads from montauk's reading of its capture.
    #[serde(default, rename = "draw_reading")]
    pub draw_readings: Vec<DrawReading>,
    /// The verdicts of montauk's a recorded draw prints, as montauk words them.
    #[serde(default, rename = "draw_verdict")]
    pub draw_verdicts: Vec<DrawVerdict>,
    /// The reports of montauk's a recorded draw prints whole, as montauk
    /// renders them.
    #[serde(default, rename = "draw_report")]
    pub draw_reports: Vec<DrawReport>,
    /// Every read of a recorded draw names each process by montauk's hash of
    /// its name, as its --redact does, and the report names none PRISM reads
    /// itself: A report its user may send on.
    #[serde(default)]
    pub redact: bool,
    /// On a box without montauk, or with one behind its repo, the run offers
    /// to install it before it starts, from a clone of the repo through
    /// montauk's own installer, and asks up front whether it stays after.
    #[serde(default)]
    pub install_montauk: bool,
    /// The comparison each width's report leads its cells with.
    #[serde(default)]
    pub comparison: Option<Comparison>,
    /// How each load of an arm is made, stopped and graded beside its cells.
    #[serde(default)]
    pub arm: Option<Arm>,
}

/// How each load of an arm is made, stopped and graded beside its cells.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Arm {
    /// A process each load runs under: Started as root before the scheduler
    /// loads, {cpus} in its words the width, and stopped at the arm's stop
    /// when it still runs. An exit of its own but 0 fails the load.
    #[serde(default)]
    pub under: Option<Vec<String>>,
    /// Seconds from the scheduler's start to its stop, its load inside them
    /// as a timeout counts them: The cells run in them, and the stop comes
    /// once they have ended and the hold has passed. Given, the bench may run
    /// no cell.
    #[serde(default)]
    pub hold: Option<f64>,
    /// The signal a stop sends the scheduler's group.
    #[serde(default)]
    pub stop: StopSignal,
    /// Seconds a stop waits on its signal before SIGKILL: 3 unset.
    #[serde(default)]
    pub bound: Option<f64>,
    /// The exit statuses a stop accepts from a scheduler its signal ended.
    /// Given, EEVDF is no arm of the bench, as it loads nothing to stop.
    #[serde(default)]
    pub exit: Option<Vec<i32>>,
    /// The lines of the scheduler's output that fail its load.
    #[serde(default)]
    pub scan: Option<Scan>,
    /// How many lines of its output the report shows from its start and
    /// from its end.
    #[serde(default)]
    pub head: usize,
    #[serde(default)]
    pub tail: usize,
}

impl Arm {
    /// Whether the bench reads the scheduler's output: Its stderr then joins
    /// its stdout, its output one file in the order it was written.
    pub fn reads_output(&self) -> bool {
        self.scan.is_some() || self.head > 0 || self.tail > 0
    }

    /// The seconds a stop waits on its signal: 3 unset, as any load's.
    pub fn bound_s(&self) -> f64 {
        self.bound.unwrap_or(3.0)
    }

    fn check(&self) -> Result<(), String> {
        if let Some(under) = &self.under {
            if under.first().is_none_or(String::is_empty) {
                return Err("under names no command".into());
            }
            for word in under {
                if let Some(name) = placeholders(word).map_err(|e| format!("under: {e}"))?.into_iter().find(|n| *n != "cpus") {
                    return Err(format!("under: '{word}' names {{{name}}}, and its words take {{cpus}} alone"));
                }
            }
        }
        if self.hold.is_some_and(|h| !positive(h) || h > 86400.0) {
            return Err("hold: above 0 and at most 86400 seconds".into());
        }
        if self.bound.is_some_and(|b| !positive(b) || b > 600.0) {
            return Err("bound: above 0 and at most 600 seconds".into());
        }
        if let Some(exit) = &self.exit
            && (exit.is_empty() || exit.iter().any(|c| !(0..=255).contains(c)))
        {
            return Err("exit: one or more exit statuses, each from 0 to 255".into());
        }
        if let Some(s) = &self.scan {
            if s.fail.is_empty() && s.any_case.is_empty() {
                return Err("scan: fail or any_case names a pattern".into());
            }
            if s.fail.iter().chain(&s.any_case).chain(&s.except).any(|p| p.is_empty() || p.contains('\n')) {
                return Err("scan: each pattern one line of at least one character".into());
            }
        }
        if self.head > 1000 || self.tail > 1000 {
            return Err("head and tail: at most 1000 lines each".into());
        }
        Ok(())
    }
}

/// The signal that stops an arm's scheduler.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum StopSignal {
    #[default]
    #[serde(rename = "SIGINT")]
    Int,
    #[serde(rename = "SIGTERM")]
    Term,
}

impl StopSignal {
    pub fn number(self) -> i32 {
        match self {
            StopSignal::Int => prism_core::SIGINT,
            StopSignal::Term => prism_core::SIGTERM,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            StopSignal::Int => "SIGINT",
            StopSignal::Term => "SIGTERM",
        }
    }
}

/// A line of the scheduler's output fails its load when it holds one of
/// `fail` as spelled or one of `any_case` in any case, unless it holds one
/// of `except` in any case: Each pattern a literal.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scan {
    #[serde(default)]
    pub fail: Vec<String>,
    #[serde(default)]
    pub any_case: Vec<String>,
    #[serde(default)]
    pub except: Vec<String>,
}

fn one() -> usize {
    1
}

fn five() -> f64 {
    5.0
}

/// The widths a bench runs at: `sweep` is each power of two from 2 to 64
/// the box holds and the box's own count, `max` the box's count alone.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Widths {
    Named(String),
    List(Vec<usize>),
}

impl Default for Widths {
    fn default() -> Widths {
        Widths::Named("sweep".into())
    }
}

/// How a run's iterations meet the field's loads.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// One load of each arm runs every iteration of every cell.
    #[default]
    Arm,
    /// An iteration is a pass over the field, each arm loaded once in it to
    /// run each cell once, the arms' order turned by one each pass: Every
    /// arm takes every place as often as every other.
    Rotate,
}

/// What a cell's table puts in its columns.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Columns {
    /// A column a reading and a row an arm.
    #[default]
    Readings,
    /// A column an arm and a row a reading, for cells of many readings.
    Arms,
}

/// A number scaled from the width as copies are, `plus` added before the
/// bounds hold it: {NAME} in any word.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Number {
    pub name: String,
    pub per_cpu: f64,
    #[serde(default)]
    pub plus: f64,
    #[serde(default)]
    pub at_least: Option<usize>,
    #[serde(default)]
    pub at_most: Option<usize>,
}

impl Number {
    pub fn value(&self, cpus: usize) -> usize {
        Scaled { per_cpu: self.per_cpu, plus: self.plus, at_least: self.at_least, at_most: self.at_most }.count(cpus)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Calibrate {
    /// The command: Its first word a workload PRISM carries, a path or a
    /// program on PATH, and no word a placeholder.
    pub run: Vec<String>,
    /// The keys of its KEY=VALUE lines that become variables.
    pub gives: Vec<String>,
    /// How far a value of the closing run may stand from the opening's, as
    /// a share of it, before PRISM warns.
    #[serde(default)]
    pub drift: Option<f64>,
}

/// The silent stream: pw-cat playing zeros into the invoking user's PipeWire
/// session, as that user, from before the first arm loads until the last is
/// down.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    /// The PipeWire node it plays as.
    pub node: String,
}

/// A montauk metric family over one timed run, which then runs under a
/// montauk recording of its own: What montauk's rows read of the
/// recording's scrapes, a _total counter's rise, summed over the
/// series whose labels hold every one given, or any other gauge's mean, of
/// the one series they hold. With `each` it is that rise by every value of
/// one label, a line under the cell's table.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counter {
    /// The series its one value joins.
    pub series: String,
    /// The montauk metric family: A _total counter, read as its rise, or a
    /// gauge, read as its mean.
    pub family: String,
    /// The labels its series hold: A value {SERIES.LABEL} is that label of
    /// the first series an earlier counter of the cell read.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Read only while the bench's stream plays.
    #[serde(default)]
    pub stream: bool,
    /// A label its series are told apart by: The counter's rise is summed
    /// under each value of it and each that rose is named by that value in
    /// a line under the cell's table. It joins no series, so no reading is
    /// of it.
    #[serde(default)]
    pub each: Option<String>,
    /// What that line is headed, with `each`.
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cell {
    pub name: String,
    pub title: String,
    /// The cell this one is like: What that cell says and this one does
    /// not is this one's too.
    #[serde(default)]
    pub like: Option<String>,
    /// A variable the cell runs only with.
    #[serde(default)]
    pub needs: Option<String>,
    /// Run only when --cells names it.
    #[serde(default)]
    pub opt_in: bool,
    /// The fewest CPUs it runs at: Narrower, it is skipped.
    #[serde(default)]
    pub least_width: Option<usize>,
    /// Seconds the box rests, nothing of the cell's running, before its
    /// workers start: Ahead of the montauk recording of its run, so neither
    /// a counter nor a capture holds the rest.
    #[serde(default)]
    pub rest: Option<f64>,
    /// The cell runs as its recorded draws alone, one an iteration, with no
    /// timed iteration, so --no-trace skips it.
    #[serde(default)]
    pub draw_only: bool,
    /// One run of the cell that nothing reads goes ahead of the first other
    /// run of it in a pass, so the first timed one reads the caches every
    /// later one reads.
    #[serde(default)]
    pub primed: bool,
    /// The cpufreq governor every CPU runs each run of the cell under, its
    /// draw's included, each CPU's own put back after.
    #[serde(default)]
    pub governor: Option<String>,
    /// Workers up from before the first phase until after the last.
    #[serde(default)]
    pub background: Vec<Proc>,
    #[serde(default, rename = "phase")]
    pub phases: Vec<Phase>,
    #[serde(default, rename = "reading")]
    pub readings: Vec<Reading>,
    #[serde(default, rename = "counter")]
    pub counters: Vec<Counter>,
    /// The cell's recorded draw, which --no-trace leaves out.
    #[serde(default)]
    pub trace: Option<Trace>,
    /// Fields of the loaded scheduler's BPF maps, read from outside it once
    /// a second over each timed run of the cell and each recorded draw:
    /// Each MAP, for a value that is one whole number, or MAP.FIELD, as the
    /// scheduler's source names them. An arm that loads no scheduler reads
    /// none.
    #[serde(default)]
    pub maps: Vec<String>,
}

/// A recorded draw: One more run of the cell, ahead of its timed iterations,
/// or a draw-only cell's run each iteration, under a montauk recording, its
/// readings reported apart from theirs.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trace {
    /// The process trees montauk traces, by name, comma-separated:
    /// {scheduler} is the arm's scheduler process, left out for EEVDF, and
    /// {program:VAR} the process VAR's shell command runs first, as the
    /// kernel names it.
    pub pattern: String,
    /// The event classes montauk captures: Every class but syscall unset.
    #[serde(default)]
    pub classes: Option<String>,
    /// montauk's per-switch scheduler-decision stream.
    #[serde(default)]
    pub sched_detail: bool,
    /// The montauk probe sets the recording arms.
    #[serde(default)]
    pub probes: Vec<String>,
    /// The syscalls montauk records a record a call of, by name or number,
    /// comma-separated.
    #[serde(default)]
    pub syscalls: Option<String>,
    /// montauk alone on the width's last CPU and the draw on the rest, so the
    /// recording keeps up under a load that saturates the CPUs it has.
    #[serde(default)]
    pub drain: bool,
    /// montauk on the width's last CPU and the draw where its own affinity
    /// puts it: The arm under test places no montauk beside what it
    /// measures, and a command that pins itself keeps its CPUs.
    #[serde(default)]
    pub pinned: bool,
    /// The series whose process a per-process reading narrows to.
    #[serde(default)]
    pub pid: Option<String>,
    /// The text a per-process reading narrows to by thread name, in place of
    /// pid: Every thread whose name held it when each event fired, and for a
    /// query every task that renamed itself to a name holding it.
    #[serde(default)]
    pub comm: Option<String>,
}

/// One number of a recorded draw, read from montauk's reading of its capture.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawReading {
    /// Its metric is prism_BENCH_recorded_NAME, the cell a label.
    pub name: String,
    /// The report's row.
    pub label: String,
    /// The montauk report its gauge is in.
    #[serde(default)]
    pub report: Option<String>,
    #[serde(default)]
    pub gauge: Option<String>,
    /// The gauge's labels exactly as montauk writes them: quantile="0.99".
    #[serde(default)]
    pub labels: String,
    /// A number of the capture's own header, in place of report and gauge.
    #[serde(default)]
    pub capture: Option<String>,
    /// montauk's query over the capture, its words as montauk takes them, in
    /// place of report and gauge: The reading is `stat` of its pooled
    /// measure.
    #[serde(default)]
    pub query: Vec<String>,
    /// The query's statistic as montauk's --stats names it: n, sum, min,
    /// max, mean, age or pNN.
    #[serde(default)]
    pub stat: Option<String>,
    /// The factor a unit takes: 1 unset.
    #[serde(default)]
    pub scale: Option<f64>,
    /// Read with montauk narrowed to the draw's pid process or comm threads.
    #[serde(default)]
    pub per_pid: bool,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub digits: usize,
    #[serde(default)]
    pub help: String,
}

/// A montauk report's verdict, printed under a recorded draw's table with
/// the class montauk gives it.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawVerdict {
    pub label: String,
    pub report: String,
    /// Read with montauk narrowed to the draw's pid process or comm threads.
    #[serde(default)]
    pub per_pid: bool,
    /// How many of the causes montauk ranks print beside it, most first.
    #[serde(default)]
    pub offenders: usize,
    /// The montauk probe sets its report reads: It stands only under a draw
    /// whose recording armed each, montauk's verdict over a capture without
    /// them being that nothing was found where nothing was measured.
    #[serde(default)]
    pub probes: Vec<String>,
}

impl DrawVerdict {
    /// Whether a draw recorded as `trace` asks can carry it.
    pub fn stands_under(&self, trace: &Trace) -> bool {
        self.probes.iter().all(|p| trace.probes.contains(p))
    }
}

/// A montauk report over the whole capture, or montauk's digest of the whole
/// recording, printed under a recorded draw's table as montauk renders it.
/// A draw whose run failed prints it too, the evidence of what failed.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawReport {
    pub label: String,
    #[serde(default)]
    pub report: Option<String>,
    /// montauk's digest of the draw's recording directory, every report over
    /// its events beside what its scrapes and markers say, in place of a
    /// report.
    #[serde(default)]
    pub digest: bool,
}

/// The comparison a report leads each width's cells with: One reading of
/// every recorded draw under the field's first arm against each other arm's,
/// lower the better, and what the other's stands at against it only where
/// the two captures kept a like share of their events.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Comparison {
    /// The draw_reading compared.
    pub reading: String,
    /// The draw_reading each capture's completeness is read by.
    pub completeness: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Phase {
    pub name: String,
    /// A variable the phase runs only with.
    #[serde(default)]
    pub needs: Option<String>,
    /// The least the phase lasts: It ends once this has passed and every
    /// process it waits for has ended.
    #[serde(default)]
    pub seconds: Option<Seconds>,
    /// Its processes: None makes it a pause of its seconds.
    #[serde(default, rename = "proc")]
    pub procs: Vec<Proc>,
}

/// How long a phase lasts at least: Its seconds, or "{duration}", the
/// seconds --duration gives.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Seconds {
    Fixed(f64),
    Given(String),
}

impl Seconds {
    pub fn fixed(&self) -> Option<f64> {
        match self {
            Seconds::Fixed(s) => Some(*s),
            Seconds::Given(_) => None,
        }
    }

    /// The variable it names, as {NAME}.
    pub fn variable(&self) -> Option<&str> {
        match self {
            Seconds::Fixed(_) => None,
            Seconds::Given(word) => word.strip_prefix('{').and_then(|w| w.strip_suffix('}')),
        }
    }

    /// Its seconds under `vars`: Its own, or the value of the variable it
    /// names, None where the run gives none.
    pub fn given(&self, vars: &[(String, String)]) -> Option<f64> {
        match self.variable() {
            Some(name) => vars.iter().find(|(k, _)| k == name).and_then(|(_, v)| v.parse().ok()),
            None => self.fixed(),
        }
    }
}

/// Whether `vars` gives the variable `needs` names, where it names one.
pub fn gives(vars: &[(String, String)], needs: &Option<String>) -> bool {
    needs.as_ref().is_none_or(|v| vars.iter().any(|(k, _)| k == v))
}

/// Why a width is too narrow for a draw that leaves montauk a CPU alone.
pub const NARROW: &str = "a draw takes two CPUs for its load and one for montauk";

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proc {
    /// The command: Its first word a workload PRISM carries, a path or a
    /// program on PATH, and any word may hold {cpu}, {cpus}, a variable, a
    /// scaled number, a calibration's key or {series:NAME}, the path of a
    /// file the process writes one number a line into for series NAME.
    pub run: Vec<String>,
    /// The command the cell's recorded draw runs in place of `run`: Its
    /// words take what run's take, and name no series file run does not.
    #[serde(default)]
    pub draw: Option<Vec<String>>,
    #[serde(default)]
    pub copies: Copies,
    /// One copy on each CPU of the width, {cpu} its number.
    #[serde(default)]
    pub each_cpu: bool,
    /// With each_cpu, how many of the width's CPUs its copies take, its
    /// first ones, counted as copies are: Every CPU unset.
    #[serde(default)]
    pub first_cpus: Option<Copies>,
    /// Seconds into the phase it starts.
    #[serde(default)]
    pub at: f64,
    /// PRISM stops it when the phase ends; otherwise the phase waits for it
    /// to end.
    #[serde(default)]
    pub stop: bool,
    /// The signal a stop sends its process group, SIGKILL 5s on: SIGINT
    /// unless given, which a process that measures takes as its cue to print
    /// what it has.
    #[serde(default)]
    pub signal: StopSignal,
    /// Seconds into the phase PRISM stops it, when the phase has not ended
    /// first.
    #[serde(default)]
    pub until: Option<f64>,
    /// Seconds a process the phase waits for may run before it is stopped
    /// and the cell fails, or "{duration}", the seconds --duration gives:
    /// No timeout without them.
    #[serde(default)]
    pub timeout: Option<Seconds>,
    /// The series its end adds one value to: Its exit status, or the signal
    /// that ended it negated. Its end then fails no cell, whatever it is,
    /// its stop at its timeout included.
    #[serde(default)]
    pub status: Option<String>,
    /// Its stdout and stderr in one file of the phase's, in the order
    /// written, kept with the iteration.
    #[serde(default)]
    pub output: bool,
    /// The series its stdout adds to, one number a line.
    #[serde(default)]
    pub series: Option<String>,
    /// The keys of the KEY=VALUE lines its stdout prints, each line adding
    /// its VALUE to the series KEY.
    #[serde(default)]
    pub summary: Vec<String>,
    /// The series its copies' span adds one value to: Seconds from the
    /// first start to the last end.
    #[serde(default)]
    pub span: Option<String>,
    /// The series each of its copies adds one value to: The seconds of CPU
    /// time it and whatever it started took, as the kernel charged them. What
    /// a worker of the cell's background took counts over each phase that
    /// gives a series, so over no warmup.
    #[serde(default)]
    pub cpu_time: Option<String>,
    /// Run as the invoking user rather than root.
    #[serde(default)]
    pub as_user: bool,
}

/// How many copies of a process run: A number, or a share of the width's
/// CPUs, rounded down and held between its bounds.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Copies {
    Fixed(usize),
    Scaled(Scaled),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scaled {
    pub per_cpu: f64,
    #[serde(default)]
    pub plus: f64,
    #[serde(default)]
    pub at_least: Option<usize>,
    #[serde(default)]
    pub at_most: Option<usize>,
}

impl Scaled {
    pub fn count(&self, cpus: usize) -> usize {
        let mut n = (self.per_cpu * cpus as f64 + self.plus).floor().max(0.0) as usize;
        if let Some(lo) = self.at_least {
            n = n.max(lo);
        }
        if let Some(hi) = self.at_most {
            n = n.min(hi);
        }
        n
    }
}

impl Default for Copies {
    fn default() -> Copies {
        Copies::Fixed(1)
    }
}

impl Copies {
    pub fn count(&self, cpus: usize) -> usize {
        match self {
            Copies::Fixed(n) => *n,
            Copies::Scaled(s) => s.count(cpus),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    /// Its metric is prism_BENCH_NAME, the cell a label: One name is one
    /// metric across the cells.
    pub name: String,
    /// The report's column header: None keeps it out of the table.
    #[serde(default)]
    pub label: Option<String>,
    /// The series it reads.
    pub of: String,
    pub stat: Stat,
    /// The quantile's q, from 0 to 1.
    #[serde(default)]
    pub q: Option<f64>,
    /// The threshold `above` and `share_above` count past, and the value
    /// `equal` counts.
    #[serde(default)]
    pub over: Option<f64>,
    /// Another reading of the cell, earlier in its order, the statistic is
    /// taken per: The value is the statistic times `scale` over it.
    #[serde(default)]
    pub per: Option<String>,
    /// The value is `scale` times `per`'s value over the statistic: Frames
    /// a second from a frame's time.
    #[serde(default)]
    pub invert: bool,
    /// Another reading of the cell, earlier in its order, the report writes
    /// it out of: 3/4 for three of four.
    #[serde(default)]
    pub out_of: Option<String>,
    /// The factor a unit takes: 1 unset.
    #[serde(default)]
    pub scale: Option<f64>,
    /// The least value an iteration may read: One under it, or that reads
    /// nothing, fails, and keeps what it read.
    #[serde(default)]
    pub at_least: Option<f64>,
    /// The most an iteration may read, failing as at_least does past it.
    #[serde(default)]
    pub at_most: Option<f64>,
    /// An iteration past this reading's floor or ceiling read nothing it can
    /// keep, as a run of too few frames did: It fails with no reading, so
    /// the pool leaves it out.
    #[serde(default)]
    pub void: bool,
    #[serde(default)]
    pub pool: Pool,
    /// The unit the report writes after the value.
    #[serde(default)]
    pub unit: String,
    /// The decimals the report writes.
    #[serde(default)]
    pub digits: usize,
    #[serde(default)]
    pub better: Better,
    /// The metric's HELP line.
    #[serde(default)]
    pub help: String,
}

/// Each statistic, and the sublimation verb it is.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stat {
    /// `count`.
    Count,
    /// `quantile Q --nearest`, the nearest-rank order statistic.
    Quantile,
    Min,
    Max,
    Mean,
    Sum,
    /// `stdev`, the sample (n-1) standard deviation.
    Stdev,
    /// `where '1 > OVER' --then count`.
    Above,
    /// `above` over `count`.
    ShareAbove,
    /// `where '1 == OVER' --then count`: The values equal to `over`.
    Equal,
    /// `where '1 <= EDGE' --then count` at each edge, with `count` and `sum`.
    Hist,
    /// `where '1 >= Q'S QUANTILE' --then mean`: The mean of the values at or
    /// past the quantile.
    TailMean,
}

/// How a reading reads over every iteration of a run.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Pool {
    /// The statistic over every iteration's series together.
    #[default]
    Series,
    /// The mean of the iterations' own readings.
    Mean,
}

/// Which way a reading improves.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Better {
    Lower,
    Higher,
    #[default]
    None,
}

impl Better {
    pub fn name(self) -> &'static str {
        match self {
            Better::Lower => "lower",
            Better::Higher => "higher",
            Better::None => "none",
        }
    }
}

/// A bench file read and checked, each cell holding the bench's readings and
/// counters ahead of its own.
pub fn parse(text: &str) -> Result<Bench, String> {
    let mut bench: Bench = toml::from_str(text).map_err(|e| e.to_string().trim_end().to_string())?;
    liken(&mut bench.cells)?;
    let (readings, counters) = (std::mem::take(&mut bench.readings), std::mem::take(&mut bench.counters));
    for cell in &mut bench.cells {
        cell.readings.splice(0..0, readings.iter().cloned());
        cell.counters.splice(0..0, counters.iter().cloned());
    }
    bench.check()?;
    Ok(bench)
}

/// Each cell that is like another given what that one says and it does
/// not: Its workers, phases, readings, counters, recorded draw and the
/// rest, each whole. A flag the other sets is set, so no cell takes a word
/// of the other's away.
fn liken(cells: &mut [Cell]) -> Result<(), String> {
    fn or_theirs<T>(own: &mut Vec<T>, theirs: Vec<T>) {
        if own.is_empty() {
            *own = theirs;
        }
    }
    for i in 0..cells.len() {
        let Some(name) = cells[i].like.clone() else { continue };
        let from = match cells.iter().find(|c| c.name == name) {
            Some(c) if c.like.is_none() => c.clone(),
            Some(_) => return Err(format!("cell '{}': like '{name}', which is like another itself: A cell is like one that says itself whole", cells[i].name)),
            None => return Err(format!("cell '{}': like '{name}': the file holds no cell of that name", cells[i].name)),
        };
        let cell = &mut cells[i];
        cell.needs = cell.needs.take().or(from.needs);
        cell.least_width = cell.least_width.or(from.least_width);
        cell.rest = cell.rest.or(from.rest);
        cell.governor = cell.governor.take().or(from.governor);
        cell.trace = cell.trace.take().or(from.trace);
        (cell.opt_in, cell.draw_only, cell.primed) = (cell.opt_in || from.opt_in, cell.draw_only || from.draw_only, cell.primed || from.primed);
        or_theirs(&mut cell.background, from.background);
        or_theirs(&mut cell.phases, from.phases);
        or_theirs(&mut cell.readings, from.readings);
        or_theirs(&mut cell.counters, from.counters);
        or_theirs(&mut cell.maps, from.maps);
    }
    Ok(())
}

fn positive(x: f64) -> bool {
    x.is_finite() && x > 0.0
}

/// The metrics a prom holds beside the readings, each prism_BENCH_NAME, as
/// report::prom writes them; a recorded draw's are all prism_BENCH_recorded_*.
const OWN_METRICS: [&str; 14] = [
    "info",
    "timestamp_seconds",
    "cpu_max_c",
    "scx_event",
    "held",
    "survived",
    "recorded",
    "stop_held",
    "output_flagged",
    "other_work_pct",
    "took_s",
    "counted",
    "served",
    "map",
];

/// The samples a histogram writes under names of its own.
const HIST_SAMPLES: [&str; 3] = ["_bucket", "_sum", "_count"];


fn metric_safe(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Why `word` names no field of a map: None for MAP or MAP.FIELD, each
/// dotted name one the scheduler's source could give.
fn not_a_map_word(word: &str) -> Option<String> {
    (!word.split('.').all(identifier)).then(|| format!("'{word}': a map's field is MAP or MAP.FIELD, as the scheduler's source names them"))
}

/// The fields of a loaded scheduler's maps `list` names, with commas
/// between them: Refused where it names none, one twice, or one that is no
/// MAP or MAP.FIELD.
pub fn map_words(list: &str) -> Result<Vec<String>, String> {
    let mut words: Vec<String> = Vec::new();
    for word in list.split(',').map(str::trim).filter(|word| !word.is_empty()) {
        if let Some(why) = not_a_map_word(word) {
            return Err(why);
        }
        if words.iter().any(|named| named == word) {
            return Err(format!("'{word}' is named twice"));
        }
        words.push(word.to_string());
    }
    if words.is_empty() { Err("it names no field of a map, as in MAP.FIELD".into()) } else { Ok(words) }
}

/// The names a word's {...} placeholders give.
pub fn placeholders(word: &str) -> Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut rest = word;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or_else(|| format!("'{word}' opens a {{ it does not close"))?;
        names.push(&after[..close]);
        rest = &after[close + 1..];
    }
    Ok(names)
}

/// The series a placeholder's name gives a file of: {series:NAME}.
pub fn series_file(placeholder: &str) -> Option<&str> {
    placeholder.strip_prefix("series:")
}

/// `name` taken as a placeholder every word may hold, unless an earlier one
/// or PRISM's own holds it.
fn claim<'a>(name: &'a str, what: &str, taken: &mut Vec<&'a str>) -> Result<(), String> {
    if !metric_safe(name) {
        return Err(format!("{what} '{name}': lowercase letters, digits and '_', a letter first"));
    }
    if name == "cpu" || name == "cpus" || VARIABLES.contains(&name) || taken.contains(&name) {
        return Err(format!("{what} '{name}': another placeholder has the name"));
    }
    taken.push(name);
    Ok(())
}

impl Bench {
    pub fn cell(&self, name: &str) -> Option<&Cell> {
        self.cells.iter().find(|c| c.name == name)
    }

    /// Whether the bench runs at the box's count alone, whatever --cores says.
    pub fn at_max(&self) -> bool {
        matches!(&self.widths, Widths::Named(w) if w == "max")
    }

    /// The widths a run takes on a box of `max` CPUs, ascending and each
    /// once: The box's count alone for a bench of the box's width, else
    /// --cores' `cores`, each from 2 to the box's count, or the bench's own,
    /// a sweep's being `sweep`.
    pub fn widths(&self, cores: Option<&[usize]>, max: usize, sweep: &[usize]) -> Vec<usize> {
        let mut list: Vec<usize> = match (cores, &self.widths) {
            _ if self.at_max() => vec![max],
            (Some(list), _) => list.iter().copied().filter(|c| (2..=max).contains(c)).collect(),
            (None, Widths::Named(_)) => sweep.to_vec(),
            (None, Widths::List(list)) => list.iter().copied().filter(|&c| c <= max).collect(),
        };
        list.sort_unstable();
        list.dedup();
        list
    }

    /// The placeholders every word may hold beside PRISM's own: Each scaled
    /// number and each key the calibration gives.
    pub fn given(&self) -> Vec<&str> {
        let calibrated = self.calibrate.iter().flat_map(|c| c.gives.iter());
        self.scaled.iter().map(|n| n.name.as_str()).chain(calibrated.map(String::as_str)).collect()
    }

    fn check(&self) -> Result<(), String> {
        if !metric_safe(&self.name) {
            return Err(format!("name '{}': lowercase letters, digits and '_', a letter first", self.name));
        }
        if self.credit.as_ref().is_some_and(|c| c.trim().is_empty() || c.contains(['\n', '\r'])) {
            return Err("credit: a sentence on one line".into());
        }
        if self.iterations == 0 {
            return Err("iterations: at least 1".into());
        }
        if !(0.0..=600.0).contains(&self.settle) {
            return Err("settle: from 0 to 600 seconds".into());
        }
        match &self.widths {
            Widths::Named(w) if w == "sweep" || w == "max" => {}
            Widths::Named(w) => return Err(format!("widths '{w}': sweep, max or a list of CPU counts")),
            Widths::List(list) if list.is_empty() || list.contains(&0) => {
                return Err("widths: a list of CPU counts, each at least 1".into());
            }
            Widths::List(_) => {}
        }
        if self.hist_edges.iter().any(|e| !e.is_finite()) || self.hist_edges.windows(2).any(|w| w[0] >= w[1]) {
            return Err("hist_edges: finite and strictly ascending".into());
        }
        if self.cells.is_empty() && self.arm.as_ref().is_none_or(|a| a.hold.is_none()) {
            return Err("no [[cell]], and no [arm] hold for a load to run without one".into());
        }
        if !self.cells.is_empty() && self.cells.iter().all(|c| c.opt_in) {
            return Err("every cell is opt_in, so a run that names none runs nothing".into());
        }
        let mut given: Vec<&str> = Vec::new();
        for n in &self.scaled {
            claim(&n.name, "scaled", &mut given)?;
            let bounded = match (n.at_least, n.at_most) {
                (Some(lo), Some(hi)) => lo <= hi,
                _ => true,
            };
            if !n.per_cpu.is_finite() || n.per_cpu < 0.0 || !n.plus.is_finite() || !bounded {
                return Err(format!("scaled '{}': per_cpu 0 or more, plus a number, at_least at most at_most", n.name));
            }
        }
        if let Some(c) = &self.calibrate {
            if c.run.is_empty() || c.run[0].is_empty() {
                return Err("calibrate: run names no command".into());
            }
            for word in &c.run {
                if let Some(name) = placeholders(word).map_err(|e| format!("calibrate: {e}"))?.first() {
                    return Err(format!("calibrate: '{word}' names {{{name}}}, and a calibration's words take none"));
                }
            }
            if c.gives.is_empty() {
                return Err("calibrate: gives names no key".into());
            }
            for key in &c.gives {
                claim(key, "calibrate: gives", &mut given)?;
            }
            if c.drift.is_some_and(|d| !positive(d)) {
                return Err("calibrate: drift above 0".into());
            }
        }
        if let Some(s) = &self.stream
            && (s.node.is_empty() || !s.node.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)))
        {
            return Err(format!("stream: node '{}': letters, digits, '-', '_' and '.'", s.node));
        }
        if let Some(a) = &self.arm {
            a.check().map_err(|e| format!("arm: {e}"))?;
        }
        let mut seen = BTreeSet::new();
        for cell in &self.cells {
            if !seen.insert(cell.name.as_str()) {
                return Err(format!("cell '{}' is named twice", cell.name));
            }
            cell.check(self, &given).map_err(|e| format!("cell '{}': {e}", cell.name))?;
        }
        self.check_metrics()?;
        let mut names = BTreeSet::new();
        for r in &self.draw_readings {
            if !metric_safe(&r.name) {
                return Err(format!("draw_reading '{}': lowercase letters, digits and '_', a letter first", r.name));
            }
            if !names.insert(r.name.as_str()) {
                return Err(format!("draw_reading '{}' is named twice", r.name));
            }
            if r.name == "cpu_max_c" {
                return Err("draw_reading 'cpu_max_c': the draw's temperature takes that name".into());
            }
            let mut drawn = self.cells.iter().filter(|c| c.trace.is_some());
            if let Some(cell) = drawn.find(|c| c.readings.iter().any(|cr| cr.name == r.name)) {
                return Err(format!("draw_reading '{}' takes the metric of a reading of cell '{}' over its draw", r.name, cell.name));
            }
            match (&r.report, &r.gauge, &r.capture, r.query.is_empty()) {
                (Some(report), Some(gauge), None, true) if !report.is_empty() && !gauge.is_empty() => {}
                (None, None, Some(field), true) if !field.is_empty() => {
                    if r.per_pid || !r.labels.is_empty() {
                        return Err(format!("draw_reading '{}': a capture's number is the whole capture's, with no labels", r.name));
                    }
                }
                (None, None, None, false) => r.check_query().map_err(|e| format!("draw_reading '{}': {e}", r.name))?,
                _ => return Err(format!("draw_reading '{}': a report and its gauge, a capture field or a query", r.name)),
            }
            if r.stat.is_some() && r.query.is_empty() {
                return Err(format!("draw_reading '{}': stat is a query's", r.name));
            }
            if r.scale.is_some_and(|s| !s.is_finite() || s == 0.0) {
                return Err(format!("draw_reading '{}': scale, a finite factor other than 0", r.name));
            }
        }
        if let Some(v) = self.draw_verdicts.iter().find(|v| v.label.is_empty() || v.report.is_empty()) {
            return Err(format!("draw_verdict '{}': a label and a report", v.label));
        }
        for v in &self.draw_verdicts {
            let armed = |p: &String| self.cells.iter().filter_map(|c| c.trace.as_ref()).any(|t| t.probes.contains(p));
            if let Some(p) = v.probes.iter().find(|p| !armed(p)) {
                return Err(format!("draw_verdict '{}': no cell's draw arms the probe set '{p}', so it stands under none", v.label));
            }
        }
        for r in &self.draw_reports {
            let one = match (&r.report, r.digest) {
                (Some(report), false) => !report.is_empty() && !report.contains(','),
                (None, true) => true,
                _ => false,
            };
            if r.label.is_empty() || !one {
                return Err(format!("draw_report '{}': a label and one report or the digest", r.label));
            }
        }
        if let Some(c) = &self.comparison {
            let drawn = |name: &str| self.draw_readings.iter().find(|r| r.name == name);
            if drawn(&c.reading).is_none() {
                return Err(format!("comparison: reading '{}' is no draw_reading", c.reading));
            }
            if !drawn(&c.completeness).is_some_and(|r| r.capture.is_some()) {
                return Err(format!("comparison: completeness '{}' is no draw_reading of a capture's own number", c.completeness));
            }
        }
        Ok(())
    }

    /// Each reading's name is one metric across the cells, the cell a label:
    /// One kind in every cell that takes it, clear of a histogram's sample
    /// names.
    fn check_metrics(&self) -> Result<(), String> {
        let readings = || self.cells.iter().flat_map(|c| c.readings.iter().map(move |r| (c, r)));
        let hists: BTreeSet<&str> = readings().filter(|(_, r)| r.stat == Stat::Hist).map(|(_, r)| r.name.as_str()).collect();
        for (cell, r) in readings() {
            let hist = r.stat == Stat::Hist;
            if hist != hists.contains(r.name.as_str()) {
                return Err(format!("cell '{}': reading '{}' is a hist in another cell, and one name is one metric", cell.name, r.name));
            }
            if let Some(h) = HIST_SAMPLES.iter().find_map(|s| r.name.strip_suffix(s)).filter(|h| hists.contains(h)) {
                return Err(format!("cell '{}': reading '{}' takes a sample name of histogram '{h}'", cell.name, r.name));
            }
        }
        Ok(())
    }
}

fn check_needs(needs: &Option<String>) -> Result<(), String> {
    match needs {
        Some(v) if !VARIABLES.contains(&v.as_str()) => {
            Err(format!("needs '{v}': one of {}", VARIABLES.join(", ")))
        }
        _ => Ok(()),
    }
}

impl Cell {
    /// The counters a timed run reads: Each, but those the bench's stream
    /// gates while it does not play.
    pub fn counted(&self, playing: bool) -> Vec<&Counter> {
        self.counters.iter().filter(|c| playing || !c.stream).collect()
    }

    /// Why the cell sits a width of `cpus` out, where it does: A variable it
    /// runs only with that `vars` does not give, a width below its least,
    /// or a run that is its recorded draw alone where no `draws` are taken.
    pub fn sits_out(&self, cpus: usize, vars: &[(String, String)], draws: bool) -> Option<String> {
        if !gives(vars, &self.needs) {
            return Some(format!("no --{} given", self.needs.as_deref().unwrap_or("").replace('_', "-")));
        }
        if let Some(least) = self.least_width.filter(|&least| cpus < least) {
            return Some(format!("it runs at {least} cores or more"));
        }
        (self.draw_only && !draws).then(|| "it runs as its recorded draw alone, which --no-trace takes away".into())
    }

    /// The cell as its recorded draw runs it: Each process's draw words in
    /// place of its run.
    pub fn drawn(&self) -> Cell {
        let mut cell = self.clone();
        let procs = cell.background.iter_mut().chain(cell.phases.iter_mut().flat_map(|p| p.procs.iter_mut()));
        for p in procs {
            if let Some(words) = p.draw.take() {
                p.run = words;
            }
        }
        cell
    }

    fn check(&self, bench: &Bench, given: &[&str]) -> Result<(), String> {
        if !metric_safe(&self.name) {
            return Err("its name: lowercase letters, digits and '_', a letter first".into());
        }
        check_needs(&self.needs)?;
        if self.phases.is_empty() {
            return Err("no [[cell.phase]]".into());
        }
        if self.least_width == Some(0) {
            return Err("least_width: 1 or more".into());
        }
        if self.rest.is_some_and(|s| !positive(s)) {
            return Err("rest: above 0".into());
        }
        if self.draw_only && self.trace.is_none() {
            return Err("draw_only: the cell runs as its recorded draw alone, and it has no [cell.trace]".into());
        }
        if self.draw_only && !self.counters.is_empty() {
            return Err("draw_only: a counter rises over a timed run, and a draw-only cell has none".into());
        }
        if self.primed && self.draw_only {
            return Err("primed: the run goes ahead of a timed one, and a draw-only cell has none".into());
        }
        if let Some(g) = &self.governor
            && !metric_safe(g)
        {
            return Err(format!("governor '{g}': a cpufreq governor's name, as performance or powersave"));
        }
        for (i, p) in self.background.iter().enumerate() {
            p.check(&[&self.needs], given).map_err(|e| format!("background {}: {e}", i + 1))?;
            let gives = p.gives().iter().any(|name| p.cpu_time.as_deref() != Some(name));
            if gives || p.at != 0.0 || p.stop || p.timeout.is_some() || p.output {
                return Err(format!(
                    "background {}: a worker runs the whole cell and takes no series, summary, span, status, output, at, stop, until or timeout",
                    i + 1
                ));
            }
            if p.cpu_time.is_some() && !self.phases.iter().any(Phase::read) {
                return Err(format!("background {}: cpu_time counts over the phases that give a series, and none does", i + 1));
            }
        }
        let mut produced: BTreeSet<&str> = self.background.iter().filter_map(|p| p.cpu_time.as_deref()).collect();
        let mut phases = BTreeSet::new();
        for phase in &self.phases {
            if !phases.insert(phase.name.as_str()) {
                return Err(format!("phase '{}' is named twice", phase.name));
            }
            phase.check(&self.needs, given, &mut produced).map_err(|e| format!("phase '{}': {e}", phase.name))?;
        }
        let mut counted: Vec<&str> = Vec::new();
        let mut split = BTreeSet::new();
        for c in &self.counters {
            c.check(bench, &counted).map_err(|e| format!("counter '{}': {e}", c.series))?;
            if produced.contains(c.series.as_str()) || split.contains(c.series.as_str()) {
                return Err(format!("counter '{}': another counter or a process gives that series", c.series));
            }
            // One read by each value of a label gives no series: No reading
            // is of it and no later counter's label follows it.
            match c.each {
                Some(_) => {
                    split.insert(c.series.as_str());
                }
                None => {
                    produced.insert(c.series.as_str());
                    counted.push(&c.series);
                }
            }
        }
        let mut names = BTreeSet::new();
        for r in &self.readings {
            if !metric_safe(&r.name) {
                return Err(format!("reading '{}': lowercase letters, digits and '_', a letter first", r.name));
            }
            if OWN_METRICS.contains(&r.name.as_str()) {
                return Err(format!("reading '{}': a metric of PRISM's own takes the name", r.name));
            }
            if r.name.starts_with("recorded_") {
                return Err(format!("reading '{}': the recorded draws' metrics take recorded_*", r.name));
            }
            if r.stat == Stat::Hist
                && let Some(own) = OWN_METRICS.iter().find(|m| m.starts_with(&format!("{}_", r.name)))
            {
                return Err(format!("reading '{}': montauk would give the histogram's buckets to PRISM's own {own}", r.name));
            }
            if let Some(per) = &r.per
                && !names.contains(per.as_str())
            {
                return Err(format!("reading '{}': per '{per}' is no reading of the cell before it", r.name));
            }
            if let Some(total) = &r.out_of
                && !names.contains(total.as_str())
            {
                return Err(format!("reading '{}': out_of '{total}' is no reading of the cell before it", r.name));
            }
            if !names.insert(r.name.as_str()) {
                return Err(format!("reading '{}' is named twice", r.name));
            }
            if !produced.contains(r.of.as_str()) {
                return Err(format!("reading '{}' reads '{}', which no process gives", r.name, r.of));
            }
            if r.scale.is_some_and(|s| !s.is_finite() || s == 0.0) {
                return Err(format!("reading '{}': scale a number other than 0", r.name));
            }
            if r.at_least.is_some_and(|v| !v.is_finite()) {
                return Err(format!("reading '{}': at_least a number", r.name));
            }
            if r.at_most.is_some_and(|v| !v.is_finite()) {
                return Err(format!("reading '{}': at_most a number", r.name));
            }
            if let (Some(lo), Some(hi)) = (r.at_least, r.at_most)
                && lo > hi
            {
                return Err(format!("reading '{}': at_least above at_most", r.name));
            }
            if r.void && r.at_least.is_none() && r.at_most.is_none() {
                return Err(format!("reading '{}': void goes with at_least or at_most", r.name));
            }
            match r.stat {
                Stat::Quantile | Stat::TailMean if !r.q.is_some_and(|q| q > 0.0 && q <= 1.0) => {
                    return Err(format!("reading '{}': {:?} takes q, above 0 and at most 1", r.name, r.stat));
                }
                Stat::Above | Stat::ShareAbove | Stat::Equal if !r.over.is_some_and(f64::is_finite) => {
                    return Err(format!("reading '{}': {:?} takes over, a number", r.name, r.stat));
                }
                Stat::Hist if bench.hist_edges.is_empty() => {
                    return Err(format!("reading '{}': a hist needs the bench's hist_edges", r.name));
                }
                Stat::Hist if r.pool == Pool::Mean => {
                    return Err(format!("reading '{}': a hist pools as a series", r.name));
                }
                Stat::Hist if r.per.is_some() || r.invert || r.scale.is_some() || r.at_least.is_some() || r.at_most.is_some() => {
                    return Err(format!("reading '{}': a hist takes no per, invert, scale, at_least or at_most", r.name));
                }
                _ => {}
            }
        }
        if let Some(t) = &self.trace {
            let printed: BTreeSet<&str> = self.phases.iter().flat_map(|p| &p.procs).flat_map(Proc::printed).collect();
            t.check(&printed).map_err(|e| format!("trace: {e}"))?;
            // A name it fills from a variable traces nothing in a run that
            // gives none, and the cell runs only where the run gives it.
            if let Some(var) = placeholders(&t.pattern)?.into_iter().find_map(|n| n.strip_prefix("program:"))
                && self.needs.as_deref() != Some(var)
            {
                return Err(format!("trace: pattern names {{program:{var}}}, and the cell runs without {var}: give it needs = \"{var}\""));
            }
        }
        let mut procs = self.background.iter().chain(self.phases.iter().flat_map(|p| &p.procs));
        if self.trace.is_none() && procs.any(|p| p.draw.is_some()) {
            return Err("a process has draw words, and the cell takes no recorded draw".into());
        }
        for (at, word) in self.maps.iter().enumerate() {
            if let Some(why) = not_a_map_word(word) {
                return Err(format!("maps: {why}"));
            }
            if self.maps[..at].contains(word) {
                return Err(format!("maps: '{word}' is named twice"));
            }
        }
        Ok(())
    }

    /// The fields of the loaded scheduler's maps a run of the cell reads:
    /// Its own, then each of `given`, the command line's, it does not name.
    pub fn mapped(&self, given: &[String]) -> Vec<String> {
        self.maps.iter().chain(given.iter().filter(|word| !self.maps.contains(word))).cloned().collect()
    }
}

impl Counter {
    /// `earlier` is the series of the cell's counters before it.
    fn check(&self, bench: &Bench, earlier: &[&str]) -> Result<(), String> {
        if !metric_safe(&self.series) {
            return Err("its series: lowercase letters, digits and '_', a letter first".into());
        }
        let family_safe = self.family.chars().all(|c| c.is_ascii_alphanumeric() || "_:".contains(c));
        if !family_safe || !self.family.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            return Err(format!("family '{}': a montauk metric family's name", self.family));
        }
        for (label, value) in &self.labels {
            if !identifier(label) {
                return Err(format!("label '{label}': letters, digits and '_', opening with no digit"));
            }
            for name in placeholders(value)? {
                let follows = name.split_once('.').is_some_and(|(series, l)| earlier.contains(&series) && identifier(l));
                if !follows {
                    return Err(format!("label '{label}' names {{{name}}}: {{SERIES.LABEL}}, SERIES an earlier counter's"));
                }
            }
        }
        if self.stream && bench.stream.is_none() {
            return Err("it reads while the stream plays, and the bench has no [stream]".into());
        }
        match (&self.each, &self.label) {
            (None, None) => {}
            (None, Some(_)) => return Err("label: a counter has a line of its own only with each".into()),
            (Some(_), None) => return Err("each: its line under the cell's table takes a label".into()),
            (Some(each), Some(label)) => {
                if !identifier(each) {
                    return Err(format!("each '{each}': a label's name, letters, digits and '_', opening with no digit"));
                }
                if self.labels.contains_key(each) {
                    return Err(format!("each '{each}': labels holds it to one value, and nothing is told apart by it"));
                }
                if !self.family.ends_with("_total") {
                    return Err(format!("each: a _total counter's rise is summed under a label's value, and {} is a gauge, read by its mean", self.family));
                }
                if label.trim().is_empty() {
                    return Err("label: what its line is headed, and it is empty".into());
                }
            }
        }
        Ok(())
    }

    /// The labels its series hold, each {SERIES.LABEL} as `earlier` gives
    /// that label of what that counter read: None when one gives none.
    pub fn labels_with(&self, earlier: impl Fn(&str, &str) -> Option<String>) -> Option<Vec<(String, String)>> {
        let mut labels = Vec::with_capacity(self.labels.len());
        for (label, value) in &self.labels {
            let mut out = String::with_capacity(value.len());
            let mut rest = value.as_str();
            while let Some(open) = rest.find('{') {
                out.push_str(&rest[..open]);
                let after = &rest[open + 1..];
                let close = after.find('}')?;
                let (series, of) = after[..close].split_once('.')?;
                out.push_str(&earlier(series, of)?);
                rest = &after[close + 1..];
            }
            out.push_str(rest);
            labels.push((label.clone(), out));
        }
        Some(labels)
    }
}

impl Trace {
    /// How many of a width's `cpus` a draw's load runs on, the rest
    /// montauk's alone: None at a width too narrow to record one.
    pub fn load(&self, cpus: usize) -> Option<usize> {
        match self.drain {
            true if cpus < 3 => None,
            true => Some(cpus - 1),
            false => Some(cpus),
        }
    }

    /// `printed` is each series a process of the cell prints.
    fn check(&self, printed: &BTreeSet<&str>) -> Result<(), String> {
        if self.pattern.split(',').any(|name| name.trim().is_empty()) {
            return Err("pattern: process names, comma-separated, none empty".into());
        }
        let named = |n: &&str| *n == "scheduler" || n.strip_prefix("program:").is_some_and(|v| ["cmd", "clean_cmd"].contains(&v));
        if let Some(name) = placeholders(&self.pattern)?.into_iter().find(|n| !named(n)) {
            return Err(format!("pattern names {{{name}}}: {{scheduler}}, {{program:cmd}} or {{program:clean_cmd}} alone"));
        }
        if self.pattern.split(',').all(|name| name.contains("{scheduler}")) {
            return Err("pattern: a name beside {scheduler}, which EEVDF runs no process for".into());
        }
        if self.classes.as_ref().is_some_and(|c| c.split(',').any(|class| class.trim().is_empty())) {
            return Err("classes: montauk's event classes, comma-separated, none empty".into());
        }
        if self.syscalls.as_ref().is_some_and(|c| c.split(',').any(|call| call.trim().is_empty())) {
            return Err("syscalls: names or numbers, comma-separated, none empty".into());
        }
        if self.drain && self.pinned {
            return Err("drain and pinned: montauk alone with the draw kept off its CPU, or pinned with the draw's affinity its own, not both".into());
        }
        if let Some(series) = &self.pid
            && !printed.contains(series.as_str())
        {
            return Err(format!("pid '{series}': no process prints that series"));
        }
        if let Some(name) = &self.comm {
            if self.pid.is_some() {
                return Err("pid and comm: A per-process reading narrows to one process or to one thread name".into());
            }
            if name.is_empty() || name.len() > 15 {
                return Err(format!("comm '{name}': a thread name of 1 to 15 bytes"));
            }
        }
        Ok(())
    }
}

impl DrawReading {
    fn check_query(&self) -> Result<(), String> {
        if self.query.first().map(String::as_str) != Some(SELECT) || self.query.iter().any(String::is_empty) {
            return Err(format!("a query opens with {SELECT}, and no word of it is empty"));
        }
        if let Some(w) = self.query.iter().find(|w| [STATS, JSON].contains(&w.as_str())) {
            return Err(format!("the query takes no {w}: PRISM gives it one"));
        }
        if self.per_pid
            && let Some(w) = self.query.iter().find(|w| [INTERSECT, SUBTRACT].contains(&w.as_str()))
        {
            return Err(format!("a per-process query takes no {w}: Its narrowing is montauk's one set operator"));
        }
        if !self.labels.is_empty() {
            return Err("labels are a gauge's, and a query has none".into());
        }
        match self.stat.as_deref() {
            Some("n" | "sum" | "min" | "max" | "mean" | "age") => Ok(()),
            Some(s) if s.len() > 1 && s.starts_with('p') && s[1..].bytes().all(|b| b.is_ascii_digit()) => Ok(()),
            _ => Err("stat: montauk's n, sum, min, max, mean, age or pNN".into()),
        }
    }
}

impl Phase {
    /// Whether anything is read of it: One of its processes gives a series.
    pub fn read(&self) -> bool {
        self.procs.iter().any(|p| !p.gives().is_empty())
    }

    fn check<'a>(&'a self, cell_needs: &Option<String>, given: &[&str], produced: &mut BTreeSet<&'a str>) -> Result<(), String> {
        if self.name.is_empty() || !self.name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) {
            return Err("its name: letters, digits, '-' and '_'".into());
        }
        check_needs(&self.needs)?;
        match &self.seconds {
            Some(Seconds::Fixed(s)) if !positive(*s) => return Err("seconds: above 0".into()),
            Some(given @ Seconds::Given(word)) => {
                if given.variable() != Some(DURATION) {
                    return Err(format!("seconds '{word}': a number, or {{{DURATION}}}, the seconds --{DURATION} gives"));
                }
                if ![cell_needs, &self.needs].iter().any(|n| n.as_deref() == Some(DURATION)) {
                    return Err(format!("seconds '{word}': its cell or phase needs = \"{DURATION}\""));
                }
            }
            _ => {}
        }
        if self.seconds.is_none() && self.procs.iter().all(|p| p.stop) {
            return Err("it waits on no process, so it needs seconds".into());
        }
        for (i, p) in self.procs.iter().enumerate() {
            p.check(&[cell_needs, &self.needs], given).map_err(|e| format!("process {}: {e}", i + 1))?;
            produced.extend(p.gives());
        }
        Ok(())
    }
}

impl Proc {
    /// A worker for a cell's background: `run`, as the invoking user.
    pub fn worker(run: Vec<String>) -> Proc {
        Proc {
            run,
            draw: None,
            copies: Copies::default(),
            each_cpu: false,
            first_cpus: None,
            at: 0.0,
            stop: false,
            signal: StopSignal::Term,
            until: None,
            timeout: None,
            status: None,
            output: false,
            series: None,
            summary: Vec::new(),
            span: None,
            cpu_time: None,
            as_user: true,
        }
    }

    /// How many copies of it run at a width of `cpus`.
    pub fn count(&self, cpus: usize) -> usize {
        match (self.each_cpu, &self.first_cpus) {
            (true, Some(first)) => first.count(cpus).min(cpus),
            (true, None) => cpus,
            (false, _) => self.copies.count(cpus),
        }
    }

    /// The series it adds to: Its stdout's, its summary's keys, the series of
    /// each {series:NAME} it writes, its span's, its status's and its CPU
    /// time's.
    pub fn gives(&self) -> Vec<&str> {
        let mut names = self.printed();
        names.extend(self.span.as_deref());
        names.extend(self.status.as_deref());
        names.extend(self.cpu_time.as_deref());
        names
    }

    /// The series it writes itself, which know its pid: Every one it gives
    /// but its span, its status and its CPU time.
    pub fn printed(&self) -> Vec<&str> {
        let files = self.run.iter().flat_map(|w| placeholders(w).unwrap_or_default()).filter_map(series_file);
        self.series.as_deref().into_iter().chain(self.summary.iter().map(String::as_str)).chain(files).collect()
    }

    /// `needs` is what its cell and phase run only with: A variable it names
    /// must be one of them. `given` is what every word may name.
    fn check(&self, needs: &[&Option<String>], given: &[&str]) -> Result<(), String> {
        if self.run.is_empty() || self.run[0].is_empty() {
            return Err("run names no command".into());
        }
        if !self.at.is_finite() || self.at < 0.0 {
            return Err("at: 0 or later".into());
        }
        match &self.timeout {
            Some(Seconds::Fixed(t)) if !positive(*t) => return Err("timeout: above 0".into()),
            Some(given @ Seconds::Given(word)) if given.variable() != Some(DURATION) => {
                return Err(format!("timeout '{word}': a number, or {{{DURATION}}}, the seconds --{DURATION} gives"));
            }
            _ => {}
        }
        if self.timeout.is_some() && self.stop {
            return Err("timeout bounds a process the phase waits for, and a process with stop is stopped".into());
        }
        if self.output && (self.series.is_some() || !self.summary.is_empty()) {
            return Err("output takes its stdout, which its series or summary reads".into());
        }
        if self.each_cpu && !matches!(self.copies, Copies::Fixed(1)) {
            return Err("each_cpu sets the copies itself".into());
        }
        check_count("copies", &self.copies)?;
        if let Some(first) = &self.first_cpus {
            if !self.each_cpu {
                return Err("first_cpus counts the CPUs each_cpu runs a copy on, and it has no each_cpu".into());
            }
            check_count("first_cpus", first)?;
        }
        if self.stop && self.span.is_some() {
            return Err("a stopped process has no span of its own".into());
        }
        if let Some(until) = self.until {
            if !self.stop {
                return Err("until is when PRISM stops it, and only a process with stop is stopped".into());
            }
            if !until.is_finite() || until <= self.at {
                return Err("until: after its at".into());
            }
        }
        if self.series.is_some() && !self.summary.is_empty() {
            return Err("its stdout is a series or a summary, not both".into());
        }
        self.check_words(&self.run, needs, given)?;
        if let Some(draw) = &self.draw {
            if draw.is_empty() || draw[0].is_empty() {
                return Err("draw names no command".into());
            }
            self.check_words(draw, needs, given).map_err(|e| format!("draw: {e}"))?;
            if let Some(name) = series_files(draw).difference(&series_files(&self.run)).next() {
                return Err(format!("draw writes series '{name}', which run does not"));
            }
        }
        let mut seen = BTreeSet::new();
        for name in self.gives() {
            if !metric_safe(name) {
                return Err(format!("series '{name}': lowercase letters, digits and '_', a letter first"));
            }
            if !seen.insert(name) {
                return Err(format!("series '{name}' is given twice by the one process"));
            }
        }
        Ok(())
    }

    /// Each placeholder of `words` one its process may name.
    fn check_words(&self, words: &[String], needs: &[&Option<String>], given: &[&str]) -> Result<(), String> {
        for word in words {
            for name in placeholders(word)? {
                let known =
                    name == "cpus" || (name == "cpu" && self.each_cpu) || series_file(name).is_some() || given.contains(&name);
                if VARIABLES.contains(&name) {
                    if !needs.iter().any(|n| n.as_deref() == Some(name)) {
                        return Err(format!("'{word}' names {{{name}}}, which its cell or phase does not need"));
                    }
                } else if !known {
                    return Err(format!(
                        "'{word}' names {{{name}}}: {{cpu}} with each_cpu, {{cpus}}, {}, {{series:NAME}} or a scaled number or calibrated key",
                        VARIABLES.map(|v| format!("{{{v}}}")).join(", ")
                    ));
                }
            }
        }
        Ok(())
    }
}

/// A count of copies or CPUs that is at least one somewhere.
fn check_count(what: &str, count: &Copies) -> Result<(), String> {
    match count {
        Copies::Fixed(0) => Err(format!("{what}: at least 1")),
        Copies::Scaled(s) if !positive(s.per_cpu) => Err(format!("{what}: per_cpu above 0")),
        Copies::Scaled(s) if s.at_most == Some(0) => Err(format!("{what}: at_most at least 1")),
        Copies::Scaled(Scaled { at_least: Some(lo), at_most: Some(hi), .. }) if lo > hi => {
            Err(format!("{what}: at_least above at_most"))
        }
        _ => Ok(()),
    }
}

/// The series each {series:NAME} of `words` writes.
fn series_files(words: &[String]) -> BTreeSet<&str> {
    words.iter().flat_map(|w| placeholders(w).unwrap_or_default()).filter_map(series_file).collect()
}
