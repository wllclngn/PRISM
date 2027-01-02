//! Old against new: A test as the step of the suite it is, the two sides in
//! one run, and what a test's two ends say of it.
mod common;

use std::time::Duration;

use common::{parsed, words};
use prism_core::child::Ended;
use prism_suite::against::{self, LIMIT, Lacks, NEW, OLD, Reading, Test};
use prism_suite::file::{Hold, Project};
use prism_suite::graph::Suite;
use prism_suite::report::{Outcome, Run};
use prism_suite::run::Verdict;

/// A project as its file says: A step of another project's ahead of its
/// first, a build, two steps of the same words under two environments and one
/// that opens with as many of a command's words as either.
fn project() -> Project {
    let read = parsed(
        "muemacs",
        "project = \"muemacs\"\nenv = { B = \"/tmp/b\" }\n\
         [[step]]\nname = \"configure\"\nrun = [\"cmake\"]\nlimit = \"5m\"\nafter = [\"montauk:unit\"]\n\
         [[step]]\nname = \"build\"\nrun = [\"cmake\", \"--build\"]\nlimit = \"20m\"\nafter = [\"muemacs:configure\"]\n\
         [[step]]\nname = \"c-tests\"\nrun = [\"python3\", \"tests/run.py\", \"c\"]\nlimit = \"15m\"\nafter = [\"build\"]\nskip = [77]\n\
         [[step]]\nname = \"c-tests-sanitized\"\nrun = [\"python3\", \"tests/run.py\", \"c\"]\nlimit = \"30m\"\nafter = [\"build\"]\nenv = { B = \"/tmp/s\" }\n\
         [[step]]\nname = \"all\"\nrun = [\"python3\", \"tests/run.py\"]\nlimit = \"1h\"\nheld = \"it takes an hour\"\n\
         [[step]]\nname = \"lint\"\nrun = [\"python3\", \"-B\", \"tests/lint.py\"]\nlimit = \"1m\"\n\
         [[step]]\nname = \"unit\"\nrun = [\"ctest\", \"--test-dir\", \"/tmp/b\", \"--verbose\"]\nlimit = \"1m\"\nafter = [\"build\"]\n",
    );
    assert_eq!(read.faults, Vec::<String>::new());
    read.project
}

fn test(nth: usize, command: &[&str], of: Option<&str>, limit: Option<u64>) -> Result<Test, String> {
    Test::of(&project(), nth, &words(command), of, limit.map(Duration::from_secs))
}

#[test]
fn a_test_is_the_step_that_opens_most_as_it_does() {
    let one = test(1, &["python3", "tests/run.py", "c", "undo"], None, None).unwrap();
    assert_eq!((one.of.as_deref(), one.step.name.as_str(), one.step.limit, one.step.skip.as_slice()), (Some("c-tests"), "test 1", Duration::from_secs(900), &[77][..]));
    assert_eq!((one.step.run.clone(), one.step.after.clone()), (words(&["python3", "tests/run.py", "c", "undo"]), words(&["build"])));
    assert_eq!(one.typed(), "python3 tests/run.py c undo");
    // Another of the same words is named, and its environment comes with it.
    let other = test(2, &["python3", "tests/run.py", "c", "undo"], Some("c-tests-sanitized"), Some(60)).unwrap();
    assert_eq!((other.of.as_deref(), other.step.env.clone(), other.step.limit), (Some("c-tests-sanitized"), vec![("B".to_string(), "/tmp/s".to_string())], Duration::from_secs(60)));
    // One that is held runs, being named.
    let held = test(3, &["python3", "tests/run.py", "tui"], None, None).unwrap();
    assert_eq!((held.of.as_deref(), held.step.kept.is_none()), (Some("all"), true));
    // Another part of what a step runs is that step, whatever it runs last.
    assert_eq!(test(4, &["ctest", "--test-dir", "/tmp/b", "-R", "undo"], None, None).unwrap().of.as_deref(), Some("unit"));
    assert_eq!(test(5, &["python3", "-B", "tests/lint.py", "one.c"], None, None).unwrap().of.as_deref(), Some("lint"));
    // A program a step runs something else of, a flag beside it or none, is
    // not: Nothing would build a side ahead of it, so what it takes is asked.
    let names = "configure, build, c-tests, c-tests-sanitized, all, lint, unit";
    for (command, said) in [(&["sh", "-c", "a b"][..], "sh -c 'a b'"), (&["python3", "-B", "tests/new.py"], "python3 -B tests/new.py"), (&["ctest", "--test-dir"], "ctest --test-dir")] {
        let want = format!("{said} opens as no step of muemacs's suite does, so nothing would build either side ahead of it: --as STEP names the one it runs as ({names}), and --as none a test that takes none");
        assert_eq!(test(6, command, None, None).unwrap_err(), want);
    }
    // One that takes none has nothing ahead of it, as has any of a project
    // with no steps.
    let own = test(7, &["sh", "-c", "a b"], Some("none"), None).unwrap();
    assert_eq!((own.of.clone(), own.step.limit, own.step.after.len(), own.typed()), (None, LIMIT, 0, "sh -c 'a b'".into()));
    assert_eq!(Test::of(&Project::default(), 1, &words(&["sh", "-c", "a b"]), None, None).unwrap().of, None);
    assert_eq!(test(8, &["true"], Some("nosuch"), None).unwrap_err(), format!("--as nosuch: muemacs has no step of that name: {names}"));
    assert_eq!(Test::of(&Project { name: "x".into(), ..Project::default() }, 1, &words(&["true"]), Some("a"), None).unwrap_err(), "--as a: x has no step of that name: it has none");
}

/// The folder's side whole and then the old tree's, each test after what its
/// step is after there, and nothing of the suite beside.
#[test]
fn both_sides_are_one_run_the_folders_first() {
    let p = project();
    let tests = [test(1, &["python3", "tests/run.py", "c", "undo"], None, None).unwrap(), test(2, &["true"], Some("none"), None).unwrap()];
    let (suite, picked) = against::joined(&p, &tests).unwrap();
    let names: Vec<String> = picked.steps.iter().map(|at| suite.name(*at)).collect();
    assert_eq!(names, ["new:configure", "new:build", "new:test 1", "new:test 2", "old:configure", "old:build", "old:test 1", "old:test 2"]);
    let after = |name: &str| suite.after(at(&suite, name)).iter().map(|at| suite.name(*at)).collect::<Vec<_>>();
    assert_eq!(after("old:build"), ["old:configure", "new:build"], "the old tree is not run where the folder does not build");
    assert_eq!(after("old:test 1"), ["old:build"], "whatever the folder's own test said");
    assert_eq!(suite.outside(at(&suite, "new:configure")), ["montauk:unit"]);
    assert!(picked.steps.iter().all(|at| suite.step(*at).hold == Hold::Hold), "a test takes the box whatever its step does");
    assert_eq!(suite.project(at(&suite, "old:build")).env, p.env);
}

fn at(suite: &Suite, name: &str) -> usize {
    (0..suite.len()).find(|at| suite.name(*at) == name).unwrap_or_else(|| panic!("no {name}"))
}

/// The step named `name` as it came out: `code` where it ran to an end.
fn out(suite: &Suite, name: &str, verdict: Verdict, note: &str, code: Option<i32>) -> Outcome {
    Outcome {
        took: code.map(|_| Duration::from_millis(1500)),
        ended: code.map(|code| Ended { code: Some(code), signal: None, sent: None }),
        log: code.map(|_| format!("/tmp/prism/suite/s/{}.log", name.replace([':', ' '], "-")).into()),
        ..Outcome::unrun(at(suite, name), verdict, note)
    }
}

#[test]
fn a_tests_two_ends_read_as_one_of_four_where_both_gave_an_answer() {
    let (suite, _) = against::joined(&project(), &[test(1, &["true"], Some("none"), None).unwrap()]).unwrap();
    let of = |verdict: Verdict, code: Option<i32>| out(&suite, "new:test 1", verdict, "", code);
    let (pass, warn, fail) = (of(Verdict::Pass, Some(0)), of(Verdict::Warn, Some(3)), of(Verdict::Fail, Some(1)));
    // One that timed out failed, and one that skipped itself, was never
    // started or that PRISM stopped gave no answer.
    let (late, skipped, lost) = (of(Verdict::Error, Some(137)), of(Verdict::Skip, Some(77)), of(Verdict::Error, None));
    let (own, by_prism) = (test(1, &["true"], Some("none"), None).unwrap(), test(1, &["/usr/local/bin/prism", "vm", "run", "g.toml", "true"], Some("none"), None).unwrap());
    let (whole, lacking) = (Lacks::new(), Lacks::from([(at(&suite, "new:test 1"), vec!["build".to_string()])]));
    let is = |old: &Outcome, new: &Outcome| Reading::of(&own, old, new, &whole).said();
    for failed in [&fail, &late] {
        assert_eq!([is(failed, &pass), is(failed, &warn), is(failed, &fail), is(&pass, failed), is(&skipped, failed)], ["failed on old and passed on new", "failed on old and passed on new", "failed on both", "failed on new", "failed on new"]);
    }
    assert_eq!([is(&pass, &pass), is(&skipped, &pass), is(&lost, &warn)], ["passed on both", "no answer on old", "no answer on old"]);
    assert_eq!([is(&fail, &skipped), is(&pass, &lost), is(&lost, &lost)], ["no answer on new"; 3]);
    // A command of PRISM's ends in 2 where nothing it was asked ran, such as
    // one in a guest that never came up, and any other may fail so.
    let two = of(Verdict::Fail, Some(2));
    assert_eq!((is(&two, &pass), Reading::of(&by_prism, &two, &pass, &whole).said()), ("failed on old and passed on new", "no answer on old"));
    assert_eq!((Reading::of(&by_prism, &fail, &pass, &whole).said(), Reading::of(&by_prism, &pass, &two, &whole).said()), ("failed on old and passed on new", "no answer on new"));
    // One that failed for want of what its side was not given answers
    // nothing, and one that passed without it does.
    assert_eq!((Reading::of(&own, &fail, &pass, &lacking).said(), Reading::of(&own, &pass, &pass, &lacking).said()), ("no answer on old", "passed on both"));
    let held = |old: &Outcome, new: &Outcome| Reading::of(&own, old, new, &whole).holds();
    assert!(held(&fail, &pass) && held(&pass, &pass) && held(&lost, &pass));
    assert!(!held(&fail, &fail) && !held(&pass, &fail) && !held(&fail, &lost));
}

#[test]
fn a_report_reads_each_test_ahead_of_the_steps() {
    let tests = [test(1, &["python3", "tests/run.py", "c", "undo"], None, None).unwrap(), test(2, &["sh", "-c", "a b"], Some("none"), None).unwrap()];
    let (suite, picked) = against::joined(&project(), &tests).unwrap();
    let text = |outcomes: &[Outcome]| {
        let run = Run { version: "0.3.0", made: "2027-01-01 22:00:00", suite: &suite, picked: &picked, outcomes, took: Duration::from_secs(9), waited: Duration::ZERO, facts: &[("LEFT BEHIND", "none".into())] };
        against::run_text(&run, &tests, &Lacks::new(), &[("PROJECT", "muemacs".into()), ("OLD TREE", "ab12".into())])
    };
    let built = |side: &str| [out(&suite, &format!("{side}:configure"), Verdict::Pass, "", Some(0)), out(&suite, &format!("{side}:build"), Verdict::Pass, "", Some(0))];
    let new = [&built(NEW)[..], &[out(&suite, "new:test 1", Verdict::Pass, "", Some(0)), out(&suite, "new:test 2", Verdict::Pass, "", Some(0))]].concat();
    let old = [&built(OLD)[..], &[out(&suite, "old:test 1", Verdict::Fail, "exited 1", Some(1)), out(&suite, "old:test 2", Verdict::Pass, "", Some(0))]].concat();
    let whole = text(&[new.clone(), old].concat());
    assert_eq!(
        whole,
        "PRISM OLD AGAINST NEW\n\
         PRISM:       0.3.0\n\
         MADE:        2027-01-01 22:00:00\n\
         PROJECT:     muemacs\n\
         OLD TREE:    ab12\n\
         SECONDS:     9.0\n\
         LEFT BEHIND: none\n\
         \n\
         FAILED ON OLD AND PASSED ON NEW\n\
         test 1: python3 tests/run.py c undo\n\
         old:test 1 exited 1: /tmp/prism/suite/s/old-test-1.log\n\
         \n\
         PASSED ON BOTH\n\
         test 2: sh -c 'a b'\n\
         \n\
         STEP                            VERDICT    SECONDS\n\
         new:configure                      PASS        1.5\n\
         new:build                          PASS        1.5\n\
         new:test 1                         PASS        1.5\n\
         new:test 2                         PASS        1.5\n\
         old:configure                      PASS        1.5\n\
         old:build                          PASS        1.5\n\
         old:test 1                         FAIL        1.5\n\
         old:test 2                         PASS        1.5\n"
    );

    // A build that failed is named, and a run stopped on its way says what
    // it did not come to: The test that has one end is read as nothing yet.
    let old = [out(&suite, "old:configure", Verdict::Fail, "exited 2", Some(2)), out(&suite, "old:build", Verdict::Skip, "it is after old:configure, which failed", None), out(&suite, "old:test 1", Verdict::Skip, "it is after old:configure, which failed", None)];
    let cut = text(&[&new[..], &old].concat());
    assert!(cut.contains("STOPPED:     before old:test 2\n\nNO ANSWER ON OLD\ntest 1: python3 tests/run.py c undo\nold:test 1 it is after old:configure, which failed\n\nFAILED\nold:configure exited 2: /tmp/prism/suite/s/old-configure.log\n\nSTEP"), "{cut}");
    assert!(!cut.contains("test 2: sh"), "{cut}");
}
