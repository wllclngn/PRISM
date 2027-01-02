//! The line for the box: The order its places give, and runs that stand in
//! one, each this test binary run again as a run that takes the lock.

mod common;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::time::{Duration, Instant};

use common::{as_helper, fixture, signal, wait_for};
use prism_core::boxlock::{self, BoxLock, Hold};
use prism_core::child::{self, Spawn};
use prism_core::line::{self, Asks, Due, Id, Own, Place, Stands};
use prism_core::{guard, journal};

/// How long a turn that is due may take to come.
const COMES: Duration = Duration::from_secs(10);

/// A run that takes the lock PRISM_TEST_LOCK names as PRISM_TEST_ASKS says:
/// It writes its name to the case's log as it has the box, and ends with the
/// code it reads on its stdin.
#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = common::role() else { return };
    let path = PathBuf::from(std::env::var_os("PRISM_TEST_LOCK").expect("the lock's path"));
    let mut asks = Asks::default();
    for word in std::env::var("PRISM_TEST_ASKS").unwrap_or_default().split_whitespace() {
        let (flag, value) = word.split_once('=').unwrap_or((word, ""));
        assert!(asks.option(flag, || Ok(value.to_string())).expect("the line's option"), "{flag}");
    }
    let steps: Vec<String> = std::env::var("PRISM_TEST_STEPS").unwrap_or_default().split_whitespace().map(String::from).collect();
    let _guard = guard::install();
    let log = |what: &str| {
        let mut log = fs::OpenOptions::new().append(true).create(true).open(path.with_extension("log")).expect("the case's log");
        log.write_all(format!("{what}\n").as_bytes()).expect("the case's log");
    };
    let own = match Own::join(&path, None, &asks, steps.clone()) {
        Ok(own) => own,
        Err(e) => {
            println!("REFUSED {e}");
            guard::exit(2);
        }
    };
    println!("READY");
    let mut said = BufReader::new(std::io::stdin());
    let mut word = || {
        let mut line = String::new();
        said.read_line(&mut line).expect("its stdin");
        line.trim().to_string()
    };
    if !steps.is_empty() {
        // A suite: Each word is a step that ends, told as STEP=passed, "box"
        // for the box or "go" to let it go. The last is its code.
        let mut held = None;
        loop {
            match word().as_str() {
                "box" => {
                    own.again();
                    held = BoxLock::take_from(&own, &path, None).expect("its turn comes").own();
                    log(&role);
                }
                "go" => drop(held.take()),
                other => match other.split_once('=') {
                    Some((step, passed)) => own.ended(step, passed == "passed"),
                    None => {
                        drop(held);
                        guard::exit(other.parse().expect("its code"))
                    }
                },
            }
        }
    }
    let code = match BoxLock::take_from(&own, &path, None).expect("its turn comes") {
        Hold::Own(_lock) => {
            log(&role);
            word().parse().expect("its code")
        }
        Hold::Never(name) => {
            log(&format!("{role} never, {name}"));
            77
        }
        Hold::Under(by) => panic!("under {by:?}"),
    };
    guard::exit(code)
}

/// A run of a case, in the line as it is started: What it was told to end
/// with is written to `says`.
struct Run {
    child: Child,
    says: ChildStdin,
}

impl Run {
    /// Tell it `word`: A code ends it, once it has the box.
    fn told(&mut self, word: &str) {
        writeln!(self.says, "{word}").expect("it reads");
    }

    fn ends(mut self) -> Option<i32> {
        assert!(wait_for(COMES, Duration::from_millis(5), || self.child.try_wait().unwrap().is_some()), "it ends");
        self.child.wait().unwrap().code()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Case {
    lock: PathBuf,
    /// The folder its runs start in, which names their project.
    project: PathBuf,
}

impl Case {
    fn new(name: &str) -> Case {
        let dir = fixture(&format!("line-{name}"));
        let project = dir.join("proj");
        fs::create_dir_all(&project).unwrap();
        Case { lock: dir.join("box.lock"), project }
    }

    fn started(&self, name: &str, asks: &str, steps: &str) -> Run {
        let mut child = as_helper(name)
            .current_dir(&self.project)
            .env("PRISM_TEST_LOCK", &self.lock)
            .env("PRISM_TEST_ASKS", asks)
            .env("PRISM_TEST_STEPS", steps)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let says = child.stdin.take().unwrap();
        let (_, mut rest) = common::until_ready(child.stdout.take().unwrap());
        // What it prints is read to its end, so it never waits on a pipe.
        std::thread::spawn(move || drop(rest.read_to_end(&mut Vec::new())));
        Run { child, says }
    }

    /// A run in the line once this returns.
    fn run(&self, name: &str, asks: &str) -> Run {
        self.started(name, asks, "")
    }

    fn log(&self) -> Vec<String> {
        fs::read_to_string(self.lock.with_extension("log")).unwrap_or_default().lines().map(String::from).collect()
    }

    /// Whether the log comes to hold `want` and nothing else.
    fn logs(&self, want: &[&str]) {
        let came = wait_for(COMES, Duration::from_millis(5), || self.log().len() >= want.len());
        assert!(came && self.log() == want, "{want:?}: {:?}", self.log());
    }

    fn line(&self) -> Vec<Place> {
        line::places_of(&self.lock)
    }

    /// Each of `runs` in the log's order told to pass as it has the box, and
    /// the order they had it in.
    fn passes(&self, mut runs: Vec<(&str, Run)>, before: usize) -> Vec<String> {
        for n in before..before + runs.len() {
            assert!(wait_for(COMES, Duration::from_millis(5), || self.log().len() > n), "nobody goes next: {:?}\n{:#?}", self.log(), self.line());
            let name = self.log()[n].clone();
            let at = runs.iter().position(|(run, _)| *run == name).unwrap_or_else(|| panic!("{name} is none of the case's"));
            let (_, mut run) = runs.remove(at);
            run.told("0");
            assert_eq!(run.ends(), Some(0), "{name}");
        }
        self.log()[before..].to_vec()
    }
}

fn place(pid: u32, asked: u64, later: bool, after: &[(&str, u32)]) -> Place {
    let id = |pid| Id { pid, start: 1, nth: 1 };
    Place {
        id: id(pid),
        project: format!("p{pid}"),
        job: None,
        steps: Vec::new(),
        after: after.iter().map(|(name, pid)| (name.to_string(), id(*pid))).collect(),
        later,
        asked,
        stands: Stands::Waits,
        ended: BTreeMap::new(),
    }
}

fn pids(line: &[Place]) -> Vec<u32> {
    line::order(line).into_iter().map(|at| line[at].id.pid).collect()
}

/// The order turns on what a place is after first, then on whether it lets
/// others ahead, then on when it asked, whatever order the places are read
/// in.
#[test]
fn places_go_as_they_asked_and_those_that_let_others_ahead_behind_them() {
    let line = [place(1, 10, true, &[]), place(2, 40, false, &[]), place(3, 20, false, &[]), place(4, 30, true, &[]), place(5, 25, false, &[])];
    assert_eq!(pids(&line), [3, 5, 2, 1, 4]);
    let mut turned = line.to_vec();
    turned.reverse();
    assert_eq!(pids(&turned), [3, 5, 2, 1, 4], "however they are read");
    assert_eq!(line::next(&line, 100).map(|at| line[at].id.pid), Some(3));
    assert_eq!(line::next(&[], 100), None);
}

/// A place goes after what it names. What others go after goes as early as
/// the first of them, so work for the night that someone waits on by day
/// goes by day, and all it goes after with it.
#[test]
fn a_place_goes_after_what_it_names_which_goes_as_early_as_it() {
    // 4 goes after 3, which goes after 1: Both let others ahead, and both go
    // with 4, behind 2, which asked before it, and ahead of 5.
    let line = [place(1, 10, true, &[]), place(2, 20, false, &[]), place(3, 25, true, &[("p1", 1)]), place(4, 30, false, &[("p3", 3)]), place(5, 40, false, &[])];
    assert_eq!(pids(&line), [2, 1, 3, 4, 5]);
    assert_eq!(line::due(&line, 0, 100), Due::Now);
    assert_eq!(line::due(&line, 3, 100), Due::NotYet);

    // What passed holds nobody, and with it gone from the wait 1 and 3 go
    // where they asked to.
    let mut line = line.to_vec();
    line[2].stands = Stands::Ended(true);
    assert_eq!(line::due(&line, 3, 100), Due::Now);
    let waiting: Vec<u32> = line::order(&line).into_iter().filter(|at| line[*at].stands == Stands::Waits).map(|at| line[at].id.pid).collect();
    assert_eq!(waiting, [2, 4, 5, 1]);
}

/// What a place is after that has the box, lets it go, ends or was killed:
/// Whether the place goes, and who goes meanwhile.
#[test]
fn a_place_goes_once_what_it_is_after_has_passed_and_never_where_it_did_not() {
    let mut line = [place(1, 10, false, &[]), place(2, 20, false, &[("p1", 1)]), place(3, 30, false, &[])];
    let mut stands = |stands: Stands, now: u64| {
        line[0].stands = stands;
        (line::due(&line, 1, now), line::next(&line, now).map(|at| line[at].id.pid))
    };
    assert_eq!(stands(Stands::Has, 100), (Due::NotYet, Some(3)));
    assert_eq!(stands(Stands::Between, 100), (Due::NotYet, Some(3)), "a suite between two projects holds up no one");
    // It let the box go at 10: Its word is on its way for two seconds, in
    // which no one goes ahead of the one it lets go.
    assert_eq!(stands(Stands::Leaves, 2_000_000_009), (Due::Soon, None));
    assert_eq!(stands(Stands::Leaves, 2_000_000_010), (Due::NotYet, Some(3)), "and one that takes longer holds up no one");
    assert_eq!(stands(Stands::Ended(true), 100), (Due::Now, Some(2)));
    assert_eq!(stands(Stands::Ended(false), 100), (Due::Never("p1".into()), Some(3)));
    assert_eq!(line::due(&line[1..], 0, 100), Due::Never("p1".into()), "one that was killed left no word");
}

/// A suite's steps are named by its project for all of them or one by one,
/// and one that had not ended as its run did never ran.
#[test]
fn a_step_of_a_suite_passes_by_its_own_word() {
    let mut suite = place(1, 10, false, &[]);
    suite.steps = ["a:one", "a:two", "b:one"].map(String::from).to_vec();
    suite.ended.insert("a:one".into(), true);
    assert_eq!([suite.passed("a:one"), suite.passed("a:two"), suite.passed("a"), suite.passed("p1")], [Some(true), None, None, None]);
    suite.ended.insert("a:two".into(), true);
    assert_eq!([suite.passed("a"), suite.passed("b")], [Some(true), None]);
    suite.stands = Stands::Ended(false);
    assert_eq!([suite.passed("a"), suite.passed("b:one"), suite.passed("p1")], [Some(true), Some(false), Some(false)]);
    suite.ended.insert("a:one".into(), false);
    assert_eq!(suite.passed("a"), Some(false));
}

/// A place reads back as it was written, whatever its words hold, and a file
/// cut short is no place.
#[test]
fn a_place_reads_back_as_it_was_written() {
    let mut place = place(7, 1_766_000_000_123_456_789, true, &[("a b:c%", 9), ("x", 10)]);
    place.project = "SYSTEM PROGRAMS\nμ".into();
    place.job = Some("night".into());
    place.steps = vec!["p:one".into(), "p:two".into()];
    place.ended = BTreeMap::from([("p:one".into(), true), ("p:two".into(), false)]);
    for stands in [Stands::Waits, Stands::Has, Stands::Between, Stands::Leaves, Stands::Ended(true), Stands::Ended(false)] {
        place.stands = stands;
        let text = place.text();
        assert_eq!(Place::parsed(place.id, &text).as_ref(), Some(&place), "{}", String::from_utf8_lossy(&text));
        let cut = text.iter().rposition(|b| *b == b's').unwrap();
        assert_eq!(Place::parsed(place.id, &text[..cut]).filter(|read| read.stands == stands && *read == place), None);
    }
    assert_eq!(place.called().as_deref(), Some("SYSTEM PROGRAMS\nμ:night"));
}

#[test]
fn the_lines_options_are_read_and_refused_by_name() {
    let read = |flag: &str, value: &str| {
        let mut asks = Asks::default();
        asks.option(flag, || Ok(value.to_string())).map(|its| (its, asks))
    };
    let asks = |job: Option<&str>, after: &[&str], later: bool| Asks { job: job.map(String::from), after: after.iter().map(|name| name.to_string()).collect(), later };
    assert_eq!(read("--later", ""), Ok((true, asks(None, &[], true))));
    assert_eq!(read("--job", "night-1.b_μ"), Ok((true, asks(Some("night-1.b_μ"), &[], false))));
    assert_eq!(read("--after", " a , b:c,"), Ok((true, asks(None, &["a", "b:c"], false))));
    assert_eq!(read("--json", ""), Ok((false, Asks::default())), "another's option is left alone");
    for bad in ["", "a b", "a:b", "a/b"] {
        assert_eq!(read("--job", bad).unwrap_err(), format!("--job {bad}: a name of letters, digits, - _ and ."));
    }
    assert_eq!(read("--after", " ,").unwrap_err(), "--after names no job");
    let given = |asks: Asks| asks.given();
    assert_eq!([given(Asks::default()), given(asks(None, &["a"], true)), given(asks(Some("j"), &[], true)), given(asks(None, &[], true))], [None, Some("--after"), Some("--job"), Some("--later")]);
}

/// Runs that stand in one line have the box in its order, one at a time, and
/// one that was first waits for one that came later and goes ahead of it. The
/// folder holds nothing once they have ended.
#[test]
fn runs_have_the_box_in_the_lines_order() {
    let case = Case::new("order");
    let mut first = case.run("first", "");
    case.logs(&["first"]);
    let night = case.run("night", "--later --job=night");
    // It is next, and waits on the lock itself.
    assert!(wait_for(COMES, Duration::from_millis(5), || !boxlock::waiters(&case.lock).is_empty()), "the one that is next waits on the lock");
    let two = case.run("two", "");
    let three = case.run("three", "--after=night");
    let four = case.run("four", "");
    let names: Vec<Option<String>> = line::order(&case.line()).into_iter().map(|at| case.line()[at].called()).collect();
    assert_eq!(names, [None, None, Some("proj:night".into()), None, None], "first has the box, then two, night for three, three and four");
    first.told("0");
    assert_eq!(first.ends(), Some(0));
    let order = case.passes(vec![("night", night), ("two", two), ("three", three), ("four", four)], 1);
    assert_eq!(order, ["two", "night", "three", "four"]);
    assert!(wait_for(COMES, Duration::from_millis(5), || fs::read_dir(case.lock.with_extension("line")).unwrap().next().is_none()), "every place is gone");
    assert!(boxlock::holder(&case.lock).is_none());
}

/// A run whose job did not pass ends the wait of whoever goes after it, and
/// of whoever goes after that, and the rest go on. One that was killed as it
/// had the box left no word, which is no pass.
#[test]
fn what_goes_after_a_run_that_did_not_pass_never_starts() {
    let case = Case::new("never");
    let mut fails = case.run("fails", "--job=build");
    case.logs(&["fails"]);
    let tests = case.run("tests", "--after=build --job=tests");
    let report = case.run("report", "--after=proj:tests");
    let other = case.run("other", "--job=other");
    fails.told("1");
    assert_eq!(fails.ends(), Some(1));
    assert_eq!((tests.ends(), report.ends()), (Some(77), Some(77)));
    assert!(wait_for(COMES, Duration::from_millis(5), || case.log().len() == 4), "{:?}", case.log());
    let mut said = case.log();
    said.sort();
    assert_eq!(said, ["fails", "other", "report never, proj:tests", "tests never, proj:build"]);

    let last = case.run("last", "--after=other");
    signal(other.child.id(), "KILL");
    assert_eq!(last.ends(), Some(77));
    assert_eq!(case.log().last().unwrap(), "last never, proj:other");
    drop(other);
    let mut after = case.run("after", "");
    after.told("0");
    assert_eq!(after.ends(), Some(0), "the box is anyone's again");
}

/// A run that ends 78 passed, and what goes after it goes: Which part of it
/// could not run is its own to say.
#[test]
fn what_goes_after_a_run_that_passed_but_for_a_part_goes() {
    let case = Case::new("partly");
    let mut partly = case.run("partly", "--job=tests");
    case.logs(&["partly"]);
    let mut report = case.run("report", "--after=tests");
    partly.told("78");
    assert_eq!(partly.ends(), Some(78));
    report.told("0");
    assert_eq!(report.ends(), Some(0));
    assert_eq!(case.log(), ["partly", "report"]);
}

/// A run that is killed where it stands, its watcher with it, holds up no
/// one: The next in the line is told by its end.
#[test]
fn a_run_killed_in_the_line_holds_nobody_up() {
    let case = Case::new("killed");
    let mut holds = case.run("holds", "");
    case.logs(&["holds"]);
    let next = case.run("next", "");
    let (behind, last) = (case.run("behind", ""), case.run("last", ""));
    let watcher = fs::read_to_string(format!("/proc/{0}/task/{0}/children", next.child.id())).unwrap();
    for pid in watcher.split_whitespace().map(|pid| pid.parse().unwrap()).chain([next.child.id()]) {
        signal(pid, "KILL");
    }
    drop(next);
    let start = Instant::now();
    holds.told("0");
    assert_eq!(holds.ends(), Some(0));
    assert_eq!(case.passes(vec![("behind", behind), ("last", last)], 1), ["behind", "last"]);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

/// A program that takes the lock and knows no line still has the box alone,
/// and the line goes on once it lets go.
#[test]
fn a_program_that_knows_no_line_never_shares_the_box() {
    let case = Case::new("outside");
    let held = case.lock.with_extension("held");
    let script = "touch \"$0\"; sleep 0.5; rm \"$0\"";
    let mut flock = Spawn::new([OsStr::new("flock"), case.lock.as_os_str(), OsStr::new("sh"), OsStr::new("-c"), OsStr::new(script), held.as_os_str()]).start().expect("flock(1) runs");
    assert!(wait_for(COMES, Duration::from_millis(5), || held.exists()));
    let mut run = case.run("run", "");
    case.logs(&["run"]);
    assert!(!held.exists(), "the box is the run's once flock(1) let it go");
    run.told("0");
    assert_eq!(run.ends(), Some(0));
    flock.stop();
}

/// Another run goes after one step of a suite that is still to run others:
/// Once the step has passed and the suite has let go of the box. What a
/// suite that is between two projects does holds nobody up.
#[test]
fn a_run_goes_after_one_step_of_a_suite() {
    let case = Case::new("suite");
    let mut suite = case.started("suite", "", "a:unit a:gate b:all");
    let early = case.run("early", "");
    case.logs(&["early"]);
    suite.told("box");
    let unit = case.run("unit", "--after=a:unit");
    let all = case.run("all", "--after=b");
    let mut early = early;
    early.told("0");
    assert_eq!(early.ends(), Some(0));
    case.logs(&["early", "suite"]);
    suite.told("a:unit=passed");
    suite.told("a:gate=failed");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(case.log(), ["early", "suite"], "the suite has the box yet");
    suite.told("go");
    let mut unit = unit;
    case.logs(&["early", "suite", "unit"]);
    suite.told("box");
    unit.told("0");
    assert_eq!(unit.ends(), Some(0));
    case.logs(&["early", "suite", "unit", "suite"]);
    suite.told("b:all=failed");
    suite.told("1");
    assert_eq!((suite.ends(), all.ends()), (Some(1), Some(77)));
}

/// How long a step's own command stands in the line is told where it is not
/// next, though no table of the kernel's knows it waits.
#[test]
fn a_wait_in_the_line_is_told_to_the_run_that_leaves_the_box_to_it() {
    let case = Case::new("told");
    let mut first = case.run("first", "");
    case.logs(&["first"]);
    let mut second = case.run("second", "");
    let mut queued = boxlock::Queued::at(&case.lock, None).unwrap();
    let mut third = case.run("third", "");
    let inside = third.child.id();
    let mut until = |want: bool| {
        wait_for(COMES, Duration::from_millis(20), || {
            child::wait_any([], queued.event().as_slice(), queued.ask().min(Duration::from_millis(100)));
            queued.look(|| vec![inside]) == Some(want)
        })
    };
    assert!(until(true), "it stands in the line");
    assert!(!boxlock::waiters(&case.lock).contains(&inside), "and waits on no lock");
    first.told("0");
    second.told("0");
    assert_eq!((first.ends(), second.ends()), (Some(0), Some(0)));
    case.logs(&["first", "second", "third"]);
    assert!(until(false), "it has the box");
    assert!(queued.waited() > Duration::ZERO);
    third.told("0");
    assert_eq!(third.ends(), Some(0));
}

/// A folder cleared from outside loses nobody their place: A run that waits
/// its turn puts it back at once, and one that waits on the lock as it has
/// it, ahead of whoever took itself for the next meanwhile.
#[test]
fn a_run_whose_place_was_cleared_away_stands_where_it_stood() {
    let case = Case::new("cleared");
    let mut first = case.run("first", "");
    case.logs(&["first"]);
    let waits_on_the_lock = |run: &Run| wait_for(COMES, Duration::from_millis(5), || boxlock::waiters(&case.lock).contains(&run.child.id()));
    let second = case.run("second", "");
    assert!(waits_on_the_lock(&second), "it is next");
    let third = case.run("third", "");
    let cleared = |run: &Run| {
        let place = case.line().into_iter().find(|place| place.id.pid == run.child.id()).expect("it stands in the line");
        fs::remove_file(case.lock.with_extension("line").join(format!("{}-{}-{}", place.id.pid, place.id.start, place.id.nth))).unwrap();
    };
    cleared(&third);
    assert!(wait_for(COMES, Duration::from_millis(5), || case.line().iter().any(|place| place.id.pid == third.child.id())), "{:#?}", case.line());
    cleared(&second);
    assert!(waits_on_the_lock(&third), "with nobody ahead of it that it can see, it is next");
    first.told("0");
    assert_eq!(first.ends(), Some(0));
    assert_eq!(case.passes(vec![("second", second), ("third", third)], 1), ["second", "third"]);
}

/// What a run asks to go after has to be in the line, or running: A name no
/// one has is refused as it is asked, with nothing waited for.
#[test]
fn a_name_nothing_in_the_line_has_is_refused_at_once() {
    let case = Case::new("unknown");
    let mut out = as_helper("late")
        .current_dir(&case.project)
        .env("PRISM_TEST_LOCK", &case.lock)
        .env("PRISM_TEST_ASKS", "--after=nobody")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = String::new();
    out.stdout.take().unwrap().read_to_string(&mut said).unwrap();
    assert_eq!(out.wait().unwrap().code(), Some(2), "{said}");
    assert!(said.contains("REFUSED --after nobody: nothing in the line is called that, and prism queue lists what is"), "{said}");
    assert!(case.line().is_empty());
}

/// A lock taken and let go within one process leaves its place behind as one
/// that is about to end, and the same process has the box again.
#[test]
fn a_process_takes_the_box_twice() {
    let lock = fixture("line-twice").join("box.lock");
    for _ in 0..2 {
        let held = BoxLock::take(&lock, None).expect("it is free");
        assert!(matches!(held, Hold::Own(_)));
        assert_eq!(line::places_of(&lock).iter().filter(|place| place.stands == Stands::Has).count(), 1);
        drop(held);
    }
    assert!(line::places_of(&lock).iter().all(|place| place.stands == Stands::Leaves));
    assert!(Path::new(&lock.with_extension("line")).is_dir());
}
