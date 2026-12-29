//! The arms-and-rounds lane: An arm's spec read into its program and words,
//! the field a command line names, the order a field takes each iteration,
//! turned by one so every arm takes every place as often, and whether a pass
//! in rounds can turn its arms so. The arms run in the bench's one
//! lifecycle; this lane links no scheduler lane.
#![forbid(unsafe_code)]

pub mod old;
mod spec;

use std::path::Path;

use prism_core::tools::quote;
pub use spec::{parse_spec, split};

/// One arm of the field, as the command line names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldArm {
    /// What it is called until the kernel names its scheduler.
    pub name: String,
    pub mode: Option<String>,
    /// Its scheduler's command, {cpus} in it the width: None for EEVDF.
    pub argv: Option<Vec<String>>,
}

/// What an arm is called until the kernel names its scheduler: Its
/// program's file name.
pub fn program(path: &str) -> String {
    Path::new(path).file_name().map_or_else(|| path.to_string(), |f| f.to_string_lossy().into_owned())
}

/// The field: EEVDF against what `schedulers` names, exactly what `only`
/// names, and each of `specs`, an --arm's NAME=COMMAND, which alone are the
/// whole field. Also the names no program on PATH answers.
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
    let mut arms = Vec::new();
    let mut missing = Vec::new();
    if !exact || named.iter().any(|n| n.eq_ignore_ascii_case("eevdf")) {
        arms.push(FieldArm { name: "eevdf".into(), mode: None, argv: None });
    }
    for name in named.iter().filter(|n| !n.eq_ignore_ascii_case("eevdf")) {
        let label = program(name);
        match parse_spec(&format!("{label}={}", quote(name)), home) {
            Ok((_, argv)) => arms.push(FieldArm { name: label, mode: None, argv: Some(argv) }),
            Err(_) => missing.push(name.clone()),
        }
    }
    for spec in specs {
        let (mode, argv) = parse_spec(spec, home)?;
        if arms.iter().any(|a| a.mode.as_deref() == Some(mode.as_str())) {
            return Err(format!("--arm {mode}: the mode is given twice"));
        }
        arms.push(FieldArm { name: program(&argv[0]), mode: Some(mode), argv: Some(argv) });
    }
    if arms.is_empty() {
        return Err(format!("the field holds no arm: none of {} is on PATH", missing.join(", ")));
    }
    Ok((arms, missing))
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
        return Some("--rounds takes a field of two or more --arm flags and nothing else: A round turns the builds they name".into());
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
