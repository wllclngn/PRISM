mod common;

use common::{parsed, suite, words};
use prism_suite::graph::{self, Picked, Suite};

fn names(suite: &Suite, steps: &[usize]) -> Vec<String> {
    steps.iter().map(|at| suite.name(*at)).collect()
}

/// Every step of `suite` in the order it runs.
fn order(suite: &Suite) -> Vec<String> {
    names(suite, &suite.pick(&[], &[], &[]).unwrap().steps)
}

#[test]
fn a_step_runs_after_what_it_is_after_and_ties_go_by_the_folders_and_then_the_file() {
    let (whole, faults) = suite(&[
        ("one", &[("late", &["build"]), ("build", &[]), ("free", &[]), ("last", &["late", "two:build"])]),
        ("two", &[("test", &["build"]), ("build", &[])]),
    ]);
    assert_eq!(faults, Vec::<String>::new());
    assert_eq!(order(&whole), ["one:build", "one:late", "one:free", "two:build", "one:last", "two:test"]);
    let (turned, _) = suite(&[("two", &[("test", &["build"]), ("build", &[])]), ("one", &[("late", &["build"]), ("build", &[]), ("free", &[]), ("last", &["late", "two:build"])])]);
    assert_eq!(order(&turned), ["two:build", "two:test", "one:build", "one:late", "one:free", "one:last"], "the folders' order is the tie");
    assert!(Suite::default().is_empty() && !whole.is_empty() && whole.len() == 6);
}

#[test]
fn a_lean_on_a_project_that_is_not_in_the_run_is_taken_as_it_stands() {
    let (alone, faults) = suite(&[("vector", &[("suite", &["serpent:guest", "build"]), ("build", &[])])]);
    assert_eq!(faults, Vec::<String>::new());
    assert_eq!(order(&alone), ["vector:build", "vector:suite"]);
    assert_eq!((alone.outside(0), alone.outside(1)), (&words(&["serpent:guest"])[..], &[][..]));
    let (both, faults) = suite(&[("vector", &[("suite", &["serpent:guest"])]), ("serpent", &[("guest", &[])])]);
    assert_eq!(faults, Vec::<String>::new());
    assert_eq!((order(&both), both.outside(0).len()), (words(&["serpent:guest", "vector:suite"]), 0));
}

#[test]
fn a_step_after_one_that_is_not_there_is_a_fault_unless_its_file_could_not_be_read() {
    let (_, faults) = suite(&[("one", &[("a", &["gone", "one:a", "two:gone", "one:b"]), ("b", &[])]), ("two", &[("c", &[])])]);
    assert_eq!(
        faults,
        [
            "one:a is after one:gone, and one has no step of that name",
            "one:a is after itself",
            "one:a is after two:gone, and two has no step of that name",
        ]
    );
    // What a file that is no TOML holds is not known, and that is its fault.
    let read = [parsed("one", "project = \"one\"\n[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1s\"\nafter = [\"two:build\"]"), parsed("two", "project = ")];
    let (_, faults) = graph::joined(&read);
    assert_eq!(faults, Vec::<String>::new());
    // A step its file gives no name is told by its place there.
    let read = [parsed("one", "project = \"one\"\n[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1s\"\n[[step]]\nrun = [\"true\"]\nlimit = \"1s\"\nafter = [\"gone\"]")];
    assert_eq!(graph::joined(&read).1, ["one:step 2 is after one:gone, and one has no step of that name"]);
}

#[test]
fn a_loop_through_any_number_of_steps_names_each_of_them() {
    let (looped, faults) = suite(&[
        ("one", &[("a", &["b"]), ("b", &["two:c"]), ("free", &[]), ("on", &["a"])]),
        ("two", &[("c", &["one:a"]), ("d", &["e"]), ("e", &["d"])]),
    ]);
    assert_eq!(
        faults,
        [
            "no step of a loop can go first: one:a is after one:b is after two:c is after one:a",
            "no step of a loop can go first: two:d is after two:e is after two:d",
        ]
    );
    assert_eq!(order(&looped), ["one:free"], "nothing that waits on a loop is ready");
}

#[test]
fn a_sort_gives_every_node_that_can_go_and_each_loop_once() {
    let none = Vec::<Vec<usize>>::new();
    assert_eq!(graph::sorted(&[]), (vec![], none.clone()));
    assert_eq!(graph::sorted(&[vec![2], vec![0], vec![]]), (vec![2, 0, 1], none.clone()));
    assert_eq!(graph::sorted(&[vec![1, 2], vec![2], vec![]]), (vec![2, 1, 0], none));
    assert_eq!(graph::sorted(&[vec![0], vec![]]), (vec![1], vec![vec![0]]), "one that waits on itself");
    // 3 waits on the loop and is no part of it, wherever the walk starts.
    assert_eq!(graph::sorted(&[vec![3], vec![2], vec![1], vec![1]]), (vec![], vec![vec![1, 2]]));
    let long: Vec<Vec<usize>> = (0..5000).map(|at| vec![(at + 1) % 5000]).collect();
    let (order, loops) = graph::sorted(&long);
    assert_eq!((order.len(), loops.len(), loops[0].len()), (0, 1, 5000));
}

#[test]
fn two_projects_of_one_name_are_refused_with_both_folders() {
    let step = "[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1s\"";
    let read = [parsed("here", &format!("project = \"x\"\n{step}")), parsed("there", &format!("project = \"x\"\n{step}"))];
    assert_eq!(graph::joined(&read).1, ["two projects are named x: /work/here and /work/there"]);
}

/// demiurge's image and cargo, its card held and its session after it, and
/// a bench of panda's.
fn mixed() -> Suite {
    let read = [
        parsed(
            "demiurge",
            r#"
project = "demiurge"
[[step]]
name = "image"
run = ["true"]
limit = "1s"
[[step]]
name = "cargo"
run = ["true"]
limit = "1s"
after = ["image"]
[[step]]
name = "card"
run = ["true"]
limit = "1s"
after = ["image"]
held = "it ends the session"
[[step]]
name = "after-card"
run = ["true"]
limit = "1s"
after = ["card"]
"#,
        ),
        parsed(
            "panda",
            r#"
project = "panda"
[[step]]
name = "cargo"
run = ["true"]
limit = "1s"
[[step]]
name = "media"
run = ["true"]
limit = "1s"
after = ["cargo"]
bench = "it loads the box"
"#,
        ),
    ];
    let (suite, faults) = graph::joined(&read);
    assert_eq!(faults, Vec::<String>::new());
    suite
}

#[test]
fn a_step_picked_brings_what_it_is_after_and_a_name_alone_releases_a_bench() {
    let suite = mixed();
    let pick = |only: &[&str], with: &[&str]| suite.pick(&words(only), &words(with), &[]);
    let took = |p: Result<Picked, String>| p.map(|p| (names(&suite, &p.steps), p.released.iter().map(|at| suite.name(*at)).collect::<Vec<_>>()));
    let all = words(&["demiurge:image", "demiurge:cargo", "demiurge:card", "demiurge:after-card", "panda:cargo", "panda:media"]);
    assert_eq!(took(pick(&[], &[])), Ok((all.clone(), vec![])));
    assert_eq!(took(pick(&["demiurge:cargo"], &[])), Ok((words(&["demiurge:image", "demiurge:cargo"]), vec![])));
    assert_eq!(took(pick(&["media"], &[])), Ok((words(&["panda:cargo", "panda:media"]), words(&["panda:media"]))));
    assert_eq!(took(pick(&["panda"], &[])), Ok((words(&["panda:cargo", "panda:media"]), vec![])), "a project's name releases none of its own");
    assert_eq!(took(pick(&["panda"], &["media"])), Ok((words(&["panda:cargo", "panda:media"]), words(&["panda:media"]))));
    assert_eq!(took(pick(&[], &["panda:media", "card"])), Ok((all, words(&["demiurge:card", "panda:media"]))));
    assert_eq!(took(pick(&["after-card", "card"], &[])), Ok((words(&["demiurge:image", "demiurge:card", "demiurge:after-card"]), words(&["demiurge:card"]))));
}

/// What passed in a run before does not run again, nor does what it alone was
/// after, and a held step so named holds up nothing.
#[test]
fn a_step_said_to_have_passed_is_left_out_and_what_is_after_it_goes() {
    let suite = mixed();
    let took = |only: &[&str], passed: &[&str]| suite.pick(&words(only), &[], &words(passed)).map(|p| names(&suite, &p.steps));
    assert_eq!(took(&["after-card"], &["card"]), Ok(words(&["demiurge:after-card"])), "without the image, which card alone brought");
    assert_eq!(took(&["after-card", "demiurge:cargo"], &["card"]), Ok(words(&["demiurge:image", "demiurge:cargo", "demiurge:after-card"])));
    assert_eq!(took(&["media"], &["panda:cargo"]), Ok(words(&["panda:media"])));
    assert_eq!(took(&["demiurge"], &["image"]), Ok(words(&["demiurge:cargo", "demiurge:card", "demiurge:after-card"])));
    assert_eq!(took(&[], &["demiurge"]), Ok(words(&["panda:cargo", "panda:media"])), "a project's name is every step of its own");
    assert_eq!(took(&["card"], &["card"]).unwrap_err(), "card is named to run and as passed: Name it once");
    assert_eq!(took(&[], &["gone"]).unwrap_err(), "no step or project gone is in this run: prism suite list names each");
    assert_eq!(took(&["after-card"], &["image"]).unwrap_err(), "demiurge:after-card is after demiurge:card, which is held until it is named (it ends the session): Name it too");
}

/// A run that has the box keeps it over a step that needs none where a later
/// step of the project holds it again: Let go, the project would stand in
/// the line anew for a step of a moment.
#[test]
fn the_box_is_kept_over_a_step_that_needs_none_where_its_project_holds_it_again() {
    // Each step's box, a held one's after a !.
    let read = |name: &str, steps: &[&str]| {
        let steps: String = steps
            .iter()
            .enumerate()
            .map(|(n, word)| {
                let (kept, hold) = word.strip_prefix('!').map_or(("", *word), |hold| ("held = \"by hand\"\n", hold));
                let hold = if hold == "none" { String::new() } else { format!("box = \"{hold}\"\n") };
                format!("[[step]]\nname = \"{name}{n}\"\nrun = [\"true\"]\nlimit = \"1s\"\n{hold}{kept}")
            })
            .collect();
        parsed(name, &format!("project = \"{name}\"\n{steps}"))
    };
    let kept = |projects: &[(&str, &[&str])], with: &[&str]| -> Vec<bool> {
        let (suite, faults) = graph::joined(&projects.iter().map(|(name, steps)| read(name, steps)).collect::<Vec<_>>());
        assert_eq!(faults, Vec::<String>::new());
        let picked = suite.pick(&[], &words(with), &[]).unwrap();
        (0..picked.steps.len()).map(|nth| suite.keeps_over(&picked, nth)).collect()
    };
    assert_eq!(kept(&[("a", &["none", "hold", "none", "none", "hold", "none"])], &[]), [true, true, true, true, false, false]);
    assert_eq!(kept(&[("a", &["hold", "none", "wait", "hold"])], &[]), [false, false, true, false], "one that takes the box itself finds it free");
    assert_eq!(kept(&[("a", &["hold", "none"]), ("b", &["hold"])], &[]), [false, false, false], "another project's hold is its own");
    assert_eq!(kept(&[("a", &["hold", "none", "!hold"])], &[]), [false, false, false], "a held step does not run");
    assert_eq!(kept(&[("a", &["hold", "none", "!hold"])], &["a2"]), [true, true, false], "and one that is named does");
}

#[test]
fn a_pick_that_cannot_be_read_one_way_or_cannot_run_is_refused() {
    let suite = mixed();
    let refused = |only: &[&str], with: &[&str]| suite.pick(&words(only), &words(with), &[]).unwrap_err();
    assert_eq!(refused(&["cargo"], &[]), "cargo is demiurge:cargo and panda:cargo: Name the step you mean as PROJECT:STEP");
    assert_eq!(refused(&["gone"], &[]), "no step or project gone is in this run: prism suite list names each");
    assert_eq!(refused(&["panda:gone"], &[]), "no step panda:gone is in this run: prism suite list names each");
    assert_eq!(refused(&["gone:media"], &[]), "no step gone:media is in this run: prism suite list names each");
    assert_eq!(refused(&[], &["panda"]), "--with takes a step's own name, and panda is a project's");
    assert_eq!(refused(&["after-card"], &[]), "demiurge:after-card is after demiurge:card, which is held until it is named (it ends the session): Name it too");
    assert_eq!(refused(&[], &["after-card"]), refused(&["after-card"], &[]));
    let (named_twice, _) = common::suite(&[("x", &[("x", &[])])]);
    assert_eq!(named_twice.pick(&words(&["x"]), &[], &[]).unwrap_err(), "x is x:x and the project x: Name the step you mean as PROJECT:STEP");
}
