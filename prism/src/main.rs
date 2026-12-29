//! prism: Loads a sched_ext scheduler, runs a command or a bench under it
//! and leaves the box as it found it.
#![forbid(unsafe_code)]

mod background;
mod bench;
mod compare;
mod guests;
mod inside;
mod json;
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
use std::fs::{self, DirBuilder, File};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use json::Json;
use prism_core::boxlock::{self, BoxLock, Hold, Holder};
use prism_core::carry;
use prism_core::child::{self, Ended, Output, Spawn};
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::journal;
use prism_core::line::{self, Asks};
use prism_core::log::{self, Level};
use prism_core::tools;
use prism_core::user::{self, User};
use prism_records::{Layout, file_safe};
use prism_sched::{Eevdf, LoadError, LoadSpec, Loaded, Record, SchedExt, Unloaded, Watch, unit};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The scheduler a load left for an unload. /run is cleared at boot, as the
/// scheduler is.
const RECORD: &str = "/run/prism/loaded";

/// The box lock, under the invoking user's home: One for every bench, guest
/// and suite, so no two of them share the box.
const BOX_LOCK: &str = ".cache/prism/box.lock";

/// The lock a run holds for as long as a scheduler it loaded is sched_ext's:
/// Root's, as every load is.
const SCHEDULER_LOCK: &str = "/run/prism/scheduler.lock";


const STOP_BOUND: Duration = Duration::from_secs(3);
const UNLOAD: Duration = Duration::from_secs(5);

const USAGE: &str = "usage: prism COMMAND [OPTIONS] [CMD...]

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
                              command run in it or beside it, and vm-matrix's tickets; its
                              options follow it, and prism vm --help lists them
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
shell and prism suite run:
      --after LIST            go only once these have passed, wherever they stand in the line
                              or as they run: a project, for all it has in the line, one job
                              as PROJECT:JOB, or one step of a suite as PROJECT:STEP. One of
                              this project's own is its name alone. Where one did not pass
                              this run never starts, and ends 77
      --job NAME              what another run's --after calls this one
      --later                 behind every run that does not say this too, as work for the
                              night is

options, each named with the commands that take it and refused by any other:
      --json                  one JSON document on stdout; the log goes to stderr
      --mode MODE             the arm's mode, filed beneath its scheduler (load, arm)
      --scheduler CMD         the scheduler an arm loads, one shell-quoted command, or
                              eevdf for the kernel's own with none loaded; the unit that
                              runs the box's scheduler is stopped for either and started
                              again at the arm's end (arm)
      --settle SECS           how long a loaded scheduler settles first, 2 unless given and
                              a bench's own (load, bench, arm with --scheduler)
      --no-lock               take no box lock and leave it to CMD, for a CMD that takes
                              the lock itself (arm, with no --scheduler)
      --scratch               a fresh directory handed to CMD as TMPDIR and removed with
                              all it holds when the arm ends, however it ends (arm)
      --background LOAD       a load up from before CMD starts until after it ends, one
                              shell-quoted command: a workload of PRISM's by its name, as in
                              'load storm --seconds 600', a path or a program on PATH, with
                              {cpus} in it the width. One that ends before CMD fails the
                              arm; repeatable (arm)
      --trace                 run CMD once under a montauk recording, as a bench records
                              a draw, under the scheduler the box runs now; --duration
                              caps it (arm, with no --scheduler)
      --attach NAME           record every process already running under a name that
                              holds NAME for --duration seconds, and leave it running,
                              in place of a CMD (arm, with no --scheduler)
      --schedulers LIST       EEVDF against exactly these schedulers, each a program on
                              PATH (bench)
      --only LIST             exactly these schedulers, EEVDF only if named (bench)
      --arm MODE=COMMAND      a scheduler by its command, filed under MODE, {cpus} in it
                              the width; repeatable, and alone the whole field (bench)
      --cells LIST            these cells of the bench and no other (bench)
      --cores LIST            these widths, each from 2 to the box's count, which always
                              runs (bench)
      --iterations N          runs of each cell under each arm (bench)
      --rounds N              an A/B in N rounds between two or more --arm flags alone:
                              every arm once a round, the order turned by one a round,
                              compared pooled and each round against itself (bench)
      --cmd CMD               the shell command a cell runs as {cmd}: scale's compile
                              cell and workload's command, refused when the shell finds
                              no program for its first word (bench)
      --clean-cmd CMD         the shell command a cell runs as {clean_cmd} before it
                              (bench)
      --duration SECS         the seconds a cell's phase holds for as {duration}: sys's
                              session, the cap on workload's command and on --trace's,
                              and how long --attach records (bench, and an arm that
                              records)
      --info KEY=VALUE        a label on the run's _info metric, such as the version and
                              git_commit montauk compares runs by; repeatable (bench, and
                              an arm that records)
      --no-trace              no recorded draws: by default each cell its bench gives one
                              runs once more under montauk, ahead of its timed runs (bench)
      --bpf-lines             each recorded draw also samples where inside each BPF program
                              the cycles go, line by line, which perturbs its timings
                              (bench, and an arm that records)
      --probes LIST           montauk's probe sets each recorded draw arms beside its cell's
                              own: storm, resched, dsq and placed (bench, and an arm that
                              records)
      --maps LIST             fields of the loaded scheduler's BPF maps, each MAP or
                              MAP.FIELD, read from outside it once a second over each
                              timed run and each recorded draw, beside a cell's own
                              (bench, and an arm that records)
      --plan                  the run this command line would make, with nothing run and
                              the box not taken: each cell's loads, probes and readings,
                              and each arm's loads, draws and timed runs at each width
                              with the seconds they add up to (bench)
  -q, --quiet                 warnings and errors only
  -v, --verbose               debug lines too
  -h, --help                  this text
      --version               PRISM's version, alone

exit status: 0 when every part held, 1 when a scheduler, a command or a cell failed, 2 for a
usage or setup error, and 77 for a run that never started, what it was to go after not having
passed. An arm that records nothing ends with its command's own 77 or 78, a test's word that
nothing ran and that it passed with a part it could not run, and 78 is a pass to --after.";

#[derive(Clone)]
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
    info: Vec<(String, String)>,
    no_trace: bool,
    bpf_lines: bool,
    probes: Vec<String>,
    maps: Vec<String>,
    plan: bool,
    no_lock: bool,
    scratch: bool,
    background: Vec<String>,
    trace: bool,
    attach: Option<String>,
    line: Asks,
    floor: Level,
    rest: Vec<OsString>,
}

/// How long a loaded scheduler settles when no one says.
const SETTLE: Duration = Duration::from_secs(2);

fn parse(args: Vec<OsString>) -> Result<Option<Opts>, String> {
    let mut opts = Opts {
        command: String::new(),
        target: None,
        json: false,
        mode: None,
        scheduler: None,
        settle: None,
        schedulers: None,
        only: None,
        arms: Vec::new(),
        cells: None,
        cores: None,
        iterations: None,
        rounds: None,
        cmd: None,
        clean_cmd: None,
        duration: None,
        info: Vec::new(),
        no_trace: false,
        bpf_lines: false,
        probes: Vec::new(),
        maps: Vec::new(),
        plan: false,
        no_lock: false,
        scratch: false,
        background: Vec::new(),
        trace: false,
        attach: None,
        line: Asks::default(),
        floor: Level::Info,
        rest: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            return Err(format!("{} is not UTF-8", arg.to_string_lossy()));
        };
        let (flag, written) = words::option(text);
        let mut value = |name: &str| words::value(name, written, &mut args);
        if opts.line.option(flag, || value(flag))? {
            continue;
        }
        match flag {
            "-h" | "--help" => return Ok(None),
            "--" => return Err("-- is not PRISM's: the program's name ends PRISM's options, as in prism arm make -j8".into()),
            "--json" => opts.json = true,
            "--no-trace" => opts.no_trace = true,
            "--bpf-lines" => opts.bpf_lines = true,
            "--plan" => opts.plan = true,
            "--probes" => opts.probes = prism_capture::probe_sets(&value("--probes")?).map_err(|e| format!("--probes: {e}"))?,
            "--maps" => opts.maps = prism_bench::map_words(&value("--maps")?).map_err(|e| format!("--maps: {e}"))?,
            "--no-lock" => opts.no_lock = true,
            "--scratch" => opts.scratch = true,
            "--background" => {
                let load = value("--background")?;
                background::words(&load)?;
                opts.background.push(load);
            }
            "--trace" => opts.trace = true,
            "--attach" => opts.attach = Some(value("--attach")?),
            "-q" | "--quiet" => opts.floor = Level::Warn,
            "-v" | "--verbose" => opts.floor = Level::Debug,
            "--mode" => opts.mode = Some(value("--mode")?),
            "--scheduler" => opts.scheduler = Some(value("--scheduler")?),
            "--settle" => {
                let v = value("--settle")?;
                let secs: f64 = v.parse().map_err(|_| format!("--settle {v}: seconds, as in 2 or 0.5"))?;
                if !(0.0..=600.0).contains(&secs) {
                    return Err(format!("--settle {v}: from 0 to 600 seconds"));
                }
                opts.settle = Some(Duration::from_secs_f64(secs));
            }
            "--schedulers" => opts.schedulers = Some(value("--schedulers")?),
            "--only" => opts.only = Some(value("--only")?),
            "--arm" => opts.arms.push(value("--arm")?),
            "--cells" => opts.cells = Some(value("--cells")?),
            "--cores" => opts.cores = Some(value("--cores")?),
            "--iterations" => {
                let v = value("--iterations")?;
                match v.parse::<usize>() {
                    Ok(n) if (1..=1000).contains(&n) => opts.iterations = Some(n),
                    _ => return Err(format!("--iterations {v}: a count from 1 to 1000")),
                }
            }
            "--rounds" => {
                let v = value("--rounds")?;
                match v.parse::<usize>() {
                    Ok(n) if (1..=1000).contains(&n) => opts.rounds = Some(n),
                    _ => return Err(format!("--rounds {v}: a count from 1 to 1000")),
                }
            }
            "--cmd" => opts.cmd = Some(value("--cmd")?),
            "--clean-cmd" => opts.clean_cmd = Some(value("--clean-cmd")?),
            "--duration" => {
                let v = value("--duration")?;
                match v.parse::<f64>() {
                    Ok(secs) if secs.is_finite() && secs > 0.0 && secs <= 86400.0 => opts.duration = Some(v),
                    _ => return Err(format!("--duration {v}: seconds above 0 and at most 86400, as in 60")),
                }
            }
            "--info" => {
                let label = prism_bench::info_label(&value("--info")?, &opts.info)?;
                opts.info.push(label);
            }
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
    if opts.no_lock && opts.command != "arm" {
        return Err(format!("--no-lock goes with arm, not {}", opts.command));
    }
    if opts.no_lock && opts.scheduler.is_some() {
        return Err("--no-lock goes with an arm that names no scheduler: One that names a scheduler holds the box".into());
    }
    if let Some(flag) = opts.line.given() {
        if !["load", "arm", "bench"].contains(&opts.command.as_str()) {
            return Err(format!("{flag} goes with a run that waits for the box, not {}", opts.command));
        }
        if opts.no_lock {
            return Err(format!("{flag} is a word on this run's place in the line, and --no-lock leaves the box to the command"));
        }
        if opts.plan {
            return Err(format!("{flag} is a word on a run's place in the line, and --plan runs nothing"));
        }
    }
    if opts.scratch && opts.command != "arm" {
        return Err(format!("--scratch goes with arm, not {}", opts.command));
    }
    if !opts.background.is_empty() && opts.command != "arm" {
        return Err(format!("--background goes with arm, not {}: A bench file names its cell's own", opts.command));
    }
    if !opts.background.is_empty() && opts.no_lock {
        return Err("--background loads the box, so it goes with an arm that holds it, and --no-lock leaves the lock to the command".into());
    }
    let records = match (opts.trace, &opts.attach) {
        (_, Some(_)) => Some("--attach"),
        (true, None) => Some("--trace"),
        (false, None) => None,
    };
    if let Some(flag) = records {
        if opts.command != "arm" {
            return Err(format!("{flag} goes with arm, not {}: A bench records its own draws", opts.command));
        }
        if opts.scheduler.is_some() {
            return Err(format!(
                "{flag} records under the scheduler the box runs now, and --scheduler loads one: prism bench workload --cmd records a command under each arm of a field"
            ));
        }
        if opts.no_lock || opts.scratch {
            return Err(format!("{flag} records its command as a bench records a draw, the box held, and takes no --no-lock or --scratch"));
        }
        if let Some((given, _)) = field_options(&opts).iter().find(|(_, given)| *given) {
            return Err(format!("{flag} records one draw of the box as it stands, and {given} sets a bench's field or matrix"));
        }
    }
    if let Some(name) = &opts.attach {
        if !opts.rest.is_empty() {
            return Err("--attach records a program already running, and takes no command beside it".into());
        }
        if opts.duration.is_none() {
            return Err("--attach takes --duration, the seconds to record for".into());
        }
        if name.is_empty() || name.contains(|c: char| c == '/' || c == ',' || c.is_whitespace()) {
            return Err(format!("--attach {name}: one process name as ps prints it, or a part of one, with no path, comma or blank"));
        }
    }
    match unread(&opts) {
        Some(refusal) => Err(refusal),
        None => Ok(Some(opts)),
    }
}

/// Each option that sets a bench's field or matrix, with whether it was
/// given.
fn field_options(o: &Opts) -> [(&'static str, bool); 9] {
    [
        ("--schedulers", o.schedulers.is_some()),
        ("--only", o.only.is_some()),
        ("--arm", !o.arms.is_empty()),
        ("--cells", o.cells.is_some()),
        ("--cores", o.cores.is_some()),
        ("--iterations", o.iterations.is_some()),
        ("--rounds", o.rounds.is_some()),
        ("--cmd", o.cmd.is_some()),
        ("--clean-cmd", o.clean_cmd.is_some()),
    ]
}

/// The refusal of the first option given that `o`'s command does not read,
/// naming what takes it: An option no one reads changes nothing and says
/// nothing, so a run it was meant to shape goes ahead as another. An arm
/// that records is refused a bench's field in `parse`, and a command PRISM
/// does not know by `main`.
fn unread(o: &Opts) -> Option<String> {
    let command = o.command.as_str();
    let (arm, bench) = (command == "arm", command == "bench");
    if !arm && !bench && !["state", "queue", "load", "unload"].contains(&command) {
        return None;
    }
    let records = o.trace || o.attach.is_some();
    let recording = if o.attach.is_some() { "--attach" } else { "--trace" };
    let unloaded = |given: &str| format!("{recording} records under the scheduler the box runs now, and {given} is for one PRISM loads");
    if o.mode.is_some() {
        match command {
            "arm" if records => return Some(unloaded("--mode")),
            "bench" => return Some("--mode goes with load and arm, not bench: A bench's arm takes its mode from --arm MODE=COMMAND".into()),
            "state" | "queue" | "unload" => return Some(format!("--mode goes with load and arm, not {command}")),
            _ => {}
        }
    }
    if o.scheduler.is_some() && !arm {
        let takes = match command {
            "bench" => ": A bench's field is --only, --schedulers or --arm",
            "load" => ": load takes the scheduler as its CMD",
            _ => "",
        };
        return Some(format!("--scheduler goes with arm, not {command}{takes}"));
    }
    if o.settle.is_some() {
        match command {
            "arm" if records => return Some(unloaded("--settle")),
            "arm" if o.scheduler.is_none() => {
                return Some("--settle goes with an arm that names a scheduler: One that names none loads nothing to settle".into());
            }
            "state" | "queue" | "unload" => return Some(format!("--settle goes with load, bench and an arm that names a scheduler, not {command}")),
            _ => {}
        }
    }
    if o.plan && !bench {
        return Some(format!("--plan goes with bench, not {command}"));
    }
    if bench || records {
        return None;
    }
    let matrix = field_options(o);
    if let Some((given, _)) = matrix.iter().chain(&[("--no-trace", o.no_trace)]).find(|(_, given)| *given) {
        return Some(format!("{given} goes with bench, not {command}"));
    }
    let draws = [
        ("--duration", o.duration.is_some()),
        ("--info", !o.info.is_empty()),
        ("--bpf-lines", o.bpf_lines),
        ("--probes", !o.probes.is_empty()),
        ("--maps", !o.maps.is_empty()),
    ];
    let (given, _) = draws.iter().find(|(_, given)| *given)?;
    Some(match arm {
        true => format!("{given} goes with an arm that records, under --trace or --attach, and this one names neither"),
        false => format!("{given} goes with bench and with arm under --trace or --attach, not {command}"),
    })
}

fn main() {
    journal::stand_watch();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "vm") {
        guard::exit(vm::run(&args[1..]))
    }
    if args.first().is_some_and(|a| a == "suite") {
        guard::exit(suite::run(&args[1..]))
    }
    if args.first().is_some_and(|a| a == "old") {
        guard::exit(old::run(&args[1..]))
    }
    if args.first().is_some_and(|a| a == "compare") {
        let asked = compare::parsed(&args[1..]).unwrap_or_else(|code| std::process::exit(code));
        // stdout carries the answer alone.
        log::to_stderr();
        let _guard = guard::install();
        if let Err(e) = guard::stop_with_parent() {
            log::warn(format!("PRISM will not stop with its launcher: {e}"));
        }
        guard::exit(compare::run(&asked))
    }
    if args == ["--version"] {
        println!("{VERSION}");
        return;
    }
    let opts = match parse(args) {
        Ok(Some(opts)) => opts,
        Ok(None) => {
            println!("{USAGE}");
            return;
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "prism: {e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    if opts.json || opts.plan {
        log::to_stderr();
    }
    log::set_floor(opts.floor);
    line::ask(opts.line.clone());
    let _guard = guard::install();
    if let Err(e) = guard::stop_with_parent() {
        log::warn(format!("PRISM will not stop with its launcher: {e}"));
    }
    carry::take();
    let code = match opts.command.as_str() {
        "state" => state(&opts),
        "queue" => queue::run(&opts),
        "load" => load(&opts),
        "unload" => unload(&opts),
        "arm" => arm(&opts),
        "bench" => bench::run(&opts),
        other => {
            let _ = writeln!(io::stderr(), "prism: unknown command {other}\n\n{USAGE}");
            2
        }
    };
    guard::exit(code)
}

/// Run PRISM again under sudo, from the start, when a command needs root.
/// Every program the command line names goes as the path the invoking
/// user's PATH finds: sudo may set a PATH of its own, and both halves of a
/// run must name the same files. This PRISM's environment is left for the
/// one sudo starts, whose commands as the invoking user start from it.
fn elevate(o: &Opts) -> ! {
    let exe = std::env::current_exe().unwrap_or_else(|e| log::die(format!("PRISM cannot name its own binary: {e}")));
    let args = resolved(&std::env::args().skip(1).collect::<Vec<_>>(), &o.command);
    if let Err(e) = carry::leave() {
        log::warn(format!("this environment does not cross sudo, and the run's commands start without it: {e}"));
    }
    log::debug(format!("elevating: sudo {} {}", exe.display(), args.join(" ")));
    let err = guard::exec(Command::new("sudo").arg(exe).args(&args));
    log::die(format!("sudo did not run: {err}"))
}

/// The options parse reads a value for, given as the next word.
const VALUED: [&str; 18] = [
    "--after",
    "--job",
    "--background",
    "--mode",
    "--scheduler",
    "--settle",
    "--schedulers",
    "--only",
    "--arm",
    "--cells",
    "--cores",
    "--iterations",
    "--rounds",
    "--cmd",
    "--clean-cmd",
    "--duration",
    "--info",
    "--attach",
];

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
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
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
/// and --clean-cmd's shell commands run first, and the program load and arm
/// run, whose words after it are its own.
fn resolved(args: &[String], command: &str) -> Vec<String> {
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
        if !VALUED.contains(&flag) {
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
                Some((mode, cmd)) => format!("{mode}={}", command_resolved(cmd)),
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

/// The invoking user, the run's layout and its log file, or the exit code of
/// a setup error.
fn setup(command: &str, o: &Opts) -> Result<(User, Layout), i32> {
    let me = match User::invoking() {
        Ok(me) => me,
        Err(e) => return Err(setup_error(format!("the invoking user: {e}"))),
    };
    let layout = Layout::for_user(&me);
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return Err(setup_error(why));
    }
    if let Err(e) = log::start(&format!("prism-{command}"), &layout.tmp, o.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    Ok((me, layout))
}

fn setup_error(msg: impl std::fmt::Display) -> i32 {
    log::error(msg);
    2
}

/// The scheduler a PRISM load left running, when one runs: It holds the box
/// lock until it unloads.
fn live_load() -> Option<Record> {
    Record::read(Path::new(RECORD)).ok().flatten().filter(Record::alive)
}

/// The box lock, waited for while a guest or another run holds it and refused
/// while a scheduler PRISM loaded does: None where the run goes under the
/// hold of the process that started it.
fn take_box(me: &User) -> Result<Option<BoxLock>, i32> {
    if let Some(r) = live_load() {
        return Err(setup_error(format!("PRISM holds {} from a load (pid {}); unload it first", r.ops, r.pid)));
    }
    let path = me.home.join(BOX_LOCK);
    match BoxLock::take(&path, Some(me)) {
        Ok(Hold::Never(name)) => Err(never(&name)),
        Ok(hold) => Ok(hold.own()),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Err(setup_error(e)),
        Err(e) => Err(setup_error(format!("the box lock {}: {e}", path.display()))),
    }
}

fn never(name: &str) -> i32 {
    log::warn(format!("{name} did not pass, so this run does not start"));
    line::NEVER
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
    let path = User::invoking()?.home.join(BOX_LOCK);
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
    let record = Record::read(Path::new(RECORD));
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
    LoadSpec { mode, owner: Some(me.clone()), settle, one: Some(PathBuf::from(SCHEDULER_LOCK)), ..LoadSpec::new(argv, stdout, stderr) }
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

fn load_failed(e: &LoadError) -> i32 {
    log::error(e);
    match e {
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
    }
}

fn load(o: &Opts) -> i32 {
    if o.rest.is_empty() {
        let _ = writeln!(io::stderr(), "prism: load takes the scheduler's command: prism load [OPTIONS] CMD...");
        return 2;
    }
    if !user::is_root() {
        elevate(o);
    }
    intro("load", o.mode.as_deref());
    let (me, layout) = match setup("load", o) {
        Ok(found) => found,
        Err(code) => return code,
    };
    let record_path = Path::new(RECORD);
    let ended = match Record::read(record_path) {
        Ok(Some(r)) if r.alive() => {
            return setup_error(format!("PRISM already holds {} (pid {}); unload it first", r.ops, r.pid));
        }
        Ok(found) => found,
        Err(e) => return setup_error(e),
    };
    let lock = match take_box(&me) {
        Ok(lock) => lock,
        Err(code) => return code,
    };
    let sx = SchedExt::system();
    // A scheduler an earlier load left has ended by itself, and the unit
    // that load set aside is still stopped: It starts first, under the box
    // lock, so this load finds the box as that one found it.
    if let Some(r) = ended {
        if let Some(unit) = &r.unit {
            log::info(format!("{} from an earlier load has ended: starting {unit}, which that load set aside", r.ops));
            unit::start(&sx, unit, false);
        }
        let _ = fs::remove_file(record_path);
    }
    let mut spec = load_spec(o.rest.clone(), o.mode.clone(), o.settle.unwrap_or(SETTLE), &me, &layout);
    spec.aside = Some(unit::For::Load);
    // Under the hold of the process that started this load there is no lock
    // to hand on: The scheduler holds the box for as long as that hold does.
    if let Some(lock) = &lock {
        match lock.share() {
            Ok(fd) => spec.keep = Some(fd),
            Err(e) => return setup_error(format!("the box lock {}: {e}", lock.path().display())),
        }
    }
    let mut loaded = match prism_sched::load(&sx, spec) {
        Ok(loaded) => loaded,
        Err(e) => return load_failed(&e),
    };
    file_stdout(&mut loaded, &me, &layout);
    if let Err(e) = loaded.record().write(record_path) {
        log::error(format!("{RECORD}: {e}; taking {} down", loaded.ops()));
        say_events(&loaded.stop(&sx, UNLOAD));
        return 2;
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
    0
}

/// The box lock an unload holds while it starts `unit`, which its load set
/// aside under that lock. A scheduler that still runs holds the lock through
/// the share its load handed it, and that hold is taken beside it, so the
/// box is no other run's between the scheduler's end and the unit's start.
/// One that has ended let the lock go, and the box is waited for like any
/// run's. None where the run goes under the hold of the process that
/// started it.
fn box_for_unit(unit: &str, record: &Record, me: &User) -> Result<Option<BoxLock>, i32> {
    let path = me.home.join(BOX_LOCK);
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

fn unload(o: &Opts) -> i32 {
    let record_path = Path::new(RECORD);
    let record = match Record::read(record_path) {
        Ok(Some(record)) => record,
        Ok(None) => {
            intro("unload", None);
            log::info("UNLOADED: nothing; PRISM holds no scheduler");
            if o.json {
                print_json(Json::obj([("unloaded", Json::Null)]));
            }
            return 0;
        }
        Err(e) => return setup_error(e),
    };
    if !user::is_root() {
        elevate(o);
    }
    intro("unload", None);
    let me = match setup("unload", o) {
        Ok((me, _)) => me,
        Err(code) => return code,
    };
    let sx = SchedExt::system();
    let gone = !record.alive();
    let _box = match &record.unit {
        Some(unit) => match box_for_unit(unit, &record, &me) {
            Ok(lock) => lock,
            Err(code) => return code,
        },
        None => None,
    };
    let out = prism_sched::unload(&sx, &record, STOP_BOUND, UNLOAD);
    let _ = fs::remove_file(record_path);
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
    code
}

/// A fresh directory of the invoking user's for an arm's command, removed
/// with all it holds when the run ends: By the arm once its command and what
/// the command left are gone, by the exit guard on an interrupt and by the
/// watcher after a kill. The removal is owed before the directory is made.
fn scratch_dir(me: &User, layout: &Layout) -> Result<(PathBuf, Cleanup), String> {
    let pid = std::process::id();
    let dir = layout.tmp.join("scratch").join(format!("{pid}-{}", child::start_time(pid).unwrap_or(0)));
    let gone = dir.clone();
    let cleanup = guard::register_with(Stage::Final, "scratch", &[Replay::Remove { path: dir.clone() }], move || {
        match fs::remove_dir_all(&gone) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log::warn(format!("the scratch directory {} was not removed: {e}", gone.display())),
        }
    })
    .map_err(|e| format!("--scratch: {e}"))?;
    let made = dir
        .parent()
        .map_or(Ok(()), |parent| user::make_dirs(parent, Some(me)))
        .and_then(|()| DirBuilder::new().mode(0o700).create(&dir));
    if let Err(e) = made {
        // What stands at that name is not this run's to remove.
        drop(guard::take(cleanup));
        return Err(format!("--scratch: {}: {e}", dir.display()));
    }
    // Handed over as a link is, never followed: The name stands under /tmp.
    if let Err(e) = user::give_tree(&dir, Some(me)) {
        guard::run(cleanup);
        return Err(format!("--scratch: {}: {e}", dir.display()));
    }
    Ok((dir, cleanup))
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
    let mut spawn = Spawn::new(argv).as_user(me).stdout(stdout);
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
fn recorded(o: &Opts) -> i32 {
    let (cmd, cell) = match &o.attach {
        Some(name) => (name.clone(), "running"),
        None => {
            let words: Option<Vec<String>> = o.rest.iter().map(|w| w.to_str().map(tools::single_quoted)).collect();
            let Some(words) = words else {
                let _ = writeln!(io::stderr(), "prism: --trace runs its command through sh, and a word of it is not UTF-8");
                return 2;
            };
            (words.join(" "), "command")
        }
    };
    bench::run(&Opts { cmd: Some(cmd), cells: Some(cell.into()), ..o.clone() })
}

fn arm(o: &Opts) -> i32 {
    if o.rest.is_empty() && o.attach.is_none() {
        let _ = writeln!(io::stderr(), "prism: arm takes the command to run: prism arm [OPTIONS] CMD...");
        return 2;
    }
    if let Some(lack) = background::lacks(&o.background) {
        let _ = writeln!(io::stderr(), "prism: {lack}");
        return 2;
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
                return 2;
            }
            Err(e) => {
                let _ = writeln!(io::stderr(), "prism: --scheduler: {e}");
                return 2;
            }
        },
    };
    // EEVDF is an arm by its name: The kernel's own, with no scheduler loaded.
    let eevdf = scheduler.as_ref().is_some_and(|words| matches!(words.as_slice(), [one] if one.eq_ignore_ascii_case("eevdf")));
    if scheduler.is_some() && !user::is_root() {
        elevate(o);
    }
    intro("arm", o.mode.as_deref());
    let (me, layout) = match setup("arm", o) {
        Ok(found) => found,
        Err(code) => return code,
    };
    let lock = match live_load() {
        Some(r) if o.no_lock => {
            return setup_error(format!(
                "{} from PRISM's load (pid {}) keeps the box lock until an unload, so a command that takes the lock itself would wait for one: unload it first",
                r.ops, r.pid
            ));
        }
        Some(r) if scheduler.is_none() => {
            log::info(format!("{} from PRISM's load (pid {}) holds the box: the run goes under it", r.ops, r.pid));
            None
        }
        _ if o.no_lock => {
            log::info("the box lock is left to the command (--no-lock)");
            None
        }
        _ => match take_box(&me) {
            Ok(lock) => lock,
            Err(code) => return code,
        },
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
        true => match prism_sched::eevdf(&sx, Some(Path::new(SCHEDULER_LOCK))) {
            Ok(held) => Some(held),
            Err(e) => return setup_error(e),
        },
        false => None,
    };
    let mut loaded = match scheduler {
        Some(argv) if !eevdf => {
            let mut spec = load_spec(argv, o.mode.clone(), o.settle.unwrap_or(SETTLE), &me, &layout);
            spec.aside = Some(unit::For::Arm);
            match prism_sched::load(&sx, spec) {
                Ok(mut loaded) => {
                    file_stdout(&mut loaded, &me, &layout);
                    Some(loaded)
                }
                Err(e) => return load_failed(&e),
            }
        }
        _ => None,
    };
    let set_aside = loaded.as_ref().and_then(Loaded::unit).or(on_eevdf.as_ref().and_then(Eevdf::unit)).map(String::from);
    let scratch = match o.scratch.then(|| scratch_dir(&me, &layout)) {
        Some(Ok(made)) => Some(made),
        Some(Err(e)) => return setup_error(e),
        None => None,
    };
    if let Some((dir, _)) = &scratch {
        log::info(format!("SCRATCH: {}, the command's TMPDIR, removed when the arm ends", dir.display()));
    }
    let arm = loaded.as_ref().map_or_else(|| sx.arm(), |l| l.ops().to_string());
    log::section(&arm, "run");
    log::info(format!("CMD: {}", o.rest.iter().map(|word| tools::quote(&word.to_string_lossy())).collect::<Vec<_>>().join(" ")));
    let loads = match background::start(&o.background, &me) {
        Ok(loads) => loads,
        Err(e) => return setup_error(e),
    };
    let within = Within {
        json: o.json,
        held: lock.as_ref(),
        names: o.scheduler.is_some(),
        scratch: scratch.as_ref().map(|(dir, _)| dir.as_path()),
        loads: &loads,
    };
    let ran = run_watched(&o.rest, &me, watch.as_mut(), &within);
    let loads = background::end(loads);
    // The command and what it left are gone, and its directory goes now.
    if let Some((_, cleanup)) = scratch {
        guard::run(cleanup);
    }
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
    let held = ejected.is_none() && unloaded.as_ref().is_none_or(|u| u.unregistered) && loads.iter().all(|load| load.held);
    let code = match &ran {
        _ if !held => 1,
        Ok(e) => answer(e),
        Err(_) => 2,
    };
    if o.json {
        print_json(Json::obj([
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
            ("ejected", Json::opt_str(ejected.clone())),
            ("unloaded", unloaded.as_ref().map_or(Json::Null, unloaded_json)),
            ("set_aside", Json::opt_str(set_aside)),
            ("kernel_crash", Json::opt_str(watch.as_ref().and_then(|w| w.crash().map(String::from)))),
        ]));
    }
    log::finish();
    code
}
