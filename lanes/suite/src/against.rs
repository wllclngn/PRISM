//! Old against new: Each test of a change run on the folder and on its old
//! tree, the two sides of one run, and what a test's two ends say of it. A
//! test is a command of the project's and its exit code is its whole answer,
//! as a step's is. It is a step of the project's suite with another part of
//! it asked for: It runs as the step that opens as it does, after what the
//! step is after, so each side is built ahead of its tests.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use prism_core::tools::quote;

use crate::file::{Hold, Project, Read, Step};
use crate::graph::{self, Picked, Suite};
use crate::report::{self, Outcome, Run, fact};

/// The two sides, as their steps are reported. The folder's goes first, so
/// what its build makes outside its tree stands when the old tree's needs a
/// place of its own there.
pub const NEW: &str = "new";
pub const OLD: &str = "old";

/// The time a test gets that is no step of the suite's and is given none: A
/// fault a test is for may be that nothing ends.
pub const LIMIT: Duration = Duration::from_secs(600);

/// What a command of PRISM's ends with where it ran nothing of what it was
/// asked.
const UNRUN: i32 = 2;

/// What is named in the place of a step for a test that is none.
pub const NONE: &str = "none";

/// What a step of the old tree's side named as it failed of what it found
/// none of there, by the step.
pub type Lacks = BTreeMap<usize, Vec<String>>;

/// One test as it is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    /// What runs, on either side.
    pub step: Step,
    /// The step of the suite it is, by its name.
    pub of: Option<String>,
}

impl Test {
    /// The `nth` test of a run of `project`, `words` its command: As the
    /// step `of` where one is named, or as the one that opens most alike. A
    /// command that opens as no step does is refused where there are steps,
    /// since nothing would build either side ahead of it, unless it is said
    /// to take none.
    pub fn of(project: &Project, nth: usize, words: &[String], of: Option<&str>, limit: Option<Duration>) -> Result<Test, String> {
        let names = || project.steps.iter().map(|step| step.name.as_str()).collect::<Vec<_>>().join(", ");
        let found = match of {
            Some(name) => match project.steps.iter().find(|step| step.name == name) {
                None if name != NONE => {
                    let names = if project.steps.is_empty() { "it has none".to_string() } else { names() };
                    return Err(format!("--as {name}: {} has no step of that name: {names}", project.name));
                }
                found => found,
            },
            // The first of them in the file, where several open it alike.
            None => project.steps.iter().rev().filter_map(|step| Some((alike(step, words)?, step))).max_by_key(|(alike, _)| *alike).map(|(_, step)| step),
        };
        if found.is_none() && of.is_none() && !project.steps.is_empty() {
            let said = words.iter().map(|word| quote(word)).collect::<Vec<_>>().join(" ");
            return Err(format!("{said} opens as no step of {}'s suite does, so nothing would build either side ahead of it: --as STEP names the one it runs as ({}), and --as {NONE} a test that takes none", project.name, names()));
        }
        let step = found.cloned().unwrap_or(Step { limit: LIMIT, ..Step::default() });
        let limit = limit.unwrap_or(step.limit);
        Ok(Test { step: Step { name: format!("test {nth}"), run: words.to_vec(), limit, kept: None, ..step }, of: found.map(|step| step.name.clone()) })
    }

    /// The command as a person types it.
    pub fn typed(&self) -> String {
        self.step.run.iter().map(|word| quote(word)).collect::<Vec<_>>().join(" ")
    }
}

/// How far `words` open as `step` does, the more the further and a step's
/// every word ahead of as many of another's: None where what they share says
/// no more than which program runs, a flag of it being no more than that.
fn alike(step: &Step, words: &[String]) -> Option<(usize, bool)> {
    let same = step.run.iter().zip(words).take_while(|(its, own)| its == own).count();
    let whole = same > 0 && same == step.run.len();
    (whole || words.iter().take(same).skip(1).any(|word| !word.starts_with('-'))).then_some((same, whole))
}

/// One side of the run: The project's own steps and the tests after them,
/// each under the box's hold. What the old tree's side runs of the suite goes
/// after the folder's own of the same name, so where the folder does not
/// build the old tree is not run.
fn side(project: &Project, name: &str, tests: &[Test]) -> Read {
    let own = |lean: &String| lean.strip_prefix(&project.name).and_then(|rest| rest.strip_prefix(':')).unwrap_or(lean).to_string();
    let as_run = |step: &Step| Step { after: step.after.iter().map(own).collect(), hold: if step.hold == Hold::None { Hold::Hold } else { step.hold }, ..step.clone() };
    let suite = project.steps.iter().map(|step| {
        let mut step = as_run(step);
        if name == OLD {
            step.after.push(format!("{NEW}:{}", step.name));
        }
        step
    });
    let steps = suite.chain(tests.iter().map(|test| as_run(&test.step))).collect();
    Read { project: Project { name: name.into(), steps, ..project.clone() }, faults: Vec::new(), parsed: true }
}

/// The run of `tests` on both sides of `project`: Every step it holds, and
/// the tests with what each is after.
pub fn joined(project: &Project, tests: &[Test]) -> Result<(Suite, Picked), String> {
    let (suite, _) = graph::joined(&[side(project, NEW, tests), side(project, OLD, tests)]);
    let named: Vec<String> = [NEW, OLD].iter().flat_map(|side| tests.iter().map(move |test| format!("{side}:{}", test.step.name))).collect();
    let picked = suite.pick(&named, &[], &[])?;
    Ok((suite, picked))
}

/// What a test's two ends say of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// It tells the change from what stood before it.
    Counts,
    PassedOnBoth,
    FailedOnBoth,
    FailedOnNew,
    NoneOnOld,
    NoneOnNew,
}

impl Reading {
    /// Every reading, those that answer a test first.
    const ALL: [Reading; 6] = [Reading::Counts, Reading::PassedOnBoth, Reading::FailedOnBoth, Reading::FailedOnNew, Reading::NoneOnOld, Reading::NoneOnNew];

    /// A test that did not start, that said so itself or that PRISM stopped
    /// gave no answer, and neither did a command of PRISM's that ran nothing
    /// of what it was asked, such as one in a guest that never came up, or
    /// one that failed on the old tree and is in `lacks`.
    pub fn of(test: &Test, old: &Outcome, new: &Outcome, lacks: &Lacks) -> Reading {
        let by_prism = test.step.run.first().is_some_and(|word| Path::new(word).file_name().is_some_and(|name| name == "prism"));
        let passed = |o: &Outcome| match &o.ended {
            _ if o.verdict.passed() => Some(true),
            Some(ended) if o.verdict.failed() && !(by_prism && ended.code == Some(UNRUN)) && !lacks.contains_key(&o.step) => Some(false),
            _ => None,
        };
        match (passed(old), passed(new)) {
            (_, None) => Reading::NoneOnNew,
            (Some(false), Some(true)) => Reading::Counts,
            (Some(true), Some(true)) => Reading::PassedOnBoth,
            (Some(false), Some(false)) => Reading::FailedOnBoth,
            (Some(true) | None, Some(false)) => Reading::FailedOnNew,
            (None, Some(true)) => Reading::NoneOnOld,
        }
    }

    pub fn said(self) -> &'static str {
        match self {
            Reading::Counts => "failed on old and passed on new",
            Reading::PassedOnBoth => "passed on both",
            Reading::FailedOnBoth => "failed on both",
            Reading::FailedOnNew => "failed on new",
            Reading::NoneOnOld => "no answer on old",
            Reading::NoneOnNew => "no answer on new",
        }
    }

    /// Whether the folder passed the test.
    pub fn holds(self) -> bool {
        matches!(self, Reading::Counts | Reading::PassedOnBoth | Reading::NoneOnOld)
    }
}

/// Each of `tests` with how it came out on the old tree and on the folder:
/// Those only that came to an end on both.
pub fn both_ends<'a>(suite: &Suite, tests: &'a [Test], outcomes: &'a [Outcome]) -> Vec<(&'a Test, &'a Outcome, &'a Outcome)> {
    let of = |side: &str, test: &Test| outcomes.iter().find(|o| suite.name(o.step) == format!("{side}:{}", test.step.name));
    tests.iter().filter_map(|test| Some((test, of(OLD, test)?, of(NEW, test)?))).collect()
}

/// The report: The run's head with `trees`, each test under what it is read
/// as with every end of it that is no plain pass, and then every step.
pub fn run_text(r: &Run, tests: &[Test], lacks: &Lacks, trees: &[(&str, String)]) -> String {
    let mut out = vec!["PRISM OLD AGAINST NEW".to_string(), fact("PRISM", r.version), fact("MADE", r.made)];
    out.extend(trees.iter().map(|(name, value)| fact(name, value)));
    out.extend(report::spent(r));
    let ends = both_ends(r.suite, tests, r.outcomes);
    for reading in Reading::ALL {
        let of: Vec<_> = ends.iter().filter(|(test, old, new)| Reading::of(test, old, new, lacks) == reading).collect();
        if !of.is_empty() {
            out.extend([String::new(), reading.said().to_uppercase()]);
        }
        for (test, old, new) in of {
            out.push(format!("{}: {}", test.step.name, test.typed()));
            out.extend([old, new].into_iter().filter(|o| !o.note.is_empty()).map(|o| report::ended_line(r.suite, o)));
        }
    }
    let built = |o: &&Outcome| o.verdict.failed() && !ends.iter().any(|(_, old, new)| [old.step, new.step].contains(&o.step));
    let failed: Vec<String> = r.outcomes.iter().filter(built).map(|o| report::ended_line(r.suite, o)).collect();
    if !failed.is_empty() {
        out.extend([String::new(), "FAILED".into()]);
        out.extend(failed);
    }
    out.push(String::new());
    out.extend(report::step_rows(r));
    out.join("\n") + "\n"
}
