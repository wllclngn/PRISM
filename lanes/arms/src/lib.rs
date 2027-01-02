//! The arms-and-rounds lane: An arm's spec read into its program and words,
//! the field a command line names, the order a field takes each iteration,
//! turned by one so every arm takes every place as often, and whether a pass
//! in rounds can turn its arms so. The arms run in the bench's one
//! lifecycle; this lane links no scheduler lane.
#![forbid(unsafe_code)]

pub mod built;
pub mod old;
pub mod side;
mod spec;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::path::Path;
use std::thread;
use std::time::Duration;

use prism_core::child::{Output, Spawn};
use prism_core::guard;
use prism_core::tools::quote;
use prism_core::user::User;
pub use spec::{kernels_own, parse_spec, split};

/// One arm of the field, as the command line names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldArm {
    /// What it is called until the kernel names its scheduler.
    pub name: String,
    pub mode: Option<String>,
    /// Its scheduler's command, {cpus} in it the width: None for an arm that
    /// loads none.
    pub argv: Option<Vec<String>>,
    /// The shell command its cells run as {cmd}, for an arm that is a build
    /// of their program.
    pub cmd: Option<String>,
}

/// What an arm is called until the kernel names its scheduler: Its
/// program's file name.
pub fn program(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_string(), |f| f.to_string_lossy().into_owned())
}

/// How long an arm's program has to answer --version.
pub const VERSION_BOUND: Duration = Duration::from_secs(2);

/// As much of what a program prints for --version as is kept: The answer
/// is its first line.
const VERSION_BYTES: u64 = 4096;

/// What the program at `path` answers to --version, the first line it
/// prints less any control character: Asked as `me`, who loads no
/// scheduler, and stopped past `bound`, so a program that takes the word
/// for none and loads takes nothing of the box. Why it has none, for one
/// that does not exit 0 in time or prints nothing. A thread that finds
/// PRISM exiting halts.
pub fn version_of(path: &Path, me: &User, bound: Duration) -> Result<String, String> {
    let (mut printed, to) = io::pipe().map_err(|e| format!("no pipe for its answer: {e}"))?;
    let spawn = Spawn::new([path.as_os_str(), OsStr::new("--version")]).as_user(me).stdout(Output::File(File::from(OwnedFd::from(to)))).stderr(Output::Null);
    let mut child = match spawn.start() {
        Ok(child) => child,
        Err(_) if guard::exiting() => guard::halt(),
        Err(e) => return Err(format!("it did not start: {e}")),
    };
    // What it prints past the answer is read and dropped, so a program that
    // prints on fills no pipe and no memory while its bound runs.
    let read = thread::spawn(move || {
        let mut said = Vec::new();
        let _ = printed.by_ref().take(VERSION_BYTES).read_to_end(&mut said);
        let _ = io::copy(&mut printed, &mut io::sink());
        said
    });
    let in_time = child.ended_within(bound);
    let ended = if in_time { child.wait().map_err(|e| e.to_string())? } else { child.stop() };
    guard::halt_if_exiting();
    let said = read.join().unwrap_or_default();
    if !in_time {
        return Err(format!("it gave no answer within {} s and was stopped", bound.as_secs_f64()));
    }
    if ended.code != Some(0) {
        return Err(format!("it {ended}"));
    }
    let said = String::from_utf8_lossy(&said);
    let plain = |line: &str| line.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string();
    said.lines().map(plain).find(|line| !line.is_empty()).ok_or_else(|| "it printed nothing".to_string())
}

/// The field: EEVDF against what `schedulers` names, exactly what `only`
/// names, and each of `specs`, an --arm's NAME=COMMAND or eevdf by itself,
/// which alone are the whole field. Also the names no program on PATH
/// answers.
pub fn field(only: Option<&str>, schedulers: Option<&str>, specs: &[String], home: &Path) -> Result<(Vec<FieldArm>, Vec<String>), String> {
    if only.is_some() && schedulers.is_some() {
        return Err("--only and --schedulers each name the field; give one".into());
    }
    let mut named: Vec<String> = Vec::new();
    for name in only.or(schedulers).unwrap_or("").split(',').map(str::trim) {
        if !name.is_empty() && !named.iter().any(|n| n == name) {
            named.push(name.to_string());
        }
    }
    let exact = only.is_some() || (schedulers.is_none() && !specs.is_empty());
    let own = || FieldArm { name: "eevdf".into(), mode: None, argv: None, cmd: None };
    let mut arms = Vec::new();
    let mut missing = Vec::new();
    if !exact || named.iter().any(|n| kernels_own(n)) {
        arms.push(own());
    }
    for name in named.iter().filter(|n| !kernels_own(n)) {
        let label = program(name);
        match parse_spec(&format!("{label}={}", quote(name)), home) {
            Ok((_, argv)) => arms.push(FieldArm { name: label, mode: None, argv: Some(argv), cmd: None }),
            Err(_) => missing.push(name.clone()),
        }
    }
    for spec in specs {
        // One arm however often it is named, as a list's names are.
        if kernels_own(spec) {
            if arms.iter().all(|a| a.argv.is_some()) {
                arms.push(own());
            }
            continue;
        }
        let (mode, argv) = parse_spec(spec, home)?;
        once(&arms, &mode)?;
        arms.push(FieldArm { name: program(&argv[0]), mode: Some(mode), argv: Some(argv), cmd: None });
    }
    if arms.is_empty() {
        return Err(format!("the field holds no arm: none of {} is on PATH", missing.join(", ")));
    }
    Ok((arms, missing))
}

/// Refuses a `mode` an arm of `arms` has.
fn once(arms: &[FieldArm], mode: &str) -> Result<(), String> {
    match arms.iter().any(|a| a.mode.as_deref() == Some(mode)) {
        true => Err(format!("--arm {mode}: the mode is given twice")),
        false => Ok(()),
    }
}

/// The field of `specs`, an --arm's NAME=COMMAND each, where the cells run
/// the command as {cmd}: Each a build of their program, under `scheduler`,
/// which the box runs.
pub fn field_of_builds(specs: &[String], scheduler: &str) -> Result<Vec<FieldArm>, String> {
    let mut arms = Vec::new();
    for spec in specs {
        let (mode, command) = spec::labelled(spec)?;
        once(&arms, mode)?;
        arms.push(FieldArm { name: scheduler.into(), mode: Some(mode.into()), argv: None, cmd: Some(command.into()) });
    }
    Ok(arms)
}

/// Why a pass of `rounds` rounds cannot run as asked, None when it can. A
/// round is one iteration of every arm, so it takes no --iterations
/// (`iterations` says one was given) and a field of two or more --arm flags
/// alone (`arms_alone`, and `arms` of them), in a multiple of their count of
/// rounds, so each arm runs in each place as often.
pub fn rounds_refusal(rounds: usize, iterations: bool, arms_alone: bool, arms: usize) -> Option<String> {
    if iterations {
        return Some("--rounds and --iterations cannot be used together: A round is one iteration of every arm".into());
    }
    if !arms_alone || arms < 2 {
        return Some("--rounds takes a field of two or more --arm flags and nothing else, --arm eevdf the kernel's own: A round turns the arms they name".into());
    }
    if !rounds.is_multiple_of(arms) {
        return Some(format!("--rounds {rounds}: {arms} arms take a multiple of {arms} rounds, so each arm runs in each place as often"));
    }
    None
}

/// The order of `arms` arms in `iteration`: Turned by one each iteration, so
/// every arm takes every place as often as every other.
pub fn rotation(arms: usize, iteration: usize) -> Vec<usize> {
    if arms == 0 {
        return Vec::new();
    }
    let k = iteration % arms;
    (k..arms).chain(0..k).collect()
}
