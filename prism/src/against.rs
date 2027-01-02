//! prism old test: Each test of a change run on a project's folder and on
//! its old tree, and what came of it on the two.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use prism_arms::old::{self, Old, Standing};
use prism_arms::side::{Outside, Side};
use prism_core::line;
use prism_core::log::{self, Level, listed};
use prism_core::paths;
use prism_core::tree::Frozen;
use prism_core::user::{self, User};
use prism_records::Layout;
use prism_sched::SchedExt;
use prism_suite::against::{self, Lacks, NEW, OLD, Reading, Test};
use prism_suite::file::{self, Found, Need, Project, Step};
use prism_suite::graph::{self, Suite};
use prism_suite::report::{Outcome, Run};
use prism_vm::boot::Places;

use crate::json::Json;
use crate::old::{made_at, not_its, sides, stood_on, tree_json};
use crate::suite::{self, Over, View, Views};
use crate::{Ends, Stop, beside, left, setup_error};

/// What the form is asked.
pub struct Asked<'a> {
    pub folder: &'a Path,
    /// Each test's words.
    pub tests: &'a [Vec<String>],
    /// The step of the suite they run as, where one is named.
    pub step: Option<&'a str>,
    /// The tests of the folder's that are left off the old tree.
    pub without: &'a [PathBuf],
    pub limit: Option<Duration>,
    pub json: bool,
    pub floor: Level,
}

/// Run each test on both sides of the project `name`, whose old tree stands
/// at `at`.
pub fn run(a: &Asked, name: &str, at: &Path, me: &User) -> Ends {
    crate::intro("old test", None);
    let folder = std::fs::canonicalize(a.folder).map_err(|e| setup_error(format!("{}: {e}", a.folder.display())))?;
    let project = project(&folder, me)?;
    let old = standing(at, &folder, me).map_err(setup_error)?;
    let tests = a.tests.iter().enumerate().map(|(n, words)| Test::of(&project, n + 1, words, a.step, a.limit));
    let tests = tests.collect::<Result<Vec<Test>, String>>().map_err(setup_error)?;
    let (suite, picked) = against::joined(&project, &tests).map_err(setup_error)?;
    let layout = Layout::for_user(me);
    if let Some(why) = user::refused(&layout.tmp, Some(me)) {
        return Err(setup_error(why));
    }
    if let Err(e) = log::start("prism-old", &layout.tmp, a.floor, Some(me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    for test in &tests {
        let of = test.of.as_ref().map_or_else(|| "no step of the suite's, so none goes ahead of it".into(), |step| format!("as the step {step}"));
        log::info(format!("{}: {}, {of}", test.step.name.to_uppercase(), test.typed()));
    }
    let (views, side) = sent(&old, &folder, &project, a, name, me).map_err(setup_error)?;
    let text = {
        let (tests, side) = (tests.clone(), Arc::clone(&side));
        let mut trees = vec![("PROJECT", name.to_string()), ("NEW", folder.display().to_string()), ("OLD", format!("{}, made {}", at.display(), made_at(&old))), ("OLD TREE", old.made.tree.clone()), ("OLD COMMIT", stood_on(&old))];
        trees.extend((!a.without.is_empty()).then(|| ("OLD WITHOUT", format!("{} of the folder's tests", listed(&names(a.without.to_vec()))))));
        move |r: &Run| {
            let lacks = lacking(r.suite, r.outcomes, &side);
            let trees = [&trees[..], &[("SCHEDULER", SchedExt::system().arm())], &found(r.suite, &side, &lacks)].concat();
            against::run_text(r, &tests, &lacks, &trees)
        }
    };
    let asked = suite::Asked { suite, picked, views, text: Box::new(text), kept: "prism-old", wanted: Some(OLD) };
    let over = suite::over(asked, false, me, &layout)?;
    for stray in side.strays() {
        log::warn(format!("the old tree built in {}, where nothing of the folder's stood: Remove it before the folder builds there", stray.display()));
    }
    let code = answered(a, name, &old, &tests, &side, &over);
    log::finish();
    Ok(code)
}

/// Why no test of `a` runs as it is asked: A word of one names a file of
/// `names`, the folder's, that is left off the old tree, which would run
/// another in its place or none.
fn left_off(a: &Asked, names: &[PathBuf]) -> Option<String> {
    let off: Vec<&PathBuf> = names.iter().filter(|name| a.without.iter().any(|path| name.starts_with(path))).collect();
    a.tests.iter().flatten().filter(|word| !word.is_empty()).find_map(|word| {
        let named = off.iter().find(|name| name.starts_with(word) || name.ends_with(word) || name.file_stem().is_some_and(|stem| stem == word.as_str()))?;
        Some(format!("{word}: --without leaves {} off the old tree, so a test of it is a run of its own", named.display()))
    })
}

/// What the old tree's side read of the folder's own, and `lacks`, what its
/// steps named of the rest.
fn found(suite: &Suite, side: &Side, lacks: &Lacks) -> Vec<(&'static str, String)> {
    let given = names(side.given());
    let by: Vec<String> = lacks.keys().map(|at| suite.name(*at)).collect();
    let mut of: Vec<String> = lacks.values().flatten().cloned().collect();
    of.sort();
    of.dedup();
    let reads = (!given.is_empty()).then(|| ("OLD READS", format!("{} of the folder's own", listed(&given))));
    let lacks = (!by.is_empty()).then(|| ("OLD LACKS", format!("{}, named by {}: The step's needs name what it gets", listed(&of), listed(&by))));
    reads.into_iter().chain(lacks).collect()
}

/// What each step that failed on the old tree names, in what it printed, of
/// what it found none of there: What it failed for.
fn lacking(suite: &Suite, outcomes: &[Outcome], side: &Side) -> Lacks {
    let of = |o: &Outcome| {
        let log = std::fs::read(o.log.as_ref()?).ok()?;
        // The log opens with the command on a line of its own.
        let said = String::from_utf8_lossy(&log).split_once('\n').map(|(_, said)| said.to_string())?;
        let lacks = names(side.lacks(&needs(suite.step(o.step), &side.folder), &said));
        (!lacks.is_empty()).then_some((o.step, lacks))
    };
    outcomes.iter().filter(|o| o.verdict.failed() && suite.project(o.step).name == OLD).filter_map(of).collect()
}

/// Each of `paths` as a person writes it, a folder with no slash after it.
fn names(paths: Vec<PathBuf>) -> Vec<String> {
    paths.iter().map(|path| path.display().to_string().trim_end_matches('/').to_string()).collect()
}

/// The project in `folder` as its suite file has it, or one of no steps
/// where it holds no such file. Every fault of the file is said first.
fn project(folder: &Path, me: &User) -> Result<Project, Stop> {
    let at = Found::project(folder.to_path_buf());
    if !at.file.is_file() {
        return Ok(Project { root: at.root, ..Project::default() });
    }
    let read = file::suite_at(&at, &me.home);
    let (_, joined) = graph::joined(std::slice::from_ref(&read));
    let faults: Vec<&String> = read.faults.iter().chain(&joined).collect();
    for fault in &faults {
        log::error(format!("FAULT: {}: {fault}", at.file.display()));
    }
    if faults.is_empty() { Ok(read.project) } else { Err(Stop(2)) }
}

/// The old tree at `at`, `folder`'s own and whole.
fn standing(at: &Path, folder: &Path, me: &User) -> Result<Old, String> {
    match old::standing(at, me) {
        Standing::Tree(old) => not_its(&old, folder).map_or(Ok(old), Err),
        Standing::Nothing => Err(format!("no old tree stands at {}: prism old make makes it ahead of a change's first edit, and prism old make --commit HEAD one of the last commit", at.display())),
        Standing::Other(why) => Err(format!("{} is no old tree PRISM made{}", at.display(), why.map(|why| format!(": {why}")).unwrap_or_default())),
    }
}

/// Both sides as the run is sent, by what a step of each finds, and the old
/// tree's. Every other folder the suite's file freezes is as it was sent for
/// both.
fn sent(old: &Old, folder: &Path, project: &Project, a: &Asked, name: &str, me: &User) -> Result<(Views, Arc<Side>), String> {
    let others = project.freeze.iter().filter(|other| std::fs::canonicalize(other).is_ok_and(|other| other != folder));
    let folders: Vec<PathBuf> = std::iter::once(folder.to_path_buf()).chain(others.cloned()).collect();
    let taken = crate::frozen(&folders, me)?;
    let mut names = vec![name.to_string()];
    names.extend(folder.file_name().map(|own| own.to_string_lossy().to_lowercase()).filter(|own| own != name));
    let places = Places::for_home(&me.home);
    let outside = Outside { roots: paths::build_roots(&me.home), names, disks: places.disks(), old_disks: places.old_disks(name) };
    let side = Arc::new(Side::take(old, &taken[0], a.without, taken[0].at.with_file_name("old"), &sides(name, me), outside, me)?);
    if let Some(why) = left_off(a, &taken[0].names) {
        return Err(why);
    }
    // What is laid later hides what it is laid over: A folder that holds the
    // project's goes ahead of it.
    let (above, beside): (Vec<Frozen>, Vec<Frozen>) = taken[1..].iter().cloned().partition(|other| folder.starts_with(&other.folder));
    let (as_old, of_old) = (Arc::clone(&side), me.clone());
    let old_view = move |step: &Step| {
        let given = [crate::laid(&above, &of_old)?, as_old.laid(&needs(step, &as_old.folder), &of_old)?, crate::laid(&beside, &of_old)?];
        Ok(given.concat())
    };
    let me = me.clone();
    let new_view = move |_: &Step| crate::laid(&taken, &me);
    Ok((vec![(NEW.into(), Box::new(new_view) as View), (OLD.into(), Box::new(old_view) as View)], side))
}

/// The paths `step` says it needs, and its own program where that is one.
fn needs(step: &Step, folder: &Path) -> Vec<PathBuf> {
    let named = step.needs.iter().filter_map(|need| match need {
        Need::Path(path) => Some(path.clone()),
        Need::Program(program) => Some(folder.join(program)),
        _ => None,
    });
    named.chain(step.run.first().map(|program| folder.join(program))).collect()
}

/// What came of the run, its document printed where it was asked for: The
/// exit code.
fn answered(a: &Asked, name: &str, old: &Old, tests: &[Test], side: &Side, over: &Over) -> i32 {
    let (outcomes, suite) = (over.course.outcomes(), &over.course.asked.suite);
    let builds = |o: &&Outcome| o.verdict.failed() && suite.project(o.step).name == OLD && !tests.iter().any(|test| test.step.name == suite.step(o.step).name);
    if let Some(unbuilt) = outcomes.iter().find(builds) {
        log::warn(format!("{} failed with the folder's tests over the old tree's: --without PATH leaves one off that does not build there", suite.name(unbuilt.step)));
    }
    let (read, lacks) = (against::both_ends(suite, tests, &outcomes), lacking(suite, &outcomes, side));
    let readings: Vec<Reading> = read.iter().map(|(test, old, new)| Reading::of(test, old, new, &lacks)).collect();
    let code = match readings.iter().all(|reading| reading.holds()) {
        false => 1,
        true if readings.iter().all(|reading| *reading == Reading::Counts) => 0,
        true => line::PARTLY,
    };
    if a.json {
        let one = |((test, old, new), reading): (&(&Test, &Outcome, &Outcome), &Reading)| {
            Json::obj([
                ("command", Json::Arr(test.step.run.iter().map(Json::str).collect())),
                ("as", Json::opt_str(test.of.clone())),
                ("reading", Json::str(reading.said())),
                (OLD, suite::step_json(suite, old)),
                (NEW, suite::step_json(suite, new)),
            ])
        };
        let mut doc = vec![
            ("project", Json::str(name)),
            (OLD, Json::Obj(tree_json(old))),
            (NEW, Json::str(a.folder.to_string_lossy())),
            ("without", Json::Arr(names(a.without.to_vec()).iter().map(Json::str).collect())),
            ("tests", Json::Arr(read.iter().zip(&readings).map(one).collect())),
            ("report", Json::str(over.course.to.to_string_lossy())),
            ("counts", Json::Bool(code == 0)),
        ];
        doc.extend(beside::fields(over.beside.as_ref()));
        doc.extend(left::fields(over.left.as_ref()));
        crate::print_json(Json::obj(doc));
    }
    code
}
