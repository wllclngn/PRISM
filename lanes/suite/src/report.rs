//! What came of each step, and the report over a run. A step that failed
//! stops only what is after it, at any depth, so the report opens with the
//! lowest failure and names what did not run for it: One cause reads as
//! one.

use std::fmt::Display;
use std::path::PathBuf;
use std::time::Duration;

use prism_core::child::Ended;
use prism_core::log::listed;
use prism_core::table;

use crate::graph::{Picked, Suite};
use crate::run::Verdict;

/// One step as it came out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Its place in the suite.
    pub step: usize,
    pub verdict: Verdict,
    /// Why, where it is no plain pass.
    pub note: String,
    /// How long it ran, where it did.
    pub took: Option<Duration>,
    pub ended: Option<Ended>,
    /// The step it did not run for, the lowest under it that did not pass.
    pub cause: Option<usize>,
    /// Where what it printed is.
    pub log: Option<PathBuf>,
}

impl Outcome {
    /// A step that did not run, and why.
    pub fn unrun(step: usize, verdict: Verdict, note: impl Into<String>) -> Outcome {
        Outcome { step, verdict, note: note.into(), took: None, ended: None, cause: None, log: None }
    }
}

/// Why the step at `at` does not run for what it is after: None where every
/// step it is after has passed. A step that failed is named ahead of one
/// that was skipped, and the lowest of either ahead of what stands on it.
pub fn stopped(suite: &Suite, at: usize, before: &[Outcome]) -> Option<Outcome> {
    let of = |step: usize| before.iter().position(|o| o.step == step);
    let roots = suite.after(at).iter().filter_map(|lean| {
        let out = &before[of(*lean)?];
        (!out.verdict.passed()).then(|| of(out.cause.unwrap_or(out.step))).flatten()
    });
    let root = &before[roots.min_by_key(|root| (!before[*root].verdict.failed(), *root))?];
    let how = match root.verdict {
        Verdict::Fail => "failed",
        Verdict::Error => "never got to answer",
        Verdict::Held => "runs only where it is named",
        _ => "did not run",
    };
    Some(Outcome { cause: Some(root.step), ..Outcome::unrun(at, Verdict::Skip, format!("it is after {}, which {how}", suite.name(root.step))) })
}

/// Whether the run held: No step of it failed, and one ran.
pub fn held(outcomes: &[Outcome]) -> bool {
    outcomes.iter().any(|o| o.verdict.ran()) && !outcomes.iter().any(|o| o.verdict.failed())
}

/// What a report is over.
pub struct Run<'a> {
    pub version: &'a str,
    /// The local second it was made in.
    pub made: &'a str,
    pub suite: &'a Suite,
    pub picked: &'a Picked,
    /// In the order they came out: Fewer than were picked where the run was
    /// stopped.
    pub outcomes: &'a [Outcome],
    /// How long it ran, its waits for the box left out.
    pub took: Duration,
    pub waited: Duration,
    /// What else took the CPUs beside the steps and what those left behind,
    /// each under its name as the run says it: Nothing for what is unread, or
    /// where no step ran.
    pub facts: &'a [(&'a str, String)],
}

/// `length` in seconds, to a tenth.
pub fn seconds(length: Duration) -> String {
    format!("{:.1}", length.as_secs_f64())
}

/// One line of a report's head.
pub fn fact(name: &str, value: impl Display) -> String {
    format!("{:<13}{value}", format!("{name}:"))
}

/// What a run took of the box and left on it, the last lines of a head, and
/// the steps it was stopped ahead of.
pub fn spent(r: &Run) -> Vec<String> {
    let mut out = vec![fact("SECONDS", seconds(r.took))];
    if r.waited >= Duration::from_secs(1) {
        out.push(fact("WAITED", format!("{} for the box", seconds(r.waited))));
    }
    out.extend(r.facts.iter().map(|(name, said)| fact(name, said)));
    let left: Vec<String> = r.picked.steps.iter().filter(|at| !r.outcomes.iter().any(|o| o.step == **at)).map(|at| r.suite.name(*at)).collect();
    if !left.is_empty() {
        out.push(fact("STOPPED", format!("before {}", listed(&left))));
    }
    out
}

/// A step that is no plain pass: How it ended and where what it printed is.
pub fn ended_line(suite: &Suite, o: &Outcome) -> String {
    let log = o.log.as_ref().map(|log| format!(": {}", log.display())).unwrap_or_default();
    format!("{} {}{log}", suite.name(o.step), o.note)
}

/// Every step that came to an end, a row each.
pub fn step_rows(r: &Run) -> Vec<String> {
    let rows: Vec<[String; 3]> = r.outcomes.iter().map(|o| [r.suite.name(o.step), o.verdict.to_string(), o.took.map_or_else(|| "--".into(), seconds)]).collect();
    table::report(&["STEP", "VERDICT", "SECONDS"], &rows)
}

/// The report: What failed and what did not run for it, then every step,
/// then the reason of each that is no plain pass.
pub fn run_text(r: &Run) -> String {
    let name = |o: &Outcome| r.suite.name(o.step);
    let mut projects: Vec<&str> = Vec::new();
    for at in &r.picked.steps {
        let project = r.suite.project(*at).name.as_str();
        if !projects.contains(&project) {
            projects.push(project);
        }
    }
    let mut out = vec!["PRISM SUITE".to_string(), fact("PRISM", r.version), fact("MADE", r.made), fact("PROJECTS", projects.join(", ")), fact("STEPS", counted(r.outcomes))];
    out.extend(spent(r));
    let failed: Vec<&Outcome> = r.outcomes.iter().filter(|o| o.verdict.failed()).collect();
    if !failed.is_empty() {
        out.extend([String::new(), "FAILED".into()]);
        for o in failed {
            out.push(ended_line(r.suite, o));
            let behind: Vec<String> = r.outcomes.iter().filter(|other| other.cause == Some(o.step)).map(name).collect();
            if !behind.is_empty() {
                out.push(format!("not run for it: {}", listed(&behind)));
            }
        }
    }
    out.push(String::new());
    out.extend(step_rows(r));
    // What failed stands above with what did not run for it.
    let stands = |o: &&Outcome| !o.cause.is_some_and(|cause| r.outcomes.iter().any(|root| root.step == cause && root.verdict.failed()));
    for (title, verdict) in [("WARNED", Verdict::Warn), ("SKIPPED", Verdict::Skip), ("HELD", Verdict::Held)] {
        let of: Vec<String> = r.outcomes.iter().filter(|o| o.verdict == verdict).filter(stands).map(|o| format!("{}: {}", name(o), o.note)).collect();
        if !of.is_empty() {
            out.extend([String::new(), title.into()]);
            out.extend(of);
        }
    }
    let mut leans = Vec::new();
    for o in r.outcomes.iter().filter(|o| o.verdict.ran()) {
        let passed: Vec<String> = r.suite.after(o.step).iter().filter(|lean| r.picked.passed.contains(lean)).map(|lean| r.suite.name(*lean)).collect();
        if !passed.is_empty() {
            leans.push(format!("{} is after {}, said to have passed in a run before", name(o), listed(&passed)));
        }
        if !r.suite.outside(o.step).is_empty() {
            leans.push(format!("{} is after {}, which no project of this run holds", name(o), listed(r.suite.outside(o.step))));
        }
    }
    if !leans.is_empty() {
        out.extend([String::new(), "TAKEN AS IT STANDS".into()]);
        out.extend(leans);
    }
    out.join("\n") + "\n"
}

/// How many steps came out each way, those of no step left out.
fn counted(outcomes: &[Outcome]) -> String {
    let ways = [
        (Verdict::Pass, "passed"),
        (Verdict::Warn, "warned"),
        (Verdict::Fail, "failed"),
        (Verdict::Error, "in error"),
        (Verdict::Skip, "skipped"),
        (Verdict::Held, "held"),
    ];
    let of = |verdict: Verdict| outcomes.iter().filter(|o| o.verdict == verdict).count();
    let said: Vec<String> = ways.iter().filter(|(verdict, _)| of(*verdict) > 0).map(|(verdict, word)| format!("{} {word}", of(*verdict))).collect();
    if said.is_empty() { "none ran".into() } else { said.join(", ") }
}
