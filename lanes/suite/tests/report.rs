mod common;

use std::time::Duration;

use common::{parsed, suite, words};
use prism_core::child::Ended;
use prism_suite::graph::{self, Suite};
use prism_suite::report::{Outcome, Run, held, run_text, stopped};
use prism_suite::run::Verdict;

/// The step named `name` as it came out.
fn out(suite: &Suite, name: &str, verdict: Verdict, note: &str, took: Option<f64>) -> Outcome {
    let step = (0..suite.len()).find(|at| suite.name(*at) == name).unwrap();
    Outcome {
        took: took.map(Duration::from_secs_f64),
        ended: took.map(|_| Ended { code: Some(0), signal: None, sent: None }),
        log: took.map(|_| format!("/tmp/prism/suite/s/{}.log", name.replace(':', "-")).into()),
        ..Outcome::unrun(step, verdict, note)
    }
}

/// What stops the step named `name` after `before`: Its note and its cause.
fn stop(suite: &Suite, name: &str, before: &[Outcome]) -> Option<(String, String)> {
    let at = (0..suite.len()).find(|at| suite.name(*at) == name).unwrap();
    stopped(suite, at, before).map(|o| {
        assert_eq!((o.step, o.verdict, o.took), (at, Verdict::Skip, None));
        (o.note, suite.name(o.cause.unwrap()))
    })
}

#[test]
fn a_step_is_stopped_by_the_lowest_step_under_it_that_did_not_pass() {
    let (s, _) = suite(&[("x", &[("a", &[]), ("b", &["a"]), ("c", &["b"]), ("d", &["b", "e"]), ("e", &[])])]);
    let is = |note: &str, cause: &str| Some((note.to_string(), cause.to_string()));
    let passed = [out(&s, "x:a", Verdict::Pass, "", Some(1.0)), out(&s, "x:b", Verdict::Warn, "exited 3", Some(1.0))];
    assert_eq!(stop(&s, "x:b", &passed[..1]), None);
    assert_eq!(stop(&s, "x:c", &passed), None, "a step that warned has passed");
    for (verdict, how) in [(Verdict::Fail, "failed"), (Verdict::Error, "never got to answer"), (Verdict::Skip, "did not run"), (Verdict::Held, "runs only where it is named")] {
        let a = [out(&s, "x:a", verdict, "", None)];
        assert_eq!(stop(&s, "x:b", &a), is(&format!("it is after x:a, which {how}"), "x:a"));
        // One cause stays one, whatever stands between.
        let b = stopped(&s, 1, &a).unwrap();
        assert_eq!(stop(&s, "x:c", &[a[0].clone(), b]), is(&format!("it is after x:a, which {how}"), "x:a"));
    }
    // A failure is named ahead of a step that was only skipped before it.
    let before = [out(&s, "x:b", Verdict::Skip, "gone", None), out(&s, "x:e", Verdict::Fail, "exited 1", Some(1.0))];
    assert_eq!(stop(&s, "x:d", &before), is("it is after x:e, which failed", "x:e"));
}

#[test]
fn a_run_holds_where_a_step_ran_and_none_failed() {
    let (s, _) = suite(&[("x", &[("a", &[]), ("b", &[])])]);
    let of = |a: Verdict, b: Verdict| held(&[out(&s, "x:a", a, "", None), out(&s, "x:b", b, "", None)]);
    assert!(of(Verdict::Pass, Verdict::Skip) && of(Verdict::Warn, Verdict::Held));
    assert!(!of(Verdict::Pass, Verdict::Fail) && !of(Verdict::Pass, Verdict::Error));
    assert!(!of(Verdict::Skip, Verdict::Held), "a run no step of which ran holds nothing");
    assert!(!held(&[]));
}

/// The projects a report is read over.
fn over() -> Suite {
    let step = |name: &str, more: &str| format!("[[step]]\nname = \"{name}\"\nrun = [\"true\"]\nlimit = \"1m\"\n{more}\n");
    let one = ["project = \"demiurge\"\n".to_string(), step("image", ""), step("cargo", "after = [\"image\"]"), step("gk", "after = [\"image\"]"), step("card", "held = \"it ends the session\""), step("docs", "")].concat();
    let two = ["project = \"vector\"\n".to_string(), step("suite", "after = [\"serpent:guest\"]"), step("tui", "")].concat();
    let (suite, faults) = graph::joined(&[parsed("demiurge", &one), parsed("vector", &two)]);
    assert_eq!(faults, Vec::<String>::new());
    suite
}

fn report(suite: &Suite, only: &[&str], outcomes: &[Outcome]) -> String {
    waited(suite, only, outcomes, Duration::from_millis(400))
}

fn waited(suite: &Suite, only: &[&str], outcomes: &[Outcome], waited: Duration) -> String {
    let picked = suite.pick(&words(only), &[], &[]).unwrap();
    run_text(&Run { version: "0.1.0", made: "2026-12-23 16:20:11", suite, picked: &picked, outcomes, took: Duration::from_millis(95_260), waited, beside: None, left: None })
}

#[test]
fn a_report_opens_with_the_lowest_failure_and_what_did_not_run_for_it() {
    let s = over();
    let behind = |name: &str| Outcome { cause: Some(0), ..out(&s, name, Verdict::Skip, "it is after demiurge:image, which failed", None) };
    let outcomes = [
        out(&s, "demiurge:image", Verdict::Fail, "exited 1", Some(12.14)),
        behind("demiurge:cargo"),
        behind("demiurge:gk"),
        out(&s, "demiurge:card", Verdict::Held, "it ends the session", None),
        out(&s, "demiurge:docs", Verdict::Warn, "exited 3", Some(0.04)),
        out(&s, "vector:suite", Verdict::Pass, "", Some(83.0)),
        out(&s, "vector:tui", Verdict::Skip, "sh is not on PATH", None),
    ];
    assert_eq!(
        report(&s, &[], &outcomes),
        "PRISM SUITE
PRISM:       0.1.0
MADE:        2026-12-23 16:20:11
PROJECTS:    demiurge, vector
STEPS:       1 passed, 1 warned, 1 failed, 3 skipped, 1 held
SECONDS:     95.3

FAILED
demiurge:image exited 1: /tmp/prism/suite/s/demiurge-image.log
not run for it: demiurge:cargo and demiurge:gk

STEP                            VERDICT    SECONDS
demiurge:image                     FAIL       12.1
demiurge:cargo                     SKIP         --
demiurge:gk                        SKIP         --
demiurge:card                      HELD         --
demiurge:docs                      WARN        0.0
vector:suite                       PASS       83.0
vector:tui                         SKIP         --

WARNED
demiurge:docs: exited 3

SKIPPED
vector:tui: sh is not on PATH

HELD
demiurge:card: it ends the session

TAKEN AS IT STANDS
vector:suite is after serpent:guest, which no project of this run holds
"
    );
}

#[test]
fn a_report_over_a_run_that_was_stopped_says_what_it_never_came_to() {
    let s = over();
    let outcomes = [out(&s, "demiurge:image", Verdict::Pass, "", Some(1.0))];
    let said = report(&s, &["demiurge:cargo", "demiurge:gk"], &outcomes);
    assert!(said.contains("PROJECTS:    demiurge\nSTEPS:       1 passed\nSECONDS:     95.3\nSTOPPED:     before demiurge:cargo and demiurge:gk\n\nSTEP  "), "{said}");
    // What did not run for a step that was skipped is named, as that is.
    let skipped = [
        out(&s, "demiurge:image", Verdict::Skip, "sh is not on PATH", None),
        Outcome { cause: Some(0), ..out(&s, "demiurge:gk", Verdict::Skip, "it is after demiurge:image, which did not run", None) },
        out(&s, "vector:tui", Verdict::Fail, "exited 1", Some(1.0)),
    ];
    let said = report(&s, &["demiurge:gk", "tui"], &skipped);
    assert!(said.contains("SKIPPED\ndemiurge:image: sh is not on PATH\ndemiurge:gk: it is after demiurge:image, which did not run\n"), "{said}");
    // A wait for the box is no part of what the suite takes.
    let queued = waited(&s, &["docs"], &[out(&s, "demiurge:docs", Verdict::Pass, "", Some(95.0))], Duration::from_millis(798_120));
    assert!(queued.contains("SECONDS:     95.3\nWAITED:      798.1 for the box\n\nSTEP  "), "{queued}");
    let none = report(&s, &["docs"], &[]);
    assert!(none.contains("STEPS:       none ran\n") && none.contains("STOPPED:     before demiurge:docs\n"), "{none}");
}

/// A step that ran after one said to have passed names it: This run did not
/// see it pass.
#[test]
fn a_report_names_what_was_said_to_have_passed_under_what_ran_after_it() {
    let s = over();
    let picked = s.pick(&words(&["gk", "cargo"]), &[], &words(&["image"])).unwrap();
    let outcomes = [out(&s, "demiurge:cargo", Verdict::Pass, "", Some(1.0)), out(&s, "demiurge:gk", Verdict::Skip, "sh is not on PATH", None)];
    let took = Duration::from_millis(1_000);
    let said = run_text(&Run { version: "0.1.0", made: "2026-12-23 16:20:11", suite: &s, picked: &picked, outcomes: &outcomes, took, waited: Duration::ZERO, beside: None, left: None });
    assert!(said.ends_with("\n\nTAKEN AS IT STANDS\ndemiurge:cargo is after demiurge:image, said to have passed in a run before\n"), "{said}");
}

/// What else took the CPUs beside the steps stands in the report's head as
/// the run says it, after how long the run took and waited, and a run that
/// read none holds no line of it.
#[test]
fn a_report_holds_what_else_took_the_cpus_beside_its_steps() {
    let s = over();
    let picked = s.pick(&words(&["docs"]), &[], &[]).unwrap();
    let outcomes = [out(&s, "demiurge:docs", Verdict::Pass, "", Some(1.0))];
    let report = |waited: u64, beside: Option<&str>| {
        run_text(&Run { version: "0.1.0", made: "2026-12-23 16:20:11", suite: &s, picked: &picked, outcomes: &outcomes, took: Duration::from_secs(1), waited: Duration::from_secs(waited), beside, left: None })
    };
    let said = report(0, Some("1012.4% of one CPU (sh 392%, chromium 12%)"));
    assert!(said.contains("\nSECONDS:     1.0\nOTHER WORK:  1012.4% of one CPU (sh 392%, chromium 12%)\n\nSTEP "), "{said}");
    let said = report(2, Some("0.4% of one CPU"));
    assert!(said.contains("\nWAITED:      2.0 for the box\nOTHER WORK:  0.4% of one CPU\n\nSTEP "), "{said}");
    assert!(!report(0, None).contains("OTHER WORK"), "{}", report(0, None));
}

/// What the steps left behind stands in the report's head as the run says
/// it, after what else took the CPUs, and a run that read none holds no
/// line of it.
#[test]
fn a_report_holds_what_its_steps_left_behind() {
    let s = over();
    let picked = s.pick(&words(&["docs"]), &[], &[]).unwrap();
    let outcomes = [out(&s, "demiurge:docs", Verdict::Pass, "", Some(1.0))];
    let report = |beside: Option<&str>, left: Option<&str>| {
        run_text(&Run { version: "0.1.0", made: "2026-12-23 16:20:11", suite: &s, picked: &picked, outcomes: &outcomes, took: Duration::from_secs(1), waited: Duration::ZERO, beside, left })
    };
    let said = report(Some("0.4% of one CPU"), Some("none"));
    assert!(said.contains("\nOTHER WORK:  0.4% of one CPU\nLEFT BEHIND: none\n\nSTEP "), "{said}");
    let said = report(None, Some("spins (pid 4242), running under systemd for 12.5s"));
    assert!(said.contains("\nSECONDS:     1.0\nLEFT BEHIND: spins (pid 4242), running under systemd for 12.5s\n\nSTEP "), "{said}");
    assert!(!report(None, None).contains("LEFT BEHIND"), "{}", report(None, None));
}
