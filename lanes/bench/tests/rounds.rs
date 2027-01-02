mod common;

use std::fs;
use std::path::Path;

use common::{bench, fixture, one_cell};
use prism_bench::ArmResult;
use prism_bench::rounds::{MANIFEST, Manifest, Round};

fn arms() -> Vec<String> {
    ["scx_x (a)", "scx_x (b)"].map(String::from).to_vec()
}

/// The field as it ran: Each arm under the scheduler the kernel named.
fn ran() -> [ArmResult; 2] {
    ["a", "b"].map(|mode| ArmResult { scheduler: "scx_x".into(), mode: Some(mode.into()), ..ArmResult::default() })
}

fn round(round: usize, order: [&str; 2], prom: &str) -> Round {
    Round { round, order: order.map(String::from).to_vec(), prom: prom.into() }
}

#[test]
fn a_pass_stopped_in_its_third_round_leaves_a_manifest_of_two() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nseconds = 1\n"));
    let dir = fixture("rounds");
    let mut m = Manifest::of(&b, arms(), "capture_completeness");
    assert_eq!((m.bench.as_str(), m.rounds.len(), &m.completeness, m.captured.len()), ("t", 0, &None, 0), "a bench with no draw of its own reads no capture");
    assert_eq!(m.kept, ["prism_t_counted", "prism_t_served", "prism_t_map", "prism_t_took_s", "prism_t_recorded_took_s"]);
    for (k, order) in [(0, [0, 1]), (1, [1, 0])] {
        m.took(k, &order, &ran(), &dir.join(format!("{}.prom", k + 1)));
        fs::write(dir.join(MANIFEST), m.text()).unwrap();
    }
    let read = Manifest::read(&dir).unwrap();
    assert_eq!(read, m);
    let prom = |k: usize| dir.join(format!("{k}.prom")).to_string_lossy().into_owned();
    assert_eq!(read.rounds, [round(1, ["scx_x (a)", "scx_x (b)"], &prom(1)), round(2, ["scx_x (b)", "scx_x (a)"], &prom(2))], "each round in the order its arms ran");
}

#[test]
fn a_round_a_second_width_takes_again_stands_once_and_in_its_place() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nseconds = 1\n"));
    let mut m = Manifest::of(&b, arms(), "capture_completeness");
    for (k, order, prom) in [(0, [0, 1], "one"), (1, [1, 0], "two"), (2, [0, 1], "three"), (1, [1, 0], "two again"), (0, [0, 1], "one again")] {
        m.took(k, &order, &ran(), Path::new(prom));
    }
    assert_eq!(m.rounds, [round(1, ["scx_x (a)", "scx_x (b)"], "one again"), round(2, ["scx_x (b)", "scx_x (a)"], "two again"), round(3, ["scx_x (a)", "scx_x (b)"], "three")]);
}

#[test]
fn a_round_names_each_arm_as_its_rows_do_and_not_as_its_file_is_called() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nseconds = 1\n"));
    // The command line's names: Each arm by the file it is started from.
    let named = ["scx_x-old (a)", "scx_x-new (b)", "scx_y-file (c)"].map(String::from).to_vec();
    let mut m = Manifest::of(&b, named, "capture_completeness");
    let [a, b] = ran();
    let down = ArmResult { scheduler: "scx_y-file".into(), mode: Some("c".into()), not_up: Some("exited 1".into()), ..ArmResult::default() };
    m.took(0, &[1, 0, 2], &[a, b, down], Path::new("one"));
    assert_eq!(m.arms, ["scx_x (a)", "scx_x (b)", "scx_y-file (c)"], "an arm that never loaded keeps the one name it has");
    assert_eq!(m.rounds, [Round { round: 1, order: ["scx_x (b)", "scx_x (a)", "scx_y-file (c)"].map(String::from).to_vec(), prom: "one".into() }]);
    // A width where an arm is out of the run leaves it the name it ran under.
    let out = ran().map(|arm| ArmResult { scheduler: "scx_x-old".into(), not_up_at: Some(2), ..arm });
    m.took(1, &[0, 1], &out, Path::new("two"));
    assert_eq!(m.arms[..2], ["scx_x (a)", "scx_x (b)"]);
}

#[test]
fn a_folder_with_no_manifest_and_a_file_that_is_none_are_each_refused_by_name() {
    let dir = fixture("rounds-refused");
    let at = dir.join(MANIFEST);
    assert_eq!(Manifest::read(&dir).unwrap_err(), format!("{}: No such file or directory (os error 2)", at.display()));
    fs::write(&at, "{\"bench\":\"t\"}").unwrap();
    assert!(Manifest::read(&dir).unwrap_err().starts_with(&format!("{} is no manifest of a pass in rounds: missing field `arms`", at.display())));
}
