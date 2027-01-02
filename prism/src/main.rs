//! prism: Loads a sched_ext scheduler, runs a command or a bench under it
//! and leaves the box as it found it.
#![forbid(unsafe_code)]

mod against;
mod background;
mod bench;
mod beside;
mod builds;
mod compare;
mod draw;
mod guests;
mod inside;
mod json;
mod left;
mod maps;
mod montauk;
mod old;
mod plan;
mod queue;
mod rounds;
mod stream;
mod suite;
mod trace;
mod vm;
mod words;

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use beside::Edge;
use builds::Builds;
use json::Json;
use left::Stood;
use prism_core::boxlock::{self, BoxLock, Hold, Holder};
use prism_core::carry;
use prism_core::child::{self, Ended, Laid, Output, Spawn};
use prism_core::guard::{self, Cleanup};
use prism_core::journal;
use prism_core::line::{self, Asks};
use prism_core::log::{self, Level};
use prism_core::paths;
use prism_core::tools;
use prism_core::tree::{self, Frozen};
use prism_core::user::{self, User};
use prism_records::{Layout, file_safe};
use prism_sched::{Eevdf, LoadError, LoadSpec, Loaded, Record, SchedExt, Unloaded, Watch, unit};
use words::Flag;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const STOP_BOUND: Duration = Duration::from_secs(3);
const UNLOAD: Duration = Duration::from_secs(5);

const USAGE_HEAD: &str = "usage: prism COMMAND [OPTIONS] [CMD...]

  loads a sched_ext scheduler, runs a command or a bench under it and leaves the box as it
  found it. PRISM's options come first: CMD's first word ends them, and every word after
  it is CMD's own, flags included, as in prism arm make -j8.

commands:
  state                       the arm the kernel names, the scheduler a load left and who
                              holds the box
  queue                       the line for the box: who has it, then every run that waits for
                              it in the order they go and why
  load [OPTIONS] CMD...       load the scheduler CMD in place of the box's own and leave
                              it loaded for an unload
  unload                      take down the scheduler a load left and start the box's own
                              again
  arm [OPTIONS] CMD...        run CMD as the invoking user under an arm: the scheduler
                              --scheduler loads, EEVDF, or the one the box runs now,
                              under which --trace records CMD and --attach a program
                              already running
  bench NAME|FILE [OPTIONS]   run a bench under each arm of a field at each width: scale,
                              media, fork_thread, pcpu, coldwake, contention, scx, sys,
                              workload, power, profile or migration, PRISM's own, or a
                              bench file
  vm FORM [OPTIONS] FILE      a QEMU guest booted from a file in its project's tree, a
                              command run in it or beside it, and a ticket's kernels by its
                              schedulers; its options follow it, and prism vm --help lists
                              them
  compare [OPTIONS] PATH...   runs compared across arms, cell by cell, from their .prom
                              files; its options follow it, and prism compare --help lists
                              them
  suite FORM [FOLDER...]      a project's tests as its tests/suite.toml says to run them, or
                              several projects' in one graph; its options follow it, and
                              prism suite --help lists them
  old FORM [FOLDER]           a project's folder as it stood before a change, copied once to
                              run the change against; its options follow it, and prism old
                              --help lists them

the line: a run that needs the box waits its turn for it and starts by itself, in the order
the runs asked. These set another, for load, arm, bench, prism vm's build, run, drive and
shell and prism suite run:";

const USAGE_OPTIONS: &str = "
options, each named with the commands that take it and refused by any other:";

const USAGE_TAIL: &str = "      --version               PRISM's version, alone

exit status: 0 when every part held, 1 when a scheduler, a command or a cell failed, 2 for a
usage or setup error, and 77 for a run that never started, what it was to go after not having
passed. An arm that records nothing ends with its command's own 77 or 78, a test's word that
nothing ran and that it passed with a part it could not run, and 78 is a pass to --after.";

/// The commands the options go ahead of or after: vm, suite, old and
/// compare read their own lines.
const COMMANDS: [&str; 6] = ["state", "queue", "load", "unload", "arm", "bench"];

/// Which commands read an option, as its refusal names them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// Every command.
    Any,
    /// A run that waits for the box: load, arm and bench.
    Line,
    Arm,
    /// load and arm, which file what a scheduler writes beneath a mode.
    Loads,
    /// What loads a scheduler to settle.
    Settles,
    Bench,
    /// bench: Its field or its matrix.
    Field,
    /// bench, and an arm that records, whose one draw then refuses it.
    Untraced,
    /// A run that records: bench, and an arm under --trace or --attach.
    Draw,
}

impl Takes {
    /// Whether `command` reads it, `records` saying whether an arm does.
    fn reads(self, command: &str, records: bool) -> bool {
        match self {
            Takes::Any => true,
            Takes::Line | Takes::Settles => matches!(command, "load" | "arm" | "bench"),
            Takes::Arm => command == "arm",
            Takes::Loads => matches!(command, "load" | "arm"),
            Takes::Bench | Takes::Field => command == "bench",
            Takes::Untraced => command == "bench" || (command == "arm" && records),
            Takes::Draw => matches!(command, "bench" | "arm"),
        }
    }

    fn said(self) -> &'static str {
        match self {
            Takes::Any => "every command",
            Takes::Line => "a run that waits for the box",
            Takes::Arm => "arm",
            Takes::Loads => "load and arm",
            Takes::Settles => "load, bench and an arm that names a scheduler",
            Takes::Bench | Takes::Field | Takes::Untraced => "bench",
            Takes::Draw => "bench and with arm under --trace or --attach",
        }
    }
}

#[derive(Clone, Default)]
struct Opts {
    command: String,
    target: Option<String>,
    json: bool,
    mode: Option<String>,
    scheduler: Option<String>,
    settle: Option<Duration>,
    schedulers: Option<String>,
    only: Option<String>,
    arms: Vec<String>,
    cells: Option<String>,
    cores: Option<String>,
    iterations: Option<usize>,
    rounds: Option<usize>,
    cmd: Option<String>,
    clean_cmd: Option<String>,
    duration: Option<String>,
    info: Vec<prism_bench::Info>,
    no_trace: bool,
    bpf_lines: bool,
    probes: Vec<String>,
    maps: Vec<String>,
    plan: bool,
    no_lock: bool,
    scratch: bool,
    core_files: bool,
    freeze: Vec<PathBuf>,
    builds: Vec<PathBuf>,
    background: Vec<String>,
    trace: bool,
    attach: Option<String>,
    line: Asks,
    floor: Level,
    rest: Vec<OsString>,
}

/// How long a loaded scheduler settles when no one says.
const SETTLE: Duration = Duration::from_secs(2);

/// Every option of the main command, in the usage text's order: What
/// parse reads, what the usage text prints, whom a refusal names and which
/// words an elevated run resolves a value after.
const FLAGS: &[Flag<Opts, Takes>] = &[
    Flag::valued(&["--after"], Takes::Line, |o, v| words::line(&mut o.line, "--after", v), "      --after LIST            go only once these have passed, wherever they stand in the line
                              or as they run: a project, for all it has in the line, one job
                              as PROJECT:JOB, or one step of a suite as PROJECT:STEP. One of
                              this project's own is its name alone. Where one did not pass
                              this run never starts, and ends 77"),
    Flag::valued(&["--job"], Takes::Line, |o, v| words::line(&mut o.line, "--job", v), "      --job NAME              what another run's --after calls this one"),
    Flag::alone(&["--later"], Takes::Line, |o| o.line.later = true, "      --later                 behind every run that does not say this too, as work for the
                              night is"),
    Flag::alone(&["--json"], Takes::Any, |o| o.json = true, "      --json                  one JSON document on stdout; the log goes to stderr"),
    Flag::valued(&["--mode"], Takes::Loads, |o, v| words::set(&mut o.mode, v), "      --mode MODE             the arm's mode, filed beneath its scheduler (load, arm)"),
    Flag::valued(&["--scheduler"], Takes::Arm, |o, v| words::set(&mut o.scheduler, v), "      --scheduler CMD         the scheduler an arm loads, one shell-quoted command, or
                              eevdf for the kernel's own with none loaded; the unit that
                              runs the box's scheduler is stopped for either and started
                              again at the arm's end (arm)"),
    Flag::valued(&["--settle"], Takes::Settles, settle, "      --settle SECS           how long a loaded scheduler settles first, 2 unless given and
                              a bench's own (load, bench, arm with --scheduler)"),
    Flag::alone(&["--no-lock"], Takes::Arm, |o| o.no_lock = true, "      --no-lock               take no box lock and leave it to CMD, for a CMD that takes
                              the lock itself (arm, with no --scheduler)"),
    Flag::alone(&["--scratch"], Takes::Arm, |o| o.scratch = true, "      --scratch               a fresh directory handed to CMD as TMPDIR and removed with
                              all it holds when the arm ends, however it ends (arm)"),
    Flag::alone(&["--core-files"], Takes::Arm, |o| o.core_files = true, "      --core-files            what the arm starts may leave core files: Without it a crash
                              leaves its record in the journal and no file (arm)"),
    Flag::valued(&["--freeze"], Takes::Arm, |o, v| words::add(&mut o.freeze, PathBuf::from(v)), "      --freeze FOLDER         CMD and each load find FOLDER as it stands now, at its own path,
                              whatever is written there while the arm waits and runs: every
                              file git sees, uncommitted work included. What CMD writes to
                              one, or makes new, goes with the arm. What git ignores there
                              stays FOLDER's own, a build among it: CMD writes in it, and
                              cannot remove what stands there already. sudo gives CMD
                              nothing under it, save in an arm that loads a scheduler;
                              repeatable (arm)"),
    Flag::valued(&["--builds"], Takes::Arm, |o, v| words::add(&mut o.builds, PathBuf::from(v)), "      --builds PROGRAM        CMD builds PROGRAM of the folder it starts in: a bench or a
                              ticket that runs PROGRAM then names that tree, every file git
                              sees in the folder, as it names an old tree. An arm whose
                              folder changed while CMD ran names none and fails, where
                              --freeze . leaves it nothing to change; repeatable (arm)"),
    Flag::valued(&["--background"], Takes::Arm, beside, "      --background LOAD       a load up from before CMD starts until after it ends, one
                              shell-quoted command: a workload of PRISM's by its name, as in
                              'load storm --seconds 600', a path or a program on PATH, with
                              {cpus} in it the width. One that ends before CMD fails the
                              arm; repeatable (arm)"),
    Flag::alone(&["--trace"], Takes::Arm, |o| o.trace = true, "      --trace                 run CMD once under a montauk recording, as a bench records
                              a draw, under the scheduler the box runs now; --duration
                              caps it (arm, with no --scheduler)"),
    Flag::valued(&["--attach"], Takes::Arm, |o, v| words::set(&mut o.attach, v), "      --attach NAME           record every process already running under a name that
                              holds NAME for --duration seconds, and leave it running,
                              in place of a CMD (arm, with no --scheduler)"),
    Flag::valued(&["--schedulers"], Takes::Field, |o, v| words::set(&mut o.schedulers, v), "      --schedulers LIST       EEVDF against exactly these schedulers, each a program on
                              PATH (bench)"),
    Flag::valued(&["--only"], Takes::Field, |o, v| words::set(&mut o.only, v), "      --only LIST             exactly these schedulers, EEVDF only if named (bench)"),
    Flag::valued(&["--arm"], Takes::Field, |o, v| words::add(&mut o.arms, v), "      --arm MODE=COMMAND      a scheduler by its command, filed under MODE, {cpus} in it
                              the width, and eevdf alone the kernel's own; repeatable, and
                              alone the whole field. Where every cell of the run runs
                              {cmd} and no --cmd is given, MODE is a build of any program
                              and COMMAND what the cells run of it, each under the
                              scheduler the box runs (bench)"),
    Flag::valued(&["--cells"], Takes::Field, |o, v| words::set(&mut o.cells, v), "      --cells LIST            these cells of the bench and no other (bench)"),
    Flag::valued(&["--cores"], Takes::Field, |o, v| words::set(&mut o.cores, v), "      --cores LIST            these widths and no other, each from 2 to the box's count;
                              SxN is N CPUs of each of S sockets, where a count is the
                              first CPUs the box has (bench)"),
    Flag::valued(&["--iterations"], Takes::Field, |o, v| words::set(&mut o.iterations, count("--iterations", &v)?), "      --iterations N          runs of each cell under each arm (bench)"),
    Flag::valued(&["--rounds"], Takes::Field, |o, v| words::set(&mut o.rounds, count("--rounds", &v)?), "      --rounds N              an A/B in N rounds between two or more --arm flags alone:
                              every arm once a round, the order turned by one a round,
                              compared pooled and each round against itself (bench)"),
    Flag::valued(&["--cmd"], Takes::Field, |o, v| words::set(&mut o.cmd, v), "      --cmd CMD               the shell command a cell runs as {cmd}: scale's compile
                              cell and workload's command, refused when the shell finds
                              no program for its first word (bench)"),
    Flag::valued(&["--clean-cmd"], Takes::Field, |o, v| words::set(&mut o.clean_cmd, v), "      --clean-cmd CMD         the shell command a cell runs as {clean_cmd} before it
                              (bench)"),
    Flag::valued(&["--duration"], Takes::Draw, duration, "      --duration SECS         the seconds a cell's phase holds for as {duration}: sys's
                              session, the cap on workload's command and on --trace's,
                              and how long --attach records (bench, and an arm that
                              records)"),
    Flag::valued(&["--info"], Takes::Draw, |o, v| prism_bench::info_label(&v, &o.info).and_then(|label| words::add(&mut o.info, label)), "      --info [ARM:]KEY=VALUE  a label on the run's _info metric, or on ARM's own sample of
                              prism_arm beside its build, for prism compare --by KEY;
                              repeatable (bench, and an arm that records)"),
    Flag::alone(&["--no-trace"], Takes::Untraced, |o| o.no_trace = true, "      --no-trace              no recorded draws: by default each cell its bench gives one
                              runs once more under montauk, ahead of its timed runs (bench)"),
    Flag::alone(&["--bpf-lines"], Takes::Draw, |o| o.bpf_lines = true, "      --bpf-lines             each recorded draw also samples where inside each BPF program
                              the cycles go, line by line, which perturbs its timings
                              (bench, and an arm that records)"),
    Flag::valued(&["--probes"], Takes::Draw, |o, v| prism_capture::probe_sets(&v).map(|sets| o.probes = sets).map_err(|e| format!("--probes: {e}")), "      --probes LIST           montauk's probe sets each recorded draw arms beside its cell's
                              own: storm, resched, dsq and placed (bench, and an arm that
                              records)"),
    Flag::valued(&["--maps"], Takes::Draw, |o, v| prism_bench::map_words(&v).map(|maps| o.maps = maps).map_err(|e| format!("--maps: {e}")), "      --maps LIST             fields of the loaded scheduler's BPF maps, each MAP or
                              MAP.FIELD, read from outside it once a second over each
                              timed run and each recorded draw, beside a cell's own
                              (bench, and an arm that records)"),
    Flag::alone(&["--plan"], Takes::Bench, |o| o.plan = true, "      --plan                  the run this command line would make, with nothing run and
                              the box not taken: each cell's loads, probes and readings,
                              and each arm's loads, draws and timed runs at each width
                              with the seconds they add up to, and about how long it all
                              takes once its cells have run on this box (bench)"),
    Flag::alone(&["-q", "--quiet"], Takes::Any, |o| o.floor = Level::Warn, "  -q, --quiet                 warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], Takes::Any, |o| o.floor = Level::Debug, "  -v, --verbose               debug lines too"),
    Flag::help(&["-h", "--help"], Takes::Any, "  -h, --help                  this text"),
];

fn settle(o: &mut Opts, v: String) -> Result<(), String> {
    let secs: f64 = v.parse().map_err(|_| format!("--settle {v}: seconds, as in 2 or 0.5"))?;
    if !(0.0..=600.0).contains(&secs) {
        return Err(format!("--settle {v}: from 0 to 600 seconds"));
    }
    words::set(&mut o.settle, Duration::from_secs_f64(secs))
}

fn beside(o: &mut Opts, load: String) -> Result<(), String> {
    background::words(&load)?;
    words::add(&mut o.background, load)
}

fn count(flag: &str, v: &str) -> Result<usize, String> {
    match v.parse::<usize>() {
        Ok(n) if (1..=1000).contains(&n) => Ok(n),
        _ => Err(format!("{flag} {v}: a count from 1 to 1000")),
    }
}

fn duration(o: &mut Opts, v: String) -> Result<(), String> {
    match v.parse::<f64>() {
        Ok(secs) if secs.is_finite() && secs > 0.0 && secs <= 86400.0 => words::set(&mut o.duration, v),
        _ => Err(format!("--duration {v}: seconds above 0 and at most 86400, as in 60")),
    }
}

fn usage() -> String {
    let (line, rest) = (FLAGS.iter().filter(|f| f.takes == Takes::Line), FLAGS.iter().filter(|f| f.takes != Takes::Line));
    format!("{USAGE_HEAD}\n{}\n{USAGE_OPTIONS}\n{}\n{USAGE_TAIL}", words::lines(line), words::lines(rest))
}

fn parse(args: Vec<OsString>) -> Result<Option<Opts>, String> {
    let mut opts = Opts::default();
    let mut given: Vec<&Flag<Opts, Takes>> = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            return Err(format!("{} is not UTF-8", arg.to_string_lossy()));
        };
        match words::read(FLAGS, text, &mut args, &mut opts)? {
            Some(flag) if flag.helps() => return Ok(None),
            Some(flag) => {
                given.push(flag);
                continue;
            }
            None => {}
        }
        match words::option(text).0 {
            "--" => return Err("-- is not PRISM's: the program's name ends PRISM's options, as in prism arm make -j8".into()),
            f if f.starts_with('-') => return Err(format!("unknown option {f}")),
            "vm" if opts.command.is_empty() => return Err("vm comes first and its options after it, as in prism vm show TICKET -v".into()),
            "compare" if opts.command.is_empty() => {
                return Err("compare comes first and its options after it, as in prism compare --json PATH".into());
            }
            "suite" if opts.command.is_empty() => {
                return Err("suite comes first and its options after it, as in prism suite run -v FOLDER".into());
            }
            "old" if opts.command.is_empty() => return Err("old comes first and its options after it, as in prism old make --replace".into()),
            c if opts.command.is_empty() => opts.command = c.to_string(),
            c if opts.command == "bench" && opts.target.is_none() => opts.target = Some(c.to_string()),
            _ if opts.command == "load" || opts.command == "arm" => {
                opts.rest = std::iter::once(OsString::from(text)).chain(args.by_ref()).collect();
                break;
            }
            c => return Err(format!("unexpected argument {c}")),
        }
    }
    if opts.command.is_empty() {
        return Err("no command given".into());
    }
    if !COMMANDS.contains(&opts.command.as_str()) {
        return Err(format!("unknown command {}", opts.command));
    }
    match refused(&opts, &given) {
        Some(refusal) => Err(refusal),
        None => Ok(Some(opts)),
    }
}

/// What a refusal adds where the command takes the option's work another
/// way.
fn instead(flag: &str, command: &str) -> &'static str {
    match (flag, command) {
        ("--background", _) => ": A bench file names its cell's own",
        ("--trace" | "--attach", _) => ": A bench records its own draws",
        ("--mode", "bench") => ": A bench's arm takes its mode from --arm MODE=COMMAND",
        ("--scheduler", "bench") => ": A bench's field is --only, --schedulers or --arm",
        ("--scheduler", "load") => ": load takes the scheduler as its CMD",
        _ => "",
    }
}

/// Why the command line is refused, `given` its options in the order they
/// were written: The first of them its command does not read, naming what
/// takes it, or two that do not go together. An option no one reads
/// changes nothing and says nothing, so a run it was meant to shape goes
/// ahead as another.
fn refused(o: &Opts, given: &[&Flag<Opts, Takes>]) -> Option<String> {
    let command = o.command.as_str();
    let arm = command == "arm";
    let recording = match (o.trace, &o.attach) {
        (_, Some(_)) => Some("--attach"),
        (true, None) => Some("--trace"),
        (false, None) => None,
    };
    let first = |takes: Takes| given.iter().find(|f| f.takes == takes).map(|f| f.name());
    // An arm that records is refused a bench's field by what it records.
    if let Some(flag) = recording.filter(|_| arm) {
        if o.scheduler.is_some() {
            return Some(format!(
                "{flag} records under the scheduler the box runs now, and --scheduler loads one: prism bench workload --cmd records a command under each arm of a field"
            ));
        }
        if o.no_lock || o.scratch || !o.freeze.is_empty() || !o.builds.is_empty() {
            return Some(format!("{flag} records its command as a bench records a draw, the box held, and takes no --no-lock, --scratch, --freeze or --builds"));
        }
        if let Some(given) = first(Takes::Field) {
            return Some(format!("{flag} records one draw of the box as it stands, and {given} sets a bench's field or matrix"));
        }
    }
    if let Some(flag) = given.iter().find(|f| !f.takes.reads(command, recording.is_some())) {
        return Some(format!("{} goes with {}, not {command}{}", flag.name(), flag.takes.said(), instead(flag.name(), command)));
    }
    if o.no_lock && o.scheduler.is_some() {
        return Some("--no-lock goes with an arm that names no scheduler: One that names a scheduler holds the box".into());
    }
    if let Some(flag) = o.line.given() {
        if o.no_lock {
            return Some(format!("{flag} is a word on this run's place in the line, and --no-lock leaves the box to the command"));
        }
        if o.plan {
            return Some(format!("{flag} is a word on a run's place in the line, and --plan runs nothing"));
        }
    }
    if !o.background.is_empty() && o.no_lock {
        return Some("--background loads the box, so it goes with an arm that holds it, and --no-lock leaves the lock to the command".into());
    }
    if let Some(name) = &o.attach {
        if !o.rest.is_empty() {
            return Some("--attach records a program already running, and takes no command beside it".into());
        }
        if o.duration.is_none() {
            return Some("--attach takes --duration, the seconds to record for".into());
        }
        if name.is_empty() || name.contains(|c: char| c == '/' || c == ',' || c.is_whitespace()) {
            return Some(format!("--attach {name}: one process name as ps prints it, or a part of one, with no path, comma or blank"));
        }
    }
    if !arm {
        return None;
    }
    // An arm loads only the scheduler it names, and records only under
    // --trace or --attach.
    match recording {
        Some(flag) => [("--mode", o.mode.is_some()), ("--settle", o.settle.is_some())]
            .into_iter()
            .find(|(_, given)| *given)
            .map(|(given, _)| format!("{flag} records under the scheduler the box runs now, and {given} is for one PRISM loads")),
        None if o.settle.is_some() && o.scheduler.is_none() => {
            Some("--settle goes with an arm that names a scheduler: One that names none loads nothing to settle".into())
        }
        None => first(Takes::Draw).map(|given| format!("{given} goes with an arm that records, under --trace or --attach, and this one names neither")),
    }
}

/// What every command does ahead of its own work: stdout left to its answer
/// where it prints one, the floor its line set, its place in the line asked
/// for where it takes one, and the guard its children end under. None of them
/// leaves a core file, which under another PRISM is that one's to say.
fn open(answers: bool, floor: Option<Level>, asks: Option<&Asks>) -> guard::Guard {
    if answers {
        log::to_stderr();
    }
    if let Some(floor) = floor {
        log::set_floor(floor);
    }
    if let Some(asks) = asks {
        line::ask(asks.clone());
    }
    let guard = guard::install();
    if let Err(e) = guard::stop_with_parent() {
        log::warn(format!("PRISM will not stop with its launcher: {e}"));
    }
    if !log::is_child()
        && let Err(e) = child::core_files(false)
    {
        log::warn(format!("what a crash leaves is the box's own to say: {e}"));
    }
    guard
}

fn main() {
    journal::stand_watch();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "vm") {
        end(vm::run(&args[1..]))
    }
    if args.first().is_some_and(|a| a == "suite") {
        end(suite::run(&args[1..]))
    }
    if args.first().is_some_and(|a| a == "old") {
        end(old::run(&args[1..]))
    }
    if args.first().is_some_and(|a| a == "compare") {
        let asked = compare::parsed(&args[1..]).unwrap_or_else(|stop| end(Err(stop)));
        let _guard = open(true, asked.floor, None);
        end(compare::run(&asked))
    }
    if args == ["--version"] {
        println!("{VERSION}");
        return;
    }
    let opts = words::asked("prism", &usage(), parse(args)).unwrap_or_else(|stop| end(Err(stop)));
    let _guard = open(opts.json || opts.plan, Some(opts.floor), Some(&opts.line));
    carry::take();
    end(match opts.command.as_str() {
        "state" => Ok(state(&opts)),
        "queue" => queue::run(&opts),
        "load" => load(&opts),
        "unload" => unload(&opts),
        "arm" => arm(&opts),
        // parse lets no other command by.
        _ => bench::run(&opts),
    })
}

/// Run PRISM again under sudo, from the start, when a command needs root.
/// Every program the command line names goes as the path the invoking
/// user's PATH finds: sudo may set a PATH of its own, and both halves of a
/// run must name the same files. This PRISM's environment is left for the
/// one sudo starts, whose commands as the invoking user start from it.
/// `builds` says each --arm is a shell command.
fn elevate(o: &Opts, builds: bool) -> ! {
    let exe = std::env::current_exe().unwrap_or_else(|e| log::die(format!("PRISM cannot name its own binary: {e}")));
    let args = resolved(&std::env::args().skip(1).collect::<Vec<_>>(), &o.command, builds);
    if let Err(e) = carry::leave() {
        log::warn(format!("this environment does not cross sudo, and the run's commands start without it: {e}"));
    }
    log::debug(format!("elevating: sudo {} {}", exe.display(), args.join(" ")));
    let err = guard::exec(Command::new("sudo").arg(exe).args(&args));
    log::die(format!("sudo did not run: {err}"))
}

/// `word` as the file PATH finds for it, when it is a bare program name
/// PATH holds.
fn program(word: &str) -> String {
    if word.contains('/') || word.starts_with('~') {
        return word.to_string();
    }
    tools::on_path(word).map_or_else(|| word.to_string(), |p| p.to_string_lossy().into_owned())
}

/// A shell-quoted command with its first word resolved as `program` does.
fn command_resolved(command: &str) -> String {
    match prism_arms::split(command) {
        Ok(mut words) if !words.is_empty() && program(&words[0]) != words[0] => {
            words[0] = program(&words[0]);
            words.iter().map(|w| tools::quote(w)).collect::<Vec<_>>().join(" ")
        }
        _ => command.to_string(),
    }
}

/// The program a shell command runs first: Its first word as the shell
/// splits it, past the NAME=VALUE assignments ahead of it.
fn program_of(command: &str) -> Option<String> {
    prism_arms::split(command).ok()?.into_iter().find(|w| !assigns(w))
}

/// Whether the shell runs `word` as it is written: No expansion, operator or
/// glob in it for the shell to read first.
fn plain(word: &str) -> bool {
    !word.starts_with('~') && !word.chars().any(|c| "$`()<>|&;*?[]{}".contains(c))
}

/// Whether `word` sets a variable for the command after it, as NAME=VALUE.
fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| tools::identifier(name))
}

/// What a shell, run as `user` where one is given, finds for `program`: The
/// file it runs, or the program's own name for a builtin or keyword. None
/// where it finds nothing.
fn shell_finds(program: &str, user: Option<&User>) -> Option<String> {
    let mut spawn = Spawn::new(["/bin/sh", "-c", "command -v -- \"$1\"", "sh", program]);
    if let Some(u) = user {
        spawn = spawn.as_user(u);
    }
    let out = spawn.output().ok()?;
    let found = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.ended.code == Some(0) && !found.is_empty()).then_some(found)
}

/// A shell command with its program as the file the shell runs for it, where
/// the program is a plain word after plain assignments: Any other command
/// goes as it is.
fn shell_resolved(command: &str) -> String {
    let Some(program) = program_of(command).filter(|p| plain(p)) else { return command.to_string() };
    let Some(file) = shell_finds(&program, None).filter(|f| f.starts_with('/') && *f != program) else {
        return command.to_string();
    };
    let mut at = 0;
    for raw in command.split_whitespace() {
        let start = at + command[at..].find(raw).unwrap_or(0);
        at = start + raw.len();
        if assigns(raw) {
            continue;
        }
        if raw == program {
            return format!("{}{}{}", &command[..start], tools::quote(&file), &command[at..]);
        }
        break;
    }
    command.to_string()
}

/// `args` with each program they name resolved: The schedulers --schedulers
/// and --only list, the first word of --arm's and --scheduler's commands and
/// of --background's where it is no workload of PRISM's, the program --cmd's
/// and --clean-cmd's shell commands run first, as each --arm's where the
/// arms are `builds`, and the program load and arm run, whose words after
/// it are its own.
fn resolved(args: &[String], command: &str, builds: bool) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut commanded = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if !arg.starts_with('-') {
            if commanded && (command == "load" || command == "arm") {
                out.push(program(arg));
                out.extend(args[i..].iter().cloned());
                break;
            }
            commanded = true;
            out.push(arg.clone());
            continue;
        }
        let (flag, written) = words::option(arg);
        if !words::flag(FLAGS, flag).is_some_and(Flag::reads_value) {
            out.push(arg.clone());
            continue;
        }
        let value = match written {
            Some(v) => v,
            None => {
                out.push(arg.clone());
                let Some(v) = args.get(i) else { break };
                i += 1;
                v.as_str()
            }
        };
        let value = match flag {
            "--schedulers" | "--only" => value.split(',').map(|n| program(n.trim())).collect::<Vec<_>>().join(","),
            "--arm" => match value.split_once('=') {
                Some((mode, cmd)) => format!("{mode}={}", if builds { shell_resolved(cmd) } else { command_resolved(cmd) }),
                None => value.to_string(),
            },
            "--scheduler" => command_resolved(value),
            "--background" if !background::words(value).is_ok_and(|words| background::carried(&words[0])) => command_resolved(value),
            "--cmd" | "--clean-cmd" => shell_resolved(value),
            _ => value.to_string(),
        };
        out.push(if written.is_some() { format!("{flag}={value}") } else { value });
    }
    out
}

fn intro(command: &str, mode: Option<&str>) {
    let mode = mode.map(|m| format!(" [mode={m}]")).unwrap_or_default();
    log::intro(format!("prism {command} v{VERSION}{mode}"));
}

/// The invoking user, the run's layout and its log file.
fn setup(command: &str, o: &Opts) -> Result<(User, Layout), Stop> {
    let me = invoking()?;
    let layout = Layout::for_user(&me);
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return Err(setup_error(why));
    }
    if let Err(e) = log::start(&format!("prism-{command}"), &layout.tmp, o.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    Ok((me, layout))
}

/// A command's end short of its work: The exit code, its reason said where
/// it arose, ahead of what the command undoes on its way out.
struct Stop(i32);

/// What a command ends with: Its exit code, or the stop that cut it short.
type Ends = Result<i32, Stop>;

/// Leave with what a command ended with, once every undo has run.
fn end(ends: Ends) -> ! {
    guard::exit(ends.unwrap_or_else(|Stop(code)| code))
}

/// A setup error, said.
fn setup_error(msg: impl std::fmt::Display) -> Stop {
    log::error(msg);
    Stop(2)
}

/// A failure of the work itself, said.
fn failed(msg: impl std::fmt::Display) -> Stop {
    log::error(msg);
    Stop(1)
}

fn invoking() -> Result<User, Stop> {
    User::invoking().map_err(|e| setup_error(format!("the invoking user: {e}")))
}

/// The scheduler a PRISM load left running, when one runs: It holds the box
/// lock until it unloads.
fn live_load() -> Option<Record> {
    Record::read(&paths::loaded()).ok().flatten().filter(Record::alive)
}

/// The box lock, waited for while a guest or another run holds it and refused
/// while a scheduler PRISM loaded does: None where the run goes under the
/// hold of the process that started it.
fn take_box(me: &User) -> Result<Option<BoxLock>, Stop> {
    if let Some(r) = live_load() {
        return Err(setup_error(format!("PRISM holds {} from a load (pid {}); unload it first", r.ops, r.pid)));
    }
    let path = paths::box_lock(&me.home);
    match BoxLock::take(&path, Some(me)) {
        Ok(Hold::Never(name)) => Err(never(&name)),
        Ok(hold) => Ok(hold.own()),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Err(setup_error(e)),
        Err(e) => Err(setup_error(format!("the box lock {}: {e}", path.display()))),
    }
}

fn never(name: &str) -> Stop {
    log::warn(format!("{name} did not pass, so this run does not start"));
    Stop(line::NEVER)
}

/// What a run ends with whose command `ended` so: 0 for its 0, its own 77 or
/// 78 and 1 for any other end.
fn answer(ended: &Ended) -> i32 {
    ended.code.filter(|code| [0, line::NEVER, line::PARTLY].contains(code)).unwrap_or(1)
}

fn print_json(doc: Json) {
    print_out(&doc.render());
}

fn print_out(line: &str) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn mode_tag(mode: Option<&str>) -> String {
    mode.map(|m| format!(" ({m})")).unwrap_or_default()
}

fn events_json(events: &[(String, u64)]) -> Json {
    Json::obj(events.iter().map(|(name, value)| (name.as_str(), Json::Int(i64::try_from(*value).unwrap_or(i64::MAX)))))
}

fn record_json(r: &Record) -> Json {
    Json::obj([
        ("ops", Json::str(&r.ops)),
        ("mode", Json::opt_str(r.mode.clone())),
        ("pid", Json::Int(i64::from(r.pid))),
        ("running", Json::Bool(r.alive())),
        ("command", Json::Arr(r.argv.iter().map(Json::str).collect())),
        ("stdout", Json::str(r.stdout.to_string_lossy())),
        ("set_aside", Json::opt_str(r.unit.clone())),
    ])
}

fn ended_json(e: &Ended) -> Json {
    Json::obj([
        ("code", Json::opt_int(e.code.map(i64::from))),
        ("signal", Json::opt_int(e.signal.map(i64::from))),
        ("sent", Json::opt_int(e.sent.map(i64::from))),
    ])
}

fn unloaded_json(u: &Unloaded) -> Json {
    Json::obj([
        ("ops", Json::str(&u.ops)),
        ("sent", Json::opt_int(u.sent.map(i64::from))),
        ("unregistered", Json::Bool(u.unregistered)),
        ("events", events_json(&u.events)),
    ])
}

fn say_events(u: &Unloaded) {
    let mut events = u.events.clone();
    events.sort();
    let text: Vec<String> = events.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let text = if text.is_empty() { "none read".to_string() } else { text.join(" ") };
    log::info(format!("{}: sched_ext events at stop: {text}", u.ops));
}

/// Who holds the box, and the lock's path: The kernel's read of the lock,
/// and the scheduler a load left where the read comes to it or to a process
/// that is not this user's to see, since a load hands its lock to its
/// scheduler and PRISM's record names that one. Whether a scheduler is the
/// load's is said beside it.
fn box_holder() -> io::Result<(PathBuf, Option<(Holder, bool)>)> {
    let path = paths::box_lock(&User::invoking()?.home);
    let held = boxlock::holder(&path).map(|by| match live_load() {
        Some(r) if by.name.is_empty() || by.pid == r.pid => (Holder::of(r.pid), true),
        _ => (by, false),
    });
    Ok((path, held))
}

fn holder_json(path: &Path, by: &Holder, loaded: bool) -> Json {
    let epoch = |at: Option<SystemTime>| Json::opt_int(at.and_then(|at| at.duration_since(UNIX_EPOCH).ok()).and_then(|d| i64::try_from(d.as_secs()).ok()));
    Json::obj([
        ("path", Json::str(path.to_string_lossy())),
        ("pid", Json::Int(i64::from(by.pid))),
        ("name", Json::str(&by.name)),
        ("command", Json::str(by.command())),
        ("started", epoch(by.started())),
        ("since", epoch(by.since())),
        ("loaded", Json::Bool(loaded)),
    ])
}

fn state(o: &Opts) -> i32 {
    let sx = SchedExt::system();
    let record = Record::read(&paths::loaded());
    let held_box = box_holder();
    if o.json {
        let held = match &record {
            Ok(Some(r)) => record_json(r),
            _ => Json::Null,
        };
        let holder = match &held_box {
            Ok((path, Some((by, loaded)))) => holder_json(path, by, *loaded),
            _ => Json::Null,
        };
        print_json(Json::obj([
            ("arm", Json::str(sx.arm())),
            ("ops", Json::opt_str(sx.ops())),
            ("state", Json::opt_str(sx.state())),
            ("held", held),
            ("box", holder),
            ("events", events_json(&sx.events())),
        ]));
        return 0;
    }
    intro("state", None);
    log::info(format!("ARM: {}", sx.arm()));
    log::info(format!("SCHED_EXT: {}", sx.state().unwrap_or_else(|| "absent".into())));
    match &record {
        Ok(Some(r)) => {
            let running = if r.alive() { "running" } else { "gone" };
            let aside = r.unit.as_ref().map(|unit| format!(", {unit} set aside until the unload")).unwrap_or_default();
            log::info(format!("HELD BY PRISM: {}{}, pid {} ({running}){aside}", r.ops, mode_tag(r.mode.as_deref()), r.pid));
        }
        Ok(None) => log::info("HELD BY PRISM: none"),
        Err(e) => log::warn(format!("HELD BY PRISM: unreadable, {e}")),
    }
    match &held_box {
        Ok((_, None)) => log::info("BOX: free"),
        Ok((_, Some((by, false)))) => log::info(format!("BOX: held by {}", by.said())),
        Ok((_, Some((by, true)))) => log::info(format!("BOX: held by {}, the scheduler a load left: prism unload frees it", by.said())),
        Err(e) => log::warn(format!("BOX: unreadable, {e}")),
    }
    0
}

fn load_spec(argv: Vec<OsString>, mode: Option<String>, settle: Duration, me: &User, layout: &Layout) -> LoadSpec {
    let stamp = log::stamp();
    let name = Path::new(&argv[0]).file_name().map(|n| file_safe(&n.to_string_lossy())).unwrap_or_default();
    let stdout = layout.cache.join("sched-stdout").join(format!("sched-{name}-{stamp}.stdout"));
    let stderr = layout.cache.join(format!("sched-{name}-{stamp}.stderr"));
    LoadSpec { mode, owner: Some(me.clone()), settle, one: Some(paths::scheduler_lock()), ..LoadSpec::new(argv, stdout, stderr) }
}

/// File a loaded scheduler's stdout beneath its scheduler's folder, now that
/// the kernel named it.
fn file_stdout(loaded: &mut Loaded, me: &User, layout: &Layout) {
    let Some(name) = loaded.stdout().file_name().map(PathBuf::from) else {
        return;
    };
    let dest = layout.cache.join(Layout::subject(Some(loaded.ops()), loaded.mode())).join("sched-stdout").join(name);
    if let Err(e) = loaded.move_stdout(&dest, Some(me)) {
        log::warn(format!("its stdout stays at {}: {e}", loaded.stdout().display()));
    }
}

fn load_failed(e: &LoadError) -> Stop {
    log::error(e);
    Stop(match e {
        LoadError::Failed { tail, .. } => {
            if !tail.is_empty() {
                log::blank();
                for line in tail.lines() {
                    log::raw(line);
                }
                log::blank();
            }
            1
        }
        LoadError::Interrupted => 1,
        LoadError::Busy(_) | LoadError::Taken(_) | LoadError::Unit(_) | LoadError::Spawn(_) => 2,
    })
}

fn load(o: &Opts) -> Ends {
    if o.rest.is_empty() {
        let _ = writeln!(io::stderr(), "prism: load takes the scheduler's command: prism load [OPTIONS] CMD...");
        return Ok(2);
    }
    if !user::is_root() {
        elevate(o, false);
    }
    intro("load", o.mode.as_deref());
    let (me, layout) = setup("load", o)?;
    let record_path = paths::loaded();
    let ended = match Record::read(&record_path).map_err(setup_error)? {
        Some(r) if r.alive() => return Err(setup_error(format!("PRISM already holds {} (pid {}); unload it first", r.ops, r.pid))),
        found => found,
    };
    let lock = take_box(&me)?;
    let sx = SchedExt::system();
    // A scheduler an earlier load left has ended by itself, and the unit
    // that load set aside is still stopped: It starts first, under the box
    // lock, so this load finds the box as that one found it.
    if let Some(r) = ended {
        if let Some(unit) = &r.unit {
            log::info(format!("{} from an earlier load has ended: starting {unit}, which that load set aside", r.ops));
            unit::put_back(&sx, unit, false);
        }
        let _ = fs::remove_file(&record_path);
    }
    let mut spec = load_spec(o.rest.clone(), o.mode.clone(), o.settle.unwrap_or(SETTLE), &me, &layout);
    spec.aside = Some(unit::For::Load);
    // Under the hold of the process that started this load there is no lock
    // to hand on: The scheduler holds the box for as long as that hold does.
    if let Some(lock) = &lock {
        spec.keep = Some(lock.share().map_err(|e| setup_error(format!("the box lock {}: {e}", lock.path().display())))?);
    }
    let mut loaded = prism_sched::load(&sx, spec).map_err(|e| load_failed(&e))?;
    file_stdout(&mut loaded, &me, &layout);
    if let Err(e) = loaded.record().write(&record_path) {
        log::error(format!("{}: {e}; taking {} down", record_path.display(), loaded.ops()));
        say_events(&loaded.stop(&sx, UNLOAD));
        return Ok(2);
    }
    let record = loaded.detach();
    log::info(format!("LOADED: {}{}, pid {}", record.ops, mode_tag(record.mode.as_deref()), record.pid));
    log::info(format!("STDOUT: {}", record.stdout.display()));
    if let Some(unit) = &record.unit {
        log::info(format!("SET ASIDE: {unit}, which the unload starts again"));
    }
    match &lock {
        Some(lock) => log::info(format!("BOX LOCK: {}, held until it unloads", lock.path().display())),
        None => log::info("BOX LOCK: held by the process that started this load, for as long as it holds it"),
    }
    if o.json {
        print_json(record_json(&record));
    }
    log::finish();
    Ok(0)
}

/// The box lock an unload holds while it starts `unit`, which its load set
/// aside under that lock. A scheduler that still runs holds the lock through
/// the share its load handed it, and that hold is taken beside it, so the
/// box is no other run's between the scheduler's end and the unit's start.
/// One that has ended let the lock go, and the box is waited for like any
/// run's. None where the run goes under the hold of the process that
/// started it.
fn box_for_unit(unit: &str, record: &Record, me: &User) -> Result<Option<BoxLock>, Stop> {
    let path = paths::box_lock(&me.home);
    if record.alive() {
        match BoxLock::beside(&path, record.pid) {
            Ok(Some(lock)) => return Ok(Some(lock)),
            Ok(None) => {}
            Err(e) => {
                log::warn(format!(
                    "the box is another run's to take between {}'s end and {unit}'s start, since its hold on the box lock is not this run's to take: {e}",
                    record.ops
                ));
                return Ok(None);
            }
        }
    }
    match BoxLock::take(&path, Some(me)) {
        Ok(hold) => Ok(hold.own()),
        Err(e) => Err(setup_error(format!("the box lock {}: {e}", path.display()))),
    }
}

fn unload(o: &Opts) -> Ends {
    let record_path = paths::loaded();
    let Some(record) = Record::read(&record_path).map_err(setup_error)? else {
        intro("unload", None);
        log::info("UNLOADED: nothing; PRISM holds no scheduler");
        if o.json {
            print_json(Json::obj([("unloaded", Json::Null)]));
        }
        return Ok(0);
    };
    if !user::is_root() {
        elevate(o, false);
    }
    intro("unload", None);
    let (me, _) = setup("unload", o)?;
    let sx = SchedExt::system();
    let gone = !record.alive();
    let _box = match &record.unit {
        Some(unit) => box_for_unit(unit, &record, &me)?,
        None => None,
    };
    let out = prism_sched::unload(&sx, &record, STOP_BOUND, UNLOAD);
    let _ = fs::remove_file(&record_path);
    let _ = fs::remove_file(&record.stderr);
    say_events(&out);
    let code = if out.unregistered {
        let note = if gone { "; its process had already ended" } else { "" };
        log::info(format!("UNLOADED: {}{note}", out.ops));
        0
    } else {
        log::error(format!("sched_ext still holds {} after its stop", out.ops));
        1
    };
    if o.json {
        print_json(Json::obj([("unloaded", unloaded_json(&out))]));
    }
    log::finish();
    Ok(code)
}

/// A fresh folder of the invoking user's for what goes with a command, gone
/// with all it holds as the command's run ends.
fn scratch_dir(me: &User, layout: &Layout) -> Result<(PathBuf, Cleanup), String> {
    tree::passing(&layout.tmp.join("scratch"), me).map_err(|e| format!("scratch: {e}"))
}

/// Where a run keeps the trees it was sent with.
fn sent(me: &User) -> PathBuf {
    Layout::for_user(me).tmp.join("sent")
}

/// Each of `folders` as it stands now, for a command to find at its path. A
/// box that lays nothing for a command is found out here, ahead of any wait.
fn frozen(folders: &[PathBuf], me: &User) -> Result<Vec<Frozen>, String> {
    if folders.is_empty() {
        return Ok(Vec::new());
    }
    let (held, _) = tree::passing(&sent(me), me)?;
    let mut taken = Vec::with_capacity(folders.len());
    for folder in folders {
        taken.push(Frozen::take(folder, held.join(taken.len().to_string()), me)?);
    }
    let over: Vec<Laid> = taken.iter().map(Frozen::over).collect();
    Spawn::new(["true"]).as_user(me).laid(&over).run().map_err(|e| format!("no command finds a folder as it was: {e}"))?;
    Ok(taken)
}

/// What a command that starts now finds `taken` by.
fn laid<'a>(taken: impl IntoIterator<Item = &'a Frozen>, me: &User) -> Result<Vec<Laid>, String> {
    taken.into_iter().map(|copy| copy.laid(me)).collect::<Result<Vec<_>, _>>().map(|all| all.concat())
}

/// What an arm's command runs within.
struct Within<'a> {
    /// Its stdout goes to stderr, as PRISM's own log does.
    json: bool,
    /// The arm's hold on the box, where it is the arm's own.
    held: Option<&'a BoxLock>,
    /// Whether the arm names its scheduler.
    names: bool,
    /// The TMPDIR the arm made it.
    scratch: Option<&'a Path>,
    /// What it finds laid over the box's own files.
    laid: &'a [Laid],
    /// The loads up beside it.
    loads: &'a [background::Load],
}

/// Run `argv` as the invoking user to its end, reading the kernel log as it
/// runs. The run sleeps until the command ends or the kernel logs its next
/// line.
/// Where the arm holds the box, a process the command or a load beside it
/// started that waits on that hold would wait with no end: The command is
/// stopped, and the error says so, with the flag that leaves the lock to it
/// where one does.
fn run_watched(argv: &[OsString], me: &User, watch: Option<&mut Watch>, within: &Within) -> Result<Ended, String> {
    let stdout = if within.json {
        let fd = io::stderr().as_fd().try_clone_to_owned().map_err(|e| format!("did not start: {e}"))?;
        Output::File(File::from(fd))
    } else {
        Output::Inherit
    };
    let mut spawn = Spawn::new(argv).as_user(me).stdout(stdout).laid(within.laid);
    if let Some(dir) = within.scratch {
        spawn = spawn.env("TMPDIR", dir);
    }
    // The lock's file is watched from ahead of the command's start, so no
    // open the command makes of it goes untold.
    let mut waiting = within.held.map(BoxLock::waiting);
    let mut child = spawn.start().map_err(|e| format!("did not start: {e}"))?;
    let mut watch = watch;
    while child.running() && !guard::exiting() {
        // The log is read ahead of the wait, so it reads ready at the
        // kernel's next line and not before.
        if let Some(w) = watch.as_deref_mut() {
            let _ = w.check();
        }
        let mut wait = Duration::MAX;
        if let Some(waiting) = waiting.as_mut() {
            if let Some(pid) = waiting.among(|| [child.members(), background::members(within.loads)].concat()) {
                let name = fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
                let its = child.members().contains(&pid);
                child.stop();
                let (whose, way) = match (its, within.names) {
                    (false, _) => ("a load beside it", "a load runs under the arm's hold and takes no lock itself"),
                    (true, false) => ("it", "prism arm --no-lock leaves the lock to the command"),
                    (true, true) => ("it", "an arm that names a scheduler holds the box, and no command that takes the lock itself runs under one"),
                };
                return Err(format!(
                    "stopped, since {} (pid {pid}), which {whose} started, waits on the box lock this arm holds and would with no end: {way}",
                    name.trim()
                ));
            }
            wait = waiting.ask();
        }
        let mut events = Vec::with_capacity(2);
        events.extend(watch.as_deref().map(Watch::event));
        events.extend(waiting.as_ref().and_then(|w| w.event()));
        child::wait_any([&child], &events, wait);
    }
    guard::halt_if_exiting();
    if let Some(w) = watch {
        let _ = w.check();
    }
    child.wait().map_err(|e| e.to_string())
}

/// An arm that records: Its command, or the running program --attach names,
/// as the one draw of PRISM's arm bench, under the scheduler the box runs
/// now.
fn recorded(o: &Opts) -> Ends {
    let (cmd, cell) = match &o.attach {
        Some(name) => (name.clone(), "running"),
        None => {
            let words: Option<Vec<String>> = o.rest.iter().map(|w| w.to_str().map(tools::single_quoted)).collect();
            let Some(words) = words else {
                let _ = writeln!(io::stderr(), "prism: --trace runs its command through sh, and a word of it is not UTF-8");
                return Ok(2);
            };
            (words.join(" "), "command")
        }
    };
    bench::run(&Opts { cmd: Some(cmd), cells: Some(cell.into()), ..o.clone() })
}

fn arm(o: &Opts) -> Ends {
    if o.rest.is_empty() && o.attach.is_none() {
        let _ = writeln!(io::stderr(), "prism: arm takes the command to run: prism arm [OPTIONS] CMD...");
        return Ok(2);
    }
    if let Some(lack) = background::lacks(&o.background) {
        let _ = writeln!(io::stderr(), "prism: {lack}");
        return Ok(2);
    }
    if o.core_files {
        child::core_files(true).map_err(|e| setup_error(format!("--core-files: {e}")))?;
    }
    if o.trace || o.attach.is_some() {
        return recorded(o);
    }
    let scheduler: Option<Vec<OsString>> = match &o.scheduler {
        None => None,
        Some(text) => match prism_arms::split(text) {
            Ok(words) if !words.is_empty() => Some(words.into_iter().map(OsString::from).collect()),
            Ok(_) => {
                let _ = writeln!(io::stderr(), "prism: --scheduler is empty");
                return Ok(2);
            }
            Err(e) => {
                let _ = writeln!(io::stderr(), "prism: --scheduler: {e}");
                return Ok(2);
            }
        },
    };
    // EEVDF is an arm by its name: The kernel's own, with no scheduler loaded.
    let eevdf = scheduler.as_ref().is_some_and(|words| matches!(words.as_slice(), [one] if prism_arms::kernels_own(&one.to_string_lossy())));
    if scheduler.is_some() && !user::is_root() {
        elevate(o, false);
    }
    intro("arm", o.mode.as_deref());
    let (me, layout) = setup("arm", o)?;
    let taken = frozen(&o.freeze, &me).map_err(|e| setup_error(format!("--freeze: {e}")))?;
    let mut builds = Builds::of(&o.builds, &taken, &me).map_err(|e| setup_error(format!("--builds: {e}")))?;
    let lock = match live_load() {
        Some(r) if o.no_lock => {
            return Err(setup_error(format!(
                "{} from PRISM's load (pid {}) keeps the box lock until an unload, so a command that takes the lock itself would wait for one: unload it first",
                r.ops, r.pid
            )));
        }
        Some(r) if scheduler.is_none() => {
            log::info(format!("{} from PRISM's load (pid {}) holds the box: the run goes under it", r.ops, r.pid));
            None
        }
        _ if o.no_lock => {
            log::info("the box lock is left to the command (--no-lock)");
            None
        }
        _ => take_box(&me)?,
    };
    let sx = SchedExt::system();
    let mut watch = if user::is_root() {
        match Watch::open(Path::new(prism_sched::KMSG)) {
            Ok(watch) => Some(watch),
            Err(e) => {
                log::warn(format!("the kernel log goes unwatched: {e}"));
                None
            }
        }
    } else {
        None
    };
    let on_eevdf = match eevdf {
        true => Some(prism_sched::eevdf(&sx, Some(&paths::scheduler_lock())).map_err(setup_error)?),
        false => None,
    };
    let mut loaded = match scheduler {
        Some(argv) if !eevdf => {
            let mut spec = load_spec(argv, o.mode.clone(), o.settle.unwrap_or(SETTLE), &me, &layout);
            spec.aside = Some(unit::For::Arm);
            let mut loaded = prism_sched::load(&sx, spec).map_err(|e| load_failed(&e))?;
            file_stdout(&mut loaded, &me, &layout);
            Some(loaded)
        }
        _ => None,
    };
    let set_aside = loaded.as_ref().and_then(Loaded::unit).or(on_eevdf.as_ref().and_then(Eevdf::unit)).map(String::from);
    let scratch = o.scratch.then(|| scratch_dir(&me, &layout)).transpose().map_err(setup_error)?;
    if let Some((dir, _)) = &scratch {
        log::info(format!("SCRATCH: {}, the command's TMPDIR, removed when the arm ends", dir.display()));
    }
    let arm = loaded.as_ref().map_or_else(|| sx.arm(), |l| l.ops().to_string());
    log::section(&arm, "run");
    log::info(format!("CMD: {}", o.rest.iter().map(|word| tools::quote(&word.to_string_lossy())).collect::<Vec<_>>().join(" ")));
    let laid = laid(&taken, &me).map_err(|e| setup_error(format!("--freeze: {e}")))?;
    let loads = background::start(&o.background, &me, &laid).map_err(setup_error)?;
    let within = Within {
        json: o.json,
        held: lock.as_ref(),
        names: o.scheduler.is_some(),
        scratch: scratch.as_ref().map(|(dir, _)| dir.as_path()),
        laid: &laid,
        loads: &loads,
    };
    if let Some(builds) = builds.as_mut() {
        builds.starts(&me).map_err(|e| setup_error(format!("--builds: {e}")))?;
    }
    let stood = Stood::now(left::declared(&me), &me);
    let edge = Edge::now();
    let ran = run_watched(&o.rest, &me, watch.as_mut(), &within);
    let passed = ran.as_ref().is_ok_and(|ended| answer(ended) == 0);
    let built = builds.filter(|_| passed).map_or(Ok(Vec::new()), |builds| builds.ended(&me));
    let beside = edge.until_now(&arm);
    let loads = background::end(loads);
    // The command and what it left are gone, and its directory goes now.
    if let Some((_, cleanup)) = scratch {
        guard::undo_now(cleanup);
    }
    let left = stood.until_now(&paths::box_lock(&me.home));
    let ejected = match loaded.as_mut() {
        Some(l) => l.ejected(&sx),
        None => {
            let now = sx.arm();
            (now != arm).then(|| format!("gave way to '{now}' during the run"))
        }
    }
    .or_else(|| watch.as_ref().and_then(|w| w.crash().map(String::from)));
    let unloaded = loaded.map(|l| l.stop(&sx, UNLOAD));
    if let Some(held) = on_eevdf {
        held.end();
    }
    if let Some(w) = watch.as_mut() {
        let path = layout.cache.join("dmesg").join(format!("{}.log", log::stamp()));
        if let Err(e) = w.save(&path, &arm, Some(&me)) {
            log::warn(format!("the kernel log was not saved: {e}"));
        }
    }
    match &ran {
        Ok(ended) => log::info(format!("COMMAND: {ended}")),
        Err(e) => log::error(format!("COMMAND: {e}")),
    }
    match &built {
        Ok(built) => built.iter().for_each(|(program, build)| log::info(format!("BUILT: {}, {}", program.display(), build.said()))),
        Err(e) => log::error(format!("--builds: {e}")),
    }
    if let Some(beside) = &beside {
        log::info(format!("OTHER WORK: {}", beside.said()));
    }
    if let Some(left) = &left {
        left.say();
    }
    for load in loads.iter().filter(|load| !load.held) {
        log::error(format!("BACKGROUND: {} {} before the command did, which ran on without it", load.said, load.ended));
    }
    if let Some(why) = &ejected {
        log::error(format!("EJECTED: {arm} {why}"));
    }
    if let Some(u) = &unloaded {
        say_events(u);
        if !u.unregistered {
            log::error(format!("sched_ext still holds {} after its stop", u.ops));
        }
    }
    let held = ejected.is_none() && built.is_ok() && unloaded.as_ref().is_none_or(|u| u.unregistered) && loads.iter().all(|load| load.held);
    let code = match &ran {
        _ if !held => 1,
        Ok(e) => answer(e),
        Err(_) => 2,
    };
    if o.json {
        let doc = [
            ("arm", Json::str(&arm)),
            ("mode", Json::opt_str(o.mode.clone())),
            ("command", Json::Arr(o.rest.iter().map(|a| Json::str(a.to_string_lossy())).collect())),
            ("exit", ran.as_ref().map_or(Json::Null, ended_json)),
            (
                "background",
                Json::Arr(
                    loads
                        .iter()
                        .map(|load| Json::obj([("load", Json::str(&load.said)), ("held", Json::Bool(load.held)), ("exit", ended_json(&load.ended))]))
                        .collect(),
                ),
            ),
            (
                "built",
                Json::Arr(
                    built.iter().flatten().map(|(program, build)| Json::obj([("program", Json::str(program.to_string_lossy())), ("build", bench::build_json(build))])).collect(),
                ),
            ),
            ("ejected", Json::opt_str(ejected.clone())),
            ("unloaded", unloaded.as_ref().map_or(Json::Null, unloaded_json)),
            ("set_aside", Json::opt_str(set_aside)),
            ("kernel_crash", Json::opt_str(watch.as_ref().and_then(|w| w.crash().map(String::from)))),
        ];
        print_json(Json::obj(doc.into_iter().chain(beside::fields(beside.as_ref())).chain(left::fields(left.as_ref()))));
    }
    log::finish();
    Ok(code)
}
