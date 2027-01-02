mod common;

use std::collections::BTreeMap;

use prism_bench::{
    ArmResult, BUILD, Bench, Build, CellResult, Counted, Described, Draw, Held, Hist, Info, Iteration, Load, Mapped, Meta, Offender, Outside, PairCount, Served,
    Tree, Turn, Value, Verdict, busiest, captured, info_label, kept_families, labels_on, most_disturbed, paired_table, pool_counted, prom, risen, still, text,
};

use common::{bench, one_cell};

fn the_bench() -> Bench {
    bench(&one_cell(
        "hist_edges = [1, 10]",
        r#"[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell.reading]]
name = "p99_us"
label = "P99"
of = "s"
stat = "quantile"
q = 0.99
unit = "us"
help = "p99 (us)"
[[cell.reading]]
name = "n"
label = "SAMPLES"
of = "s"
stat = "count"
[[cell.reading]]
name = "lat_us"
of = "s"
stat = "hist"
help = "latency (us)"
"#,
    ))
}

/// `arms` with what each cell's iterations come to together beside their
/// readings, as a run pools them once its iterations end.
fn pooled(arms: &[ArmResult]) -> Vec<ArmResult> {
    let mut arms = arms.to_vec();
    for cell in arms.iter_mut().flat_map(|a| &mut a.cells) {
        cell.counted = pool_counted(&cell.iterations).unwrap();
        cell.disturbed = most_disturbed(&cell.iterations).unwrap();
    }
    arms
}

fn readings(p99: f64) -> Vec<(String, Value)> {
    let hist = Hist { edges: vec![1.0, 10.0], cumulative: vec![3, 9], count: 10, sum: 120.5 };
    vec![("p99_us".into(), Value::Num(p99)), ("n".into(), Value::Num(10.0)), ("lat_us".into(), Value::Hist(hist))]
}

fn arms() -> Vec<ArmResult> {
    let held = Iteration { readings: Some(readings(11.0)), ..Iteration::default() };
    let failed = Iteration { readings: None, failures: vec!["boom".into()], gone: true, ..Iteration::default() };
    vec![
        ArmResult {
            scheduler: "eevdf".into(),
            cores: 2,
            thermal: [Some(50.0), Some(55.5)],
            turns: vec![Turn { after: 0, thermal: [Some(50.0), Some(55.5)], ..Turn::default() }],
            cells: vec![CellResult { cell: "c".into(), iterations: vec![held], pooled: Some(readings(12.0)), ..CellResult::default() }],
            ..ArmResult::default()
        },
        ArmResult {
            scheduler: "scx_\"x\"".into(),
            mode: Some("bpf".into()),
            cores: 2,
            ejected: Some("crashed".into()),
            events: vec![("B".into(), 0), ("A".into(), 1)],
            turns: vec![Turn { after: 0, events: vec![("B".into(), 0), ("A".into(), 1)], ..Turn::default() }],
            cells: vec![CellResult { cell: "c".into(), iterations: vec![failed], ..CellResult::default() }],
            ..ArmResult::default()
        },
        ArmResult { scheduler: "scx_y".into(), cores: 2, not_up: Some("exited 1".into()), ..ArmResult::default() },
    ]
}

/// A stand-in for the check a run holds two captures to: Both known, and the
/// greater no more than twice the lesser.
fn within_twice(a: Option<f64>, b: Option<f64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.max(b) <= 2.0 * a.min(b))
}

fn meta<'a>(cells: &'a [&'a prism_bench::Cell]) -> Meta<'a> {
    Meta { version: "0.1.0", head: &[], kernel: "", iterations: 1, max_cpus: 2, cells, subset: false, vars: &[], notes: &[], info: &[], rows: &[], not_run: &[], like: &within_twice, like_within: 2.0 }
}

#[test]
fn the_report_is_a_table_a_cell_its_values_under_their_headers() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let report = text(&b, &meta(&cells), &arms());
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines[0], "PRISM T");
    assert_eq!(lines[1], "PRISM:       0.1.0", "{report}");
    assert!(lines.contains(&"[2 CORES]"), "{report}");
    assert!(lines.contains(&"scx_y: did not come up: exited 1"), "{report}");
    assert!(!report.contains("CELLS:"), "no subset, no cell line: {report}");

    let header = lines.iter().position(|l| l.starts_with("SCHEDULER") && l.contains("P99")).expect("cell header");
    assert_eq!(lines[header - 1], "C");
    let (head, ok, bad) = (lines[header], lines[header + 1], lines[header + 2]);
    assert!(ok.starts_with("eevdf ") && ok.contains(" OK "), "{ok}");
    assert!(bad.starts_with("scx_\"x\" (bpf) ") && bad.contains(" EJECTED "), "{bad}");
    assert_eq!(head.find("P99").unwrap() + 3, ok.find("12us").unwrap() + 4, "right-justified:\n{head}\n{ok}");
    assert_eq!(head.find("SAMPLES").unwrap() + 7, ok.find(" 10").unwrap() + 3, "right-justified:\n{head}\n{ok}");
    assert_eq!(head.find("STATUS").unwrap() + 6, 28 + 1 + 10, "a label column of 28, a value column of 10");
    assert!(bad.ends_with("--"), "a missing value is --: {bad}");
    assert!(!head.contains("LAT"), "a reading with no label stays out of the table: {head}");

    assert!(lines.iter().any(|l| l.starts_with("eevdf") && l.contains(" 50 ") && l.ends_with(" 56")), "thermal: {report}");
    let events = lines.iter().position(|l| *l == "SCHED_EXT EVENTS AT STOP").expect("the counters");
    assert_eq!(lines[events + 1], "scx_\"x\" (bpf): A=1 B=0", "a zero is a reading, the counters in name order, and an arm with none is no row");
    // A line of counters goes to its hundredth column and no further.
    let mut long = arms();
    let taken = "scx_\"x\" (bpf): A=1 ".len();
    long[1].events = vec![("A".into(), 1), ("B".repeat(100 - taken - 2), 0), ("C".into(), 2)];
    let said = text(&b, &meta(&cells), &long);
    let full = said.lines().find(|l| l.starts_with("scx_\"x\" (bpf): A=1 B")).unwrap_or_else(|| panic!("{said}"));
    assert_eq!((full.len(), full.ends_with("B=0")), (100, true), "{said}");
    assert!(said.lines().any(|l| l == format!("{:14} C=2", "")), "{said}");
    let mut quiet = arms();
    quiet[1].events.clear();
    assert!(!text(&b, &meta(&cells), &quiet).contains("SCHED_EXT EVENTS"), "no counters, no section");
    let failures = lines.iter().position(|l| *l == "FAILURES").expect("failures");
    assert_eq!(lines[failures + 1], "scx_\"x\" (bpf) at 2 cores: ejected: crashed");
    assert_eq!(lines[failures + 2], "scx_\"x\" (bpf) at 2 cores, c iteration 1: boom");
    assert_eq!(lines[failures + 3], "scx_y at 2 cores: did not come up: exited 1", "the run's exit names it");
}

#[test]
fn a_cell_whose_readings_did_not_pool_did_not_hold_and_the_report_says_why() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let read = Iteration { readings: Some(readings(11.0)), ..Iteration::default() };
    let unpooled = CellResult {
        cell: "c".into(),
        iterations: vec![read.clone(), read],
        unpooled: vec!["p99_us: sublimation quantile 0.99 --nearest: sublimation: cannot open 'gone.txt'".into()],
        ..CellResult::default()
    };
    assert!(unpooled.iterations.iter().all(Iteration::held) && !unpooled.held(), "every iteration read, and the cell did not hold");
    let arms = vec![ArmResult { scheduler: "eevdf".into(), cores: 2, cells: vec![unpooled], ..ArmResult::default() }];
    assert!(!arms[0].held(), "a cell that did not pool fails its arm");
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let row = lines.iter().find(|l| l.starts_with("eevdf ")).unwrap_or_else(|| panic!("{report}"));
    assert!(row.contains(" FAILED ") && row.ends_with("--"), "no reading stands for it: {row}");
    let failures = lines.iter().position(|l| *l == "FAILURES").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[failures + 1], "eevdf at 2 cores, c pooled: p99_us: sublimation quantile 0.99 --nearest: sublimation: cannot open 'gone.txt'");
}

#[test]
fn an_iteration_past_its_gate_shows_what_it_read_beside_failed_and_in_its_prom() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let past = Iteration {
        readings: Some(readings(70.0)),
        failures: vec!["p99_us: 70us is over its ceiling of 50us".into()],
        ..Iteration::default()
    };
    let arms = vec![ArmResult {
        scheduler: "eevdf".into(),
        cores: 2,
        cells: vec![CellResult { cell: "c".into(), iterations: vec![past], pooled: Some(readings(70.0)), ..CellResult::default() }],
        ..ArmResult::default()
    }];
    assert!(!arms[0].held(), "a reading past its gate fails its arm");
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let row = lines.iter().find(|l| l.starts_with("eevdf ")).unwrap_or_else(|| panic!("{report}"));
    assert!(row.contains(" FAILED ") && row.contains(" 70us ") && row.ends_with(" 10"), "what it read stands beside FAILED: {row}");
    let failures = lines.iter().position(|l| *l == "FAILURES").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[failures + 1], "eevdf at 2 cores, c iteration 1: p99_us: 70us is over its ceiling of 50us");
    let p = prom(&b, &meta(&cells), &arms, 0, 0);
    let has = |l: &str| assert!(p.lines().any(|line| line == l), "no {l:?} in:\n{p}");
    // The cell lost its gate and not its scheduler: held says the one and
    // survived the other.
    has("prism_t_held{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 0");
    has("prism_t_survived{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 1");
    has("# HELP prism_t_held whether the cell held in this iteration (1) or failed (0)");
    has("# HELP prism_t_survived whether the arm's scheduler lived through the cell in this iteration (1) or was gone by its end (0)");
    has("prism_t_p99_us{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 70");
    has("prism_t_n{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 10");
    has("prism_t_lat_us_count{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 10");
}

#[test]
fn a_cell_holds_when_each_iteration_did_or_it_was_skipped_and_no_result_is_no_pass() {
    let held = || Iteration { readings: Some(readings(11.0)), ..Iteration::default() };
    let failed = || Iteration { readings: None, failures: vec!["boom".into()], ..Iteration::default() };
    let cell = |iterations: Vec<Iteration>| CellResult { cell: "c".into(), iterations, ..CellResult::default() };
    assert!(cell(vec![held(), held(), held()]).held());
    assert!(!cell(vec![held(), failed(), held()]).held(), "one iteration failing fails the cell");
    assert!(!cell(Vec::new()).held(), "no result is no pass");
    let skipped = CellResult { skipped: Some("it runs at 4 cores or more".into()), ..cell(Vec::new()) };
    assert!(skipped.held(), "a skipped cell counts with those that held");
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let mut arms = arms();
    arms[0].cells = vec![skipped];
    assert!(arms[0].held(), "and so does its arm");
    let report = text(&b, &meta(&cells), &arms[..1]);
    assert!(report.lines().any(|l| l.starts_with("eevdf ") && l.contains(" SKIPPED")), "{report}");
    assert!(!report.contains("FAILURES"), "a skip is no failure: {report}");
}

#[test]
fn an_arm_that_did_not_come_up_is_out_of_the_run_at_each_width_after() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let mut field = arms();
    let later = |a: &ArmResult| ArmResult { cores: 4, ..a.clone() };
    field.push(later(&field[0]));
    field.push(ArmResult { scheduler: "scx_y".into(), cores: 4, not_up_at: Some(2), ..ArmResult::default() });
    let report = text(&b, &meta(&cells), &field);
    let lines: Vec<&str> = report.lines().collect();
    let four = lines.iter().position(|l| *l == "[4 CORES]").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[four + 1], "scx_y: out of the run, it did not come up at 2 cores", "{report}");
    let failures = lines.iter().position(|l| *l == "FAILURES").expect("failures");
    assert!(!lines[four..failures].iter().any(|l| l.starts_with("scx_y ")), "no row for an arm that ran nothing: {report}");
    let named: Vec<&&str> = lines[failures..].iter().filter(|l| l.starts_with("scx_y")).collect();
    assert_eq!(named, [&"scx_y at 2 cores: did not come up: exited 1"], "it failed once: {report}");
    let p = prom(&b, &meta(&cells), &field, 0, 1_800_000_000);
    assert!(!p.contains("scheduler=\"scx_y\""), "an arm that ran nothing reads nothing:\n{p}");
    let out = &field[field.len() - 1];
    assert!(!out.ran() && !out.held(), "out of the run, it neither ran nor held");
}

#[test]
fn a_width_the_run_could_not_set_takes_its_place_and_fails_the_run() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let why = "CPU hotplug for 4 cores failed: Device or resource busy";
    let not_run = vec![(4, why.to_string())];
    let m = Meta { not_run: &not_run, ..meta(&cells) };
    let mut field = arms();
    field.push(ArmResult { cores: 6, ..field[0].clone() });
    let report = text(&b, &m, &field);
    let lines: Vec<&str> = report.lines().collect();
    let at = |w: &str| lines.iter().position(|l| *l == w).unwrap_or_else(|| panic!("no {w} in {report}"));
    assert!(at("[2 CORES]") < at("[4 CORES]") && at("[4 CORES]") < at("[6 CORES]"), "in the run's order: {report}");
    assert_eq!(lines[at("[4 CORES]") + 1], format!("not run: {why}"), "{report}");
    assert_eq!(lines[at("[4 CORES]") + 2], "", "nothing else ran there: {report}");
    assert_eq!(lines[at("FAILURES") + 1], format!("4 cores: not run: {why}"), "{report}");
}

/// Whose work a bench stands on is the line under its report's heading,
/// ahead of the head's first fact.
#[test]
fn a_report_says_whose_work_its_bench_stands_on_under_its_heading() {
    let b = Bench { credit: Some("After the work of others.".into()), ..the_bench() };
    let cells: Vec<_> = b.cells.iter().collect();
    let report = text(&b, &meta(&cells), &arms());
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines[..3], ["PRISM T", "After the work of others.", "PRISM:       0.1.0"], "{report}");
    assert_eq!(report.matches("After the work of others.").count(), 1, "{report}");
}

#[test]
fn a_subset_and_the_variables_head_the_report() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let vars = vec![("cmd".to_string(), "make -j".to_string())];
    let m = Meta { subset: true, vars: &vars, ..meta(&cells) };
    let report = text(&b, &m, &arms());
    assert!(report.lines().any(|l| l == "CELLS:       c"), "{report}");
    assert!(report.lines().any(|l| l == "CMD:         make -j"), "{report}");
}

#[test]
fn the_operator_s_info_names_the_build_in_the_prom_and_the_report() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let info: Vec<(String, String)> =
        [("version", "5.25.0"), ("git_commit", "bbb6559"), ("git_dirty", "1")].map(|(k, v)| (k.into(), v.into())).into();
    let m = Meta { info: &info, ..meta(&cells) };
    let p = prom(&b, &m, &arms(), 0, 1_800_000_000);
    let want = "prism_t_info{prism_version=\"0.1.0\",version=\"5.25.0\",git_commit=\"bbb6559\",git_dirty=\"1\",iteration=\"1\",iterations=\"1\"} 1";
    assert!(p.lines().any(|l| l == want), "no {want} in:\n{p}");
    let report = text(&b, &m, &arms());
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines[1..5], ["PRISM:       0.1.0", "VERSION:     5.25.0", "GIT_COMMIT:  bbb6559", "GIT_DIRTY:   1"], "{report}");
}

/// A run says when it began and what it ran on ahead of the operator's
/// labels, and names its kernel on its _info beside PRISM's version: The
/// box's release, or in a guest's run the guest's. A run that read none
/// names none.
#[test]
fn a_run_names_its_moment_and_its_machine_in_its_head_and_its_kernel_on_its_info() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let head: Vec<(String, String)> = [
        ("DATE", "2027-01-01 11:20:46 -0800"),
        ("MACHINE", "Linux 7.3.11-arch1-2, 12 CPUs, 2 threads a core, 1 L3 (0-11), 1 NUMA node"),
        ("CPU", "AMD Ryzen 5 5600X 6-Core Processor"),
    ]
    .map(|(k, v)| (k.into(), v.into()))
    .into();
    let info: Vec<(String, String)> = vec![("version".into(), "5.26.0".into())];
    let m = Meta { head: &head, kernel: "7.3.11-arch1-2", info: &info, ..meta(&cells) };
    let report = text(&b, &m, &arms());
    let lines: Vec<&str> = report.lines().collect();
    let want = [
        "PRISM:       0.1.0",
        "DATE:        2027-01-01 11:20:46 -0800",
        "MACHINE:     Linux 7.3.11-arch1-2, 12 CPUs, 2 threads a core, 1 L3 (0-11), 1 NUMA node",
        "CPU:         AMD Ryzen 5 5600X 6-Core Processor",
        "VERSION:     5.26.0",
        "ITERATIONS:  1",
    ];
    assert_eq!(lines[1..7], want, "{report}");
    let p = prom(&b, &m, &arms(), 0, 1_800_000_000);
    let want = "prism_t_info{prism_version=\"0.1.0\",kernel=\"7.3.11-arch1-2\",version=\"5.26.0\",iteration=\"1\",iterations=\"1\"} 1";
    assert!(p.lines().any(|l| l == want), "no {want} in:\n{p}");
    // No row of the run takes the kernel: It is the run's, on its _info.
    assert_eq!(p.lines().filter(|l| l.contains("kernel=")).count(), 1, "{p}");
    let none = prom(&b, &meta(&cells), &arms(), 0, 1_800_000_000);
    assert!(none.contains("prism_t_info{prism_version=\"0.1.0\",iteration=\"1\",iterations=\"1\"} 1") && !none.contains("kernel="), "{none}");
}

/// Each arm's rows stand under what its `--info` says of the run, which is
/// one build's at most. What each arm ran is its own sample, by the arm.
#[test]
fn each_arm_s_build_is_one_sample_of_the_prom_and_a_line_of_the_report() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let (old, new) = ("a".repeat(64), "b".repeat(64));
    let tree = Tree { digest: "c".repeat(64), commit: "d".repeat(40), dirty: true };
    let ran = |mode: &str, cores: usize, build: Option<Build>| ArmResult {
        scheduler: "sched".into(),
        mode: Some(mode.into()),
        cores,
        build,
        cells: vec![CellResult { cell: "c".into(), iterations: vec![Iteration { readings: Some(readings(11.0)), ..Iteration::default() }], ..CellResult::default() }],
        ..ArmResult::default()
    };
    let old_build = Build { binary: old.clone(), tree: Some(tree.clone()), ..Build::default() };
    let new_build = Build { binary: new.clone(), version: Some("sched 1.2.3".into()), ..Build::default() };
    let mut arms = vec![ran("old", 2, Some(old_build.clone())), ran("new", 2, Some(new_build.clone())), ran("old", 4, Some(old_build)), ran("new", 4, Some(new_build))];
    arms.push(ArmResult { scheduler: "eevdf".into(), cores: 2, ..ArmResult::default() });
    arms.push(ArmResult { not_up: Some("exited 1".into()), ..ran("late", 2, Some(Build { binary: "e".repeat(64), ..Build::default() })) });
    let p = prom(&b, &meta(&cells), &arms, 0, 1_800_000_000);
    let samples: Vec<&str> = p.lines().filter(|l| l.starts_with(&format!("{BUILD}{{"))).collect();
    // Once an arm whatever its widths, none for an arm that loads nothing
    // and none for one that never came up.
    assert_eq!(
        samples,
        [
            format!("prism_arm{{scheduler=\"sched (old)\",binary=\"{old}\",tree=\"{}\",commit=\"{}\",dirty=\"1\"}} 1", tree.digest, tree.commit),
            format!("prism_arm{{scheduler=\"sched (new)\",binary=\"{new}\",version=\"sched 1.2.3\"}} 1"),
        ],
        "{p}"
    );
    assert_eq!(p.lines().filter(|l| *l == "# TYPE prism_arm gauge").count(), 1, "{p}");
    // A reading's own labels are as they were: The build keys no series.
    assert!(p.lines().any(|l| l == "prism_t_p99_us{scheduler=\"sched (old)\",cores=\"2\",cell=\"c\"} 11"), "{p}");
    let report = text(&b, &meta(&cells), &arms);
    let said: Vec<&str> = report.lines().filter(|l| l.starts_with("BUILD:")).collect();
    assert_eq!(
        said,
        [
            "BUILD:       sched (old): binary aaaaaaaaaaaa, of the tree cccccccccccc at dddddddddddd, with work not committed",
            "BUILD:       sched (new): sched 1.2.3, binary bbbbbbbbbbbb",
        ],
        "{report}"
    );
    // A tree all committed, and one that stood on no commit.
    let clean = Build { binary: old.clone(), tree: Some(Tree { dirty: false, ..tree.clone() }), version: Some("sched 1.2.3".into()), info: Vec::new() };
    assert_eq!(clean.said(), "sched 1.2.3, binary aaaaaaaaaaaa, of the tree cccccccccccc at dddddddddddd");
    // The version stands between the digest and the tree on its row, and
    // what it holds is written as any label's value is.
    let quoted = Build { version: Some("sched \"1.2.3\"".into()), ..clean.clone() };
    let p = prom(&b, &meta(&cells), &[ran("old", 2, Some(quoted))], 0, 0);
    assert!(p.contains(&format!("binary=\"{old}\",version=\"sched \\\"1.2.3\\\"\",tree=\"{}\",commit=\"{}\",dirty=\"0\"}} 1", "c".repeat(64), "d".repeat(40))), "{p}");
    // The labels one arm alone was given stand after its own, and a commit
    // among them in the place of the tree's.
    let labels = [("commit", "v1.2.3"), ("note", "a \"b\"")].map(|(name, value)| (name.to_string(), value.to_string())).to_vec();
    let labelled = Build { info: labels, ..clean.clone() };
    assert_eq!(labelled.said(), "sched 1.2.3, binary aaaaaaaaaaaa, of the tree cccccccccccc at dddddddddddd, commit=v1.2.3, note=a \"b\"");
    let p = prom(&b, &meta(&cells), &[ran("old", 2, Some(labelled))], 0, 0);
    assert!(p.contains(&format!(",tree=\"{}\",dirty=\"0\",commit=\"v1.2.3\",note=\"a \\\"b\\\"\"}} 1", "c".repeat(64))), "{p}");
    let bare = Build { binary: old, tree: Some(Tree { commit: String::new(), ..tree }), ..Build::default() };
    assert_eq!(bare.said(), "binary aaaaaaaaaaaa, of the tree cccccccccccc at no commit, with work not committed");
    let named = ran("bare", 2, Some(bare));
    let p = prom(&b, &meta(&cells), &[named], 0, 0);
    assert!(p.contains(&format!("tree=\"{}\",dirty=\"1\"}} 1", "c".repeat(64))), "a tree on no commit names none:\n{p}");
    // A run whose arms name no build writes no family of them.
    let none = prom(&b, &meta(&cells), &crate::arms(), 0, 0);
    assert!(!none.contains(BUILD), "{none}");
}

#[test]
fn a_pooled_mean_shows_its_spread_and_a_table_may_take_an_arm_a_column() {
    let b = bench(&one_cell(
        "columns = \"arms\"\n[[scaled]]\nname = \"workers\"\nper_cpu = 1\nplus = -2\nat_least = 2",
        r#"[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell.reading]]
name = "fps"
label = "AVG FPS"
of = "s"
stat = "mean"
pool = "mean"
digits = 2
[[cell.reading]]
name = "late"
label = "LATE FRAMES"
of = "s"
stat = "max"
unit = "%"
"#,
    ));
    let cell = &b.cells[0];
    let dir = common::fixture("spread");
    let iteration = |fps: f64| Iteration {
        readings: Some(vec![("fps".into(), Value::Num(fps)), ("late".into(), Value::Missing)]),
        ..Iteration::default()
    };
    let ran = |scheduler: &str, fps: &[f64]| {
        let iterations: Vec<Iteration> = fps.iter().map(|v| iteration(*v)).collect();
        let at = dir.join(scheduler);
        let (pooled, spread) = prism_bench::pool(cell, &iterations, &b.hist_edges, &at, None).expect("pooled");
        ArmResult {
            scheduler: scheduler.into(),
            cores: 2,
            cells: vec![CellResult { cell: "c".into(), iterations, pooled: Some(pooled), spread, ..CellResult::default() }],
            ..ArmResult::default()
        }
    };
    let arms = vec![ran("eevdf", &[9.0, 7.0, 8.0, 10.0]), ran("scx_x", &[7.0])];
    let notes = vec![("CALIBRATION".to_string(), "ipu=12.345, drift +0.4% at the end".to_string())];
    let cells: Vec<_> = b.cells.iter().collect();
    let report = text(&b, &Meta { notes: &notes, ..meta(&cells) }, &arms);
    let lines: Vec<&str> = report.lines().collect();
    assert!(lines.contains(&"CALIBRATION: ipu=12.345, drift +0.4% at the end"), "{report}");
    let width = lines.iter().position(|l| *l == "[2 CORES]").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[width + 1], "scaled: workers=2", "{report}");
    let header = lines.iter().position(|l| l.starts_with("READING")).unwrap_or_else(|| panic!("{report}"));
    assert!(lines[header].ends_with("scx_x") && lines[header].contains("eevdf"), "a column an arm: {report}");
    let status = lines[header + 1];
    assert!(status.starts_with("STATUS") && status.matches("OK").count() == 2, "{report}");
    let fps = lines[header + 2];
    assert!(fps.starts_with("AVG FPS") && fps.contains("8.50 ±1.29"), "mean and sample stdev, two decimals: {report}");
    assert!(fps.ends_with(" 7.00"), "one iteration has no spread: {report}");
    assert_eq!(lines[header].chars().count(), fps.chars().count(), "the columns line up: {report}");
    assert!(!report.contains("LATE FRAMES"), "a row no arm read stays out: {report}");
    assert!(!report.contains("OTHER WORK"), "nor one of what else ran, where no iteration read it: {report}");

    let mut beside = arms.clone();
    beside[0].cells[0].iterations[0].other_work = Some(3.0);
    beside[0].cells[0].iterations[2].other_work = Some(12.34);
    let report = text(&b, &Meta { notes: &notes, ..meta(&cells) }, &pooled(&beside));
    let lines: Vec<&str> = report.lines().collect();
    let header = lines.iter().position(|l| l.starts_with("READING")).unwrap_or_else(|| panic!("{report}"));
    let other = lines[header + 3];
    assert!(other.starts_with("OTHER WORK PEAK") && other.contains(" 12.3%"), "the most beside any one iteration, under the readings: {report}");
    assert!(other.ends_with("--"), "an arm no iteration of which read it shows none: {report}");
    assert_eq!(lines[header].chars().count(), other.chars().count(), "the columns line up: {report}");
}

#[test]
fn what_else_ran_beside_a_timed_iteration_is_a_column_of_its_cell_and_a_family_of_its_prom() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let quiet = arms();
    assert!(!text(&b, &meta(&cells), &quiet).contains("OTHER WORK"), "no iteration read it, no column");
    assert!(!prom(&b, &meta(&cells), &quiet, 0, 0).contains("_other_work_pct"), "and no family");

    let ran = |share: Option<f64>| Iteration { readings: Some(readings(11.0)), other_work: share, ..Iteration::default() };
    let mut arms = arms();
    arms[0].cells[0].iterations = vec![ran(Some(0.44)), ran(Some(81.26)), ran(None)];
    let report = text(&b, &meta(&cells), &pooled(&arms));
    let lines: Vec<&str> = report.lines().collect();
    let header = lines.iter().position(|l| l.starts_with("SCHEDULER") && l.contains("P99")).expect("cell header");
    assert!(lines[header].ends_with(" SAMPLES OTHER WORK PEAK"), "the last column: {report}");
    assert!(lines[header + 1].starts_with("eevdf ") && lines[header + 1].ends_with(" 81.3%"), "the most beside any one iteration: {report}");
    assert!(lines[header + 2].starts_with("scx_") && lines[header + 2].ends_with(" --"), "an arm that read none shows none: {report}");
    assert_eq!(lines[header].chars().count(), lines[header + 1].chars().count(), "the columns line up: {report}");

    let family = "prism_t_other_work_pct{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"}";
    for (k, share) in [(0, Some("0.44")), (1, Some("81.26")), (2, None)] {
        let p = prom(&b, &meta(&cells), &arms, k, 0);
        let said: Vec<&str> = p.lines().filter(|l| l.contains("_other_work_pct")).collect();
        match share {
            Some(share) => assert_eq!(
                said,
                [
                    "# HELP prism_t_other_work_pct CPU time everything outside PRISM took while the cell ran, as a percent of one CPU",
                    "# TYPE prism_t_other_work_pct gauge",
                    format!("{family} {share}").as_str(),
                ],
                "iteration {}'s own, whole:\n{p}",
                k + 1
            ),
            None => assert!(said.is_empty(), "an iteration that read none writes none:\n{p}"),
        }
    }
}

#[test]
fn the_busiest_programs_are_their_processes_summed_by_name_past_a_floor_the_most_first() {
    let took: Vec<(String, f64)> = [
        ("chromium", 40.0),
        ("montauk", 9.0),
        ("chromium", 8.5),
        ("kitty", 0.75),
        ("idle", 0.75),
        ("kitty", 0.5),
        ("bashtop", 9.0),
        ("a", 2.0),
        ("b", 1.5),
    ]
    .map(|(name, pct)| (name.to_string(), pct))
    .to_vec();
    let named = |most: usize| busiest(&took, 1.25, most).unwrap();
    let all = [("chromium", 48.5), ("bashtop", 9.0), ("montauk", 9.0), ("a", 2.0), ("b", 1.5), ("kitty", 1.25)].map(|(name, pct)| (name.to_string(), pct));
    assert_eq!(named(10), all, "a program's processes together, one at the floor kept and one under it left out, two level in the order of their names");
    assert_eq!(named(4), all[..4], "and no more than asked for");
    assert!(busiest(&[], 1.0, 4).unwrap().is_empty());
}

#[test]
fn the_programs_behind_an_arm_s_peak_are_named_under_its_cell_s_table_as_the_iteration_it_is_of_read_them() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let ran = |share: Option<f64>, beside: &[(&str, f64)]| Iteration {
        readings: Some(readings(11.0)),
        other_work: share,
        beside: beside.iter().map(|(name, pct)| (name.to_string(), *pct)).collect(),
        ..Iteration::default()
    };
    let peak = [("chromium", 98.4), ("bashtop", 21.26), ("montauk", 9.4)];
    let mut arms = arms();
    arms[0].cells[0].iterations = vec![ran(Some(12.0), &[("quiet", 9.0)]), ran(Some(133.2), &peak), ran(None, &[])];
    let report = text(&b, &meta(&cells), &pooled(&arms));
    let lines: Vec<&str> = report.lines().collect();
    let header = lines.iter().position(|l| l.starts_with("SCHEDULER") && l.contains("P99")).expect("cell header");
    assert!(lines[header + 1].ends_with(" 133.2%"), "{report}");
    assert_eq!(lines[header + 3], "OTHER WORK PEAK, eevdf: chromium 98%, bashtop 21%, montauk 9%", "under the table, by the column's own name: {report}");
    assert!(!report.contains("quiet"), "an iteration less disturbed is not the one named: {report}");
    assert!(!lines.iter().any(|l| l.starts_with("OTHER WORK PEAK, scx_")), "an arm that read no share names none: {report}");

    // A bench that redacts keeps no name, and says how many took what.
    let mut redacting = the_bench();
    redacting.redact = true;
    let unnamed = |beside: &[(&str, f64)]| beside.iter().map(|(_, pct)| ("", *pct)).collect::<Vec<_>>();
    arms[0].cells[0].iterations = vec![ran(Some(133.2), &unnamed(&peak))];
    let report = text(&redacting, &meta(&cells), &pooled(&arms));
    assert!(report.lines().any(|l| l == "OTHER WORK PEAK, eevdf: 3 programs, 98%, 21% and 9%"), "{report}");
    arms[0].cells[0].iterations = vec![ran(Some(98.9), &unnamed(&peak[..1]))];
    let report = text(&redacting, &meta(&cells), &pooled(&arms));
    assert!(report.lines().any(|l| l == "OTHER WORK PEAK, eevdf: 1 program, 98%"), "{report}");

    // A share no program took 1% of names none, and prints no line.
    arms[0].cells[0].iterations = vec![ran(Some(0.4), &[])];
    assert!(!text(&b, &meta(&cells), &pooled(&arms)).contains("OTHER WORK PEAK,"), "nothing to name");
}

#[test]
fn what_rose_under_a_label_s_values_is_each_summed_by_its_value_the_largest_first() {
    let series: Vec<(String, f64)> =
        [("Chromium", 46.0), ("prism-stream", 52.0), ("alsa", 2.0), ("Chromium", 4.0), ("quiet", 0.0), ("b", 1.0), ("a", 1.0)].map(|(value, rise)| (value.to_string(), rise)).to_vec();
    let rose: Vec<(&str, f64)> = [("prism-stream", 52.0), ("Chromium", 50.0), ("alsa", 2.0), ("a", 1.0), ("b", 1.0)].to_vec();
    assert_eq!(risen(&series).unwrap(), rose.iter().map(|(value, rise)| (value.to_string(), *rise)).collect::<Vec<_>>(), "one that did not rise is not named");
    assert!(risen(&[("quiet".to_string(), 0.0)]).unwrap().is_empty() && risen(&[]).unwrap().is_empty());
}

#[test]
fn the_values_that_did_not_rise_are_each_named_once_in_the_order_of_their_names() {
    let series: Vec<(String, f64)> =
        [("quiet", 0.0), ("Chromium", 46.0), ("alsa", 0.0), ("quiet", 0.0), ("Chromium", 0.0), ("b", 1.0)].map(|(value, rise)| (value.to_string(), rise)).to_vec();
    assert_eq!(still(&series).unwrap(), ["alsa", "quiet"], "a value any of whose series rose is not among them");
    // Every value the recording held is in one list or the other, as the
    // one call that reads a counter by a label gives them.
    let both = Counted::of("node_missed", "node", &series).unwrap();
    assert_eq!((both.rose.len(), both.still.len(), both.summed), (2, 2, None));
    assert!(still(&[("loud".to_string(), 3.0)]).unwrap().is_empty() && still(&[]).unwrap().is_empty());
}

#[test]
fn what_a_counter_read_by_a_label_gave_is_named_under_its_cell_s_table_an_arm_a_line() {
    let text_of = r#"[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell.reading]]
name = "p99_us"
label = "P99"
of = "s"
stat = "quantile"
q = 0.99
[[cell.counter]]
series = "node_missed"
family = "montauk_pipewire_node_xruns_total"
each = "node"
label = "AUDIO MISSED BY NODE"
[[cell.counter]]
series = "cpu_wakes"
family = "montauk_wakes_total"
each = "cpu"
label = "WAKES BY CPU"
"#;
    let b = bench(&one_cell("hist_edges = [1, 10]", text_of));
    let cells: Vec<_> = b.cells.iter().collect();
    let gave = |series: &str, each: &str, rose: &[(&str, f64)]| Counted {
        series: series.into(),
        each: each.into(),
        rose: rose.iter().map(|(value, rise)| (value.to_string(), *rise)).collect(),
        ..Counted::default()
    };
    let ran = |counted: Vec<Counted>| Iteration { readings: Some(readings(11.0)), counted, ..Iteration::default() };
    let nodes = [("prism-stream", 52.0), ("Chromium", 50.0), ("alsa_output.pci-0000_06_00.1.hdmi-stereo", 2.0)];
    let mut arms = arms();
    arms[0].cells[0].iterations = vec![Iteration {
        other_work: Some(12.0),
        beside: vec![("quiet".into(), 9.0)],
        ..ran(vec![gave("cpu_wakes", "cpu", &[("3", 1200.0), ("0", 900.5)]), gave("node_missed", "node", &nodes)])
    }];
    let report = text(&b, &meta(&cells), &pooled(&arms));
    let lines: Vec<&str> = report.lines().collect();
    let header = lines.iter().position(|l| l.starts_with("SCHEDULER") && l.contains("P99")).expect("cell header");
    // Under the table and what ran beside it, in the bench file's order.
    assert_eq!(
        lines[header + 3..header + 6],
        [
            "OTHER WORK PEAK, eevdf: quiet 9%",
            "AUDIO MISSED BY NODE, eevdf: prism-stream 52, Chromium 50, alsa_output.pci-0000_06_00.1.hdmi-stereo 2",
            "WAKES BY CPU, eevdf: 3 1200, 0 900.5",
        ],
        "{report}"
    );
    assert!(!report.contains("AUDIO MISSED BY NODE, scx_"), "an arm no iteration of which read it has no line: {report}");

    // Read, and none rose: The line says so, where one not read has none.
    arms[0].cells[0].iterations = vec![ran(vec![gave("node_missed", "node", &[])])];
    let report = text(&b, &meta(&cells), &pooled(&arms));
    assert!(report.lines().any(|l| l == "AUDIO MISSED BY NODE, eevdf: none"), "{report}");
    assert!(!report.contains("WAKES BY CPU"), "{report}");

    // Several iterations are summed under each value, and the line says
    // how many read it.
    arms[0].cells[0].iterations = vec![
        ran(vec![gave("node_missed", "node", &[("prism-stream", 2.0), ("Chromium", 1.0)])]),
        ran(Vec::new()),
        ran(vec![gave("node_missed", "node", &[("Chromium", 4.0), ("new", 0.5)])]),
    ];
    let report = text(&b, &meta(&cells), &pooled(&arms));
    assert!(report.lines().any(|l| l == "AUDIO MISSED BY NODE, eevdf, summed over 2 iterations: Chromium 5, prism-stream 2, new 0.5"), "{report}");

    // A bench that redacts kept no name: How much rose, and under how many.
    let mut redacting = bench(&one_cell("hist_edges = [1, 10]", text_of));
    redacting.redact = true;
    arms[0].cells[0].iterations = vec![ran(vec![gave("node_missed", "node", &[("", 52.0), ("", 50.0), ("", 2.0)])])];
    let report = text(&redacting, &meta(&cells), &pooled(&arms));
    assert!(report.lines().any(|l| l == "AUDIO MISSED BY NODE, eevdf: 104 under 3 unnamed"), "{report}");
}

#[test]
fn an_iteration_s_prom_keeps_what_its_recording_held_each_counter_by_its_label_and_each_series_served() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    assert_eq!(kept_families(&b), ["prism_t_counted", "prism_t_served", "prism_t_map", "prism_t_took_s", "prism_t_recorded_took_s"]);
    let plain = prom(&b, &meta(&cells), &arms(), 0, 0);
    assert!(!plain.contains("_counted") && !plain.contains("_served") && !plain.contains("_map"), "an iteration that kept nothing writes no such family:\n{plain}");

    let label = |name: &str, value: &str| (name.to_string(), value.to_string());
    let knob = |value: f64| Served { family: "sched_knob_ns".into(), labels: vec![label("knob", "batch")], value };
    let nodes = |rose: &[(&str, f64)], still: &[&str]| Counted {
        series: "node_missed".into(),
        each: "node".into(),
        rose: rose.iter().map(|(value, rise)| (value.to_string(), *rise)).collect(),
        still: still.iter().map(|value| value.to_string()).collect(),
        summed: None,
    };
    let first = Iteration {
        readings: Some(readings(11.0)),
        counted: vec![
            nodes(&[("prism-stream", 40.0), ("Chromium", 38.0)], &["alsa \"hdmi\""]),
            Counted { series: "by_cell".into(), each: "cell".into(), rose: vec![("3".into(), 2.5)], ..Counted::default() },
        ],
        served: vec![
            knob(26_531_322.8),
            Served { family: "sched_dispatches_total".into(), labels: Vec::new(), value: 1_351_472.0 },
            Served { family: "sched_load".into(), labels: vec![label("cell", "7"), label("exported_cell", "8"), label("family", "f")], value: 0.5 },
        ],
        ..Iteration::default()
    };
    let second = Iteration {
        readings: Some(readings(11.0)),
        counted: vec![nodes(&[], &["Chromium", "prism-stream"])],
        served: vec![knob(20_000_000.0)],
        ..Iteration::default()
    };
    let mut arms = arms();
    arms[0].cells[0].iterations = vec![first, second];
    // An iteration that read nothing keeps what its recording held all the
    // same.
    arms[1].cells[0].iterations[0].served = vec![knob(1.0)];

    let p = prom(&b, &meta(&cells), &arms, 0, 0);
    let lines: Vec<&str> = p.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("# HELP prism_t_counted ")).unwrap_or_else(|| panic!("no counted family:\n{p}"));
    let eevdf = "scheduler=\"eevdf\",cores=\"2\",cell=\"c\"";
    assert_eq!(
        lines[at..],
        [
            "# HELP prism_t_counted what a counter read by a label rose by over the cell's timed run, under each value of that label".to_string(),
            "# TYPE prism_t_counted gauge".to_string(),
            format!("prism_t_counted{{{eevdf},series=\"node_missed\",node=\"prism-stream\"}} 40"),
            format!("prism_t_counted{{{eevdf},series=\"node_missed\",node=\"Chromium\"}} 38"),
            // One that did not rise reads 0, told apart from one not held.
            format!("prism_t_counted{{{eevdf},series=\"node_missed\",node=\"alsa \\\"hdmi\\\"\"}} 0"),
            // A label that takes the name of one of PRISM's is exported_NAME.
            format!("prism_t_counted{{{eevdf},series=\"by_cell\",exported_cell=\"3\"}} 2.5"),
            "# HELP prism_t_served what a provider served to montauk over the cell's timed run, by its family: a _total its rise, any other its mean".to_string(),
            "# TYPE prism_t_served gauge".to_string(),
            format!("prism_t_served{{{eevdf},family=\"sched_knob_ns\",knob=\"batch\"}} 26531322.8"),
            format!("prism_t_served{{{eevdf},family=\"sched_dispatches_total\"}} 1351472"),
            format!("prism_t_served{{{eevdf},family=\"sched_load\",exported_cell=\"7\",exported_exported_cell=\"8\",exported_family=\"f\"}} 0.5"),
            "prism_t_served{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",cell=\"c\",family=\"sched_knob_ns\",knob=\"batch\"} 1".to_string(),
        ],
        "both families whole, after every reading:\n{p}"
    );
    let reading = lines.iter().rposition(|l| l.starts_with("prism_t_lat_us_count{")).expect("a reading");
    assert!(reading < at, "what an iteration keeps stands after its readings:\n{p}");

    // The second iteration's file holds the second's, and a value read at 0
    // in it stands beside the 40 of the first.
    let p = prom(&b, &meta(&cells), &arms, 1, 0);
    let held: Vec<&str> = p.lines().filter(|l| l.starts_with("prism_t_counted{") || l.starts_with("prism_t_served{")).collect();
    assert_eq!(
        held,
        [
            format!("prism_t_counted{{{eevdf},series=\"node_missed\",node=\"Chromium\"}} 0"),
            format!("prism_t_counted{{{eevdf},series=\"node_missed\",node=\"prism-stream\"}} 0"),
            format!("prism_t_served{{{eevdf},family=\"sched_knob_ns\",knob=\"batch\"}} 20000000"),
        ],
        "{p}"
    );

    // A bench that redacts kept no name: The rises summed, under no value,
    // and no value that did not rise.
    let mut redacting = the_bench();
    redacting.redact = true;
    let unnamed = nodes(&[("prism-stream", 52.0), ("Chromium", 50.0)], &["alsa"]).redacted().unwrap();
    assert_eq!((unnamed.rose.as_slice(), unnamed.still.len(), unnamed.summed), (&[(String::new(), 52.0), (String::new(), 50.0)][..], 0, Some(102.0)));
    arms[0].cells[0].iterations = vec![Iteration { readings: Some(readings(11.0)), counted: vec![unnamed], ..Iteration::default() }];
    let p = prom(&redacting, &meta(&cells), &arms, 0, 0);
    let held: Vec<&str> = p.lines().filter(|l| l.starts_with("prism_t_counted{")).collect();
    assert_eq!(held, [format!("prism_t_counted{{{eevdf},series=\"node_missed\"}} 102")], "{p}");
    let none = nodes(&[], &["alsa"]).redacted().unwrap();
    assert_eq!(none.summed, Some(0.0), "one of which nothing rose sums to nothing");
}

/// What sublimation's describe says of `n` whole numbers from `min` to `max`.
fn described(n: u64, min: u64, max: u64, mean: f64) -> Option<Described> {
    let whole = serde_json::Number::from;
    Some(Described { n, min: whole(min), q25: whole(min), q50: whole(min / 2 + max / 2), q75: whole(max), max: whole(max), mean, stdev: 1.5 })
}

fn read(of: &str, said: Option<Described>, unread: Option<&str>) -> Mapped {
    Mapped { of: of.into(), file: None, said, unread: unread.map(String::from) }
}

#[test]
fn what_an_arm_read_of_its_scheduler_s_maps_is_a_row_a_field_and_a_gauge_a_statistic() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    // One field read to the run's end, one whose map went while it ran, one
    // the scheduler does not have and two more that share one reason.
    let mapped = vec![
        read("knobs_of_the_scheduler.slice_ns", described(372, 1_000_000, 4_000_000, 2_437_500.5), None),
        read("ring", described(31, u64::MAX, u64::MAX, 1.844_674_407_370_955_2e19), Some("the map is gone")),
        read("knobs.nope", None, Some("knobs has no field 'nope': it has slice_ns")),
        read("tasks.x", None, Some("the kernel holds no attached sched_ext scheduler")),
        read("tasks.y", None, Some("the kernel holds no attached sched_ext scheduler")),
    ];
    let mut arms = arms();
    arms[1].cells[0].mapped = mapped.clone();
    arms[1].cells[0].iterations[0].mapped = mapped;

    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let at = lines.iter().position(|l| *l == "MAPS OF scx_\"x\" (bpf), a sample a second over each timed run").unwrap_or_else(|| panic!("{report}"));
    let words = |line: &str| line.split_whitespace().map(String::from).collect::<Vec<_>>();
    assert_eq!(lines[at - 1], "", "a block of its own under the cell's table:\n{report}");
    assert_eq!(words(lines[at + 1]), ["FIELD", "N", "MIN", "Q25", "MEDIAN", "Q75", "MAX", "MEAN", "STDEV"]);
    assert_eq!(words(lines[at + 2]), ["knobs_of_the_scheduler.slice_ns", "372", "1000000", "1000000", "2500000", "4000000", "4000000", "2437500.5", "1.5"]);
    let most = "18446744073709551615";
    assert_eq!(words(lines[at + 3]), ["ring", "31", most, most, "18446744073709551614", most, most, "18446744073709551616", "1.5"], "a 64-bit number whole");
    assert_eq!(lines[at + 1].find(" N").unwrap() + 2, lines[at + 2].find(" 372").unwrap() + 4, "right-justified under its header:\n{report}");
    assert_eq!(
        lines[at + 4..at + 7],
        [
            "ring: not read: the map is gone",
            "knobs.nope: not read: knobs has no field 'nope': it has slice_ns",
            "tasks.x, tasks.y: not read: the kernel holds no attached sched_ext scheduler",
        ],
        "each reason once, over the fields that share it:\n{report}"
    );
    assert!(!report.contains("MAPS OF eevdf"), "an arm that read none has no block:\n{report}");

    let p = prom(&b, &meta(&cells), &arms, 0, 0);
    let lines: Vec<&str> = p.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("# HELP prism_t_map ")).unwrap_or_else(|| panic!("no map family:\n{p}"));
    let x = "scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",cell=\"c\",map=\"knobs_of_the_scheduler\",field=\"slice_ns\"";
    let mut want = vec![
        "# HELP prism_t_map what a field of the loaded scheduler's BPF maps held over the cell's timed run, a sample a second, by each statistic of sublimation's describe"
            .to_string(),
        "# TYPE prism_t_map gauge".to_string(),
    ];
    for (stat, value) in [("n", "372"), ("min", "1000000"), ("q25", "1000000"), ("q50", "2500000"), ("q75", "4000000"), ("max", "4000000"), ("mean", "2437500.5"), ("stdev", "1.5")] {
        want.push(format!("prism_t_map{{{x},stat=\"{stat}\"}} {value}"));
    }
    assert_eq!(lines[at..at + 10], want, "{p}");
    let whole = format!("prism_t_map{{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",cell=\"c\",map=\"ring\",field=\"\",stat=\"max\"}} {most}");
    assert!(lines.contains(&whole.as_str()), "a map whose value is one number has no field:\n{p}");
    assert_eq!(lines.iter().filter(|l| l.starts_with("prism_t_map{")).count(), 16, "a field with no sample has no gauge:\n{p}");
    let reading = lines.iter().rposition(|l| l.starts_with("prism_t_held{")).expect("a metric of the cell's");
    assert!(reading < at, "what an iteration keeps stands after its readings:\n{p}");

    // A draw's own stand under its recording, in its own family.
    let (b, mut arms) = (drawn_bench(), drawn_arms());
    let cells: Vec<_> = b.cells.iter().collect();
    arms[0].cells[0].draws[0].mapped = vec![read("knobs.slice_ns", described(12, 5, 9, 7.0), None)];
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let recorded = lines.iter().position(|l| l.starts_with("RECORDED C, 4 CORES")).unwrap_or_else(|| panic!("{report}"));
    let at = lines.iter().position(|l| *l == "MAPS OF eevdf, a sample a second over the draw").unwrap_or_else(|| panic!("{report}"));
    assert!(at > recorded, "{report}");
    assert_eq!(words(lines[at + 2]), ["knobs.slice_ns", "12", "5", "5", "6", "9", "9", "7", "1.5"]);
    assert!(!report.contains("over each timed run"), "its timed runs read none:\n{report}");
    let p = prom(&b, &meta(&cells), &arms, 0, 0);
    let median = "prism_t_recorded_map{scheduler=\"eevdf\",cores=\"4\",cell=\"c\",map=\"knobs\",field=\"slice_ns\",stat=\"q50\"} 6";
    assert!(p.lines().any(|l| l == median), "{p}");
    assert!(!p.contains("prism_t_map{"), "{p}");
    assert!(!prom(&b, &meta(&cells), &arms, 1, 0).contains("_recorded_map"), "the draw ahead of the timed runs is the first iteration's:\n{p}");
}

#[test]
fn an_info_word_is_a_label_prism_does_not_write_given_once() {
    let label = |arm: Option<&str>, key: &str, value: &str| Info { arm: arm.map(String::from), key: key.into(), value: value.into() };
    let given = vec![label(None, "version", "1"), label(Some("old"), "note", "2"), label(Some("old"), "version", "3")];
    assert_eq!(info_label("git_commit=ab=c", &given), Ok(label(None, "git_commit", "ab=c")));
    // One that opens with an arm's name is that arm's, where the run or
    // another arm may have one of the same name.
    assert_eq!(info_label("new:note=a:b=c", &given), Ok(label(Some("new"), "note", "a:b=c")));
    assert_eq!(info_label("a:b:kernel=x", &given), Ok(label(Some("a:b"), "kernel", "x")));
    assert_eq!(labels_on(&given, None), [("version".to_string(), "1".to_string())]);
    assert_eq!(labels_on(&given, Some("old")), [("note".to_string(), "2".to_string()), ("version".to_string(), "3".to_string())]);
    assert!(labels_on(&given, Some("new")).is_empty());
    for (word, says) in [
        ("version", "--info version: write KEY=VALUE"),
        ("1st=x", "--info '1st': a label name"),
        ("a-b=x", "--info 'a-b': a label name"),
        ("__x=y", "--info '__x': a label name"),
        ("=x", "--info '': a label name"),
        ("iteration=3", "--info iteration: PRISM writes that label itself"),
        ("prism_version=9", "--info prism_version: PRISM writes that label itself"),
        ("kernel=7.3.11", "--info kernel: PRISM writes that label itself"),
        ("version=2", "--info version: the label is given twice"),
        ("dirty=", "--info dirty: give it a value"),
        ("note=a\nb", "--info note: a value is one line"),
        ("old:note=x", "--info old:note: the label is given twice"),
        ("old:tree=x", "--info old:tree: PRISM writes that label itself"),
        ("old:=x", "--info '': a label name"),
    ] {
        let e = info_label(word, &given).expect_err(word);
        assert!(e.starts_with(says), "{word:?}: {e}");
    }
}

#[test]
fn a_prom_carries_one_iteration_each_family_headed_once() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let p = prom(&b, &meta(&cells), &arms(), 0, 1_800_000_000);
    let lines: Vec<&str> = p.lines().collect();
    let has = |l: &str| assert!(lines.contains(&l), "no {l:?} in:\n{p}");
    has("prism_t_info{prism_version=\"0.1.0\",iteration=\"1\",iterations=\"1\"} 1");
    has("prism_t_timestamp_seconds 1800000000");
    has("# HELP prism_t_p99_us p99 (us)");
    has("# TYPE prism_t_p99_us gauge");
    has("prism_t_p99_us{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 11");
    has("# HELP prism_t_n SAMPLES");
    has("prism_t_held{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 1");
    has("prism_t_survived{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 1");
    has("prism_t_held{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",cell=\"c\"} 0");
    has("prism_t_survived{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",cell=\"c\"} 0");
    has("prism_t_cpu_max_c{scheduler=\"eevdf\",cores=\"2\",edge=\"end\"} 55.5");
    has("prism_t_scx_event{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",event=\"A\"} 1");
    has("# TYPE prism_t_lat_us histogram");
    has("prism_t_lat_us_bucket{scheduler=\"eevdf\",cores=\"2\",cell=\"c\",le=\"1\"} 3");
    has("prism_t_lat_us_bucket{scheduler=\"eevdf\",cores=\"2\",cell=\"c\",le=\"10\"} 9");
    has("prism_t_lat_us_bucket{scheduler=\"eevdf\",cores=\"2\",cell=\"c\",le=\"+Inf\"} 10");
    has("prism_t_lat_us_sum{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 120.5");
    has("prism_t_lat_us_count{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 10");
    assert!(!p.contains("scx_y"), "an arm that never came up has no samples:\n{p}");
    assert!(!p.contains("p99_us{scheduler=\"scx_"), "an iteration that read nothing has no readings:\n{p}");
    for name in ["prism_t_held", "prism_t_survived", "prism_t_scx_event", "prism_t_lat_us", "prism_t_cpu_max_c"] {
        let typed = lines.iter().filter(|l| l.starts_with(&format!("# TYPE {name} "))).count();
        assert_eq!(typed, 1, "{name} typed {typed} times:\n{p}");
    }
    let first_sample = lines.iter().position(|l| l.starts_with("prism_t_survived{")).unwrap();
    let typed_at = lines.iter().position(|l| l.starts_with("# TYPE prism_t_survived ")).unwrap();
    assert!(typed_at < first_sample);
    let past = prom(&b, &meta(&cells), &arms(), 1, 0);
    assert!(!past.contains("_p99_us{"), "no iteration 2, no readings:\n{past}");
}

/// A run made where its rows should say, as a guest's is by its kernel and
/// its machine: Each row of an arm carries the run's labels between its
/// width and its own, so two runs that differ in one are never pooled
/// unasked, and the file's info and an arm's build carry none.
#[test]
fn a_run_s_own_labels_stand_on_every_row_of_an_arm_and_on_nothing_else() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let rows: Vec<(String, String)> = [("kernel", "stock"), ("topology", "2x3x2")].map(|(k, v)| (k.into(), v.into())).into();
    let tree = Tree { digest: "c".repeat(64), commit: String::new(), dirty: false };
    let mut ran = arms();
    ran[1].build = Some(Build { binary: "a".repeat(64), tree: Some(tree), ..Build::default() });
    let p = prom(&b, &Meta { rows: &rows, ..meta(&cells) }, &ran, 0, 1_800_000_000);
    let lines: Vec<&str> = p.lines().collect();
    let has = |l: &str| assert!(lines.contains(&l), "no {l:?} in:\n{p}");
    let own = "kernel=\"stock\",topology=\"2x3x2\"";
    has(&format!("prism_t_p99_us{{scheduler=\"eevdf\",cores=\"2\",{own},cell=\"c\"}} 11"));
    has(&format!("prism_t_held{{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",{own},cell=\"c\"}} 0"));
    has(&format!("prism_t_cpu_max_c{{scheduler=\"eevdf\",cores=\"2\",{own},edge=\"end\"}} 55.5"));
    has(&format!("prism_t_scx_event{{scheduler=\"scx_\\\"x\\\" (bpf)\",cores=\"2\",{own},event=\"A\"}} 1"));
    has(&format!("prism_t_lat_us_bucket{{scheduler=\"eevdf\",cores=\"2\",{own},cell=\"c\",le=\"+Inf\"}} 10"));
    has("prism_t_info{prism_version=\"0.1.0\",iteration=\"1\",iterations=\"1\"} 1");
    has(&format!("prism_arm{{scheduler=\"scx_\\\"x\\\" (bpf)\",binary=\"{}\",tree=\"{}\",dirty=\"0\"}} 1", "a".repeat(64), "c".repeat(64)));
    let samples: Vec<&&str> = lines.iter().filter(|l| l.contains("{scheduler=") && !l.starts_with(BUILD)).collect();
    assert!(samples.len() > 8 && samples.iter().all(|l| l.contains(&format!(",cores=\"2\",{own}"))), "{p}");
    // A run that names none writes its rows as it always has.
    let plain = prom(&b, &meta(&cells), &ran, 0, 1_800_000_000);
    assert!(!plain.contains("kernel=") && !plain.contains("topology="), "{plain}");
    assert_eq!(plain.replace(",cores=\"2\"", &format!(",cores=\"2\",{own}")), p, "the labels are all that differs");
}

#[test]
fn a_prom_carries_the_turn_that_ended_in_it_so_no_temperature_or_event_counts_twice() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let ran = || Iteration { readings: Some(readings(11.0)), ..Iteration::default() };
    let arm = |turns: Vec<Turn>| ArmResult {
        scheduler: "scx_y".into(),
        cores: 2,
        // The pass's own, which the report's table shows and no prom carries.
        thermal: [Some(40.0), Some(70.0)],
        events: vec![("A".into(), 7)],
        turns,
        cells: vec![CellResult { cell: "c".into(), iterations: vec![ran(), ran()], ..CellResult::default() }],
        ..ArmResult::default()
    };
    let (edge, event) = ("prism_t_cpu_max_c{scheduler=\"scx_y\",cores=\"2\",edge=", "prism_t_scx_event{scheduler=\"scx_y\",cores=\"2\",event=\"A\"}");
    // The bench rotates its arms: A turn an iteration, each file its own.
    let rotated = [arm(vec![
        Turn { after: 0, thermal: [Some(40.0), Some(60.0)], events: vec![("A".into(), 3)] },
        Turn { after: 1, thermal: [Some(55.0), Some(70.0)], events: vec![("A".into(), 4)] },
    ])];
    let (first, second) = (prom(&b, &meta(&cells), &rotated, 0, 0), prom(&b, &meta(&cells), &rotated, 1, 0));
    assert!(first.contains(&format!("{edge}\"start\"}} 40\n")) && first.contains(&format!("{edge}\"end\"}} 60\n")), "{first}");
    assert!(first.contains(&format!("{event} 3\n")) && !first.contains(&format!("{event} 7")), "{first}");
    assert!(second.contains(&format!("{edge}\"start\"}} 55\n")) && second.contains(&format!("{edge}\"end\"}} 70\n")), "{second}");
    assert!(second.contains(&format!("{event} 4\n")), "{second}");
    // One turn over both iterations: Written once, where it ended.
    let whole = [arm(vec![Turn { after: 1, thermal: [Some(40.0), Some(70.0)], events: vec![("A".into(), 7)] }])];
    let (first, second) = (prom(&b, &meta(&cells), &whole, 0, 0), prom(&b, &meta(&cells), &whole, 1, 0));
    assert!(!first.contains("_cpu_max_c") && !first.contains("_scx_event"), "the turn has not ended:\n{first}");
    assert!(first.contains("prism_t_p99_us{scheduler=\"scx_y\",cores=\"2\",cell=\"c\"} 11"), "its readings are the iteration's own:\n{first}");
    assert!(second.contains(&format!("{edge}\"end\"}} 70\n")) && second.contains(&format!("{event} 7\n")), "{second}");
}

#[test]
fn a_prom_writes_a_value_whole_a_zero_as_0_and_a_reading_that_read_nothing_not_at_all() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let read = vec![("p99_us".into(), Value::Num(1.0 / 3.0)), ("n".into(), Value::Num(0.0)), ("lat_us".into(), Value::Missing)];
    let held = Iteration { readings: Some(read), ..Iteration::default() };
    let arms = vec![ArmResult {
        scheduler: "eevdf".into(),
        cores: 2,
        cells: vec![CellResult { cell: "c".into(), iterations: vec![held], ..CellResult::default() }],
        ..ArmResult::default()
    }];
    let p = prom(&b, &meta(&cells), &arms, 0, 0);
    let lines: Vec<&str> = p.lines().collect();
    assert!(lines.contains(&"prism_t_p99_us{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 0.3333333333333333"), "the value whole, never at its digits:\n{p}");
    assert!(lines.contains(&"prism_t_n{scheduler=\"eevdf\",cores=\"2\",cell=\"c\"} 0"), "a zero is a sample:\n{p}");
    assert!(!p.contains("lat_us"), "no sample and no header:\n{p}");
}

#[test]
fn the_paired_table_holds_each_two_arms_in_field_order_with_their_rows() {
    let row = |a: &str, b: &str, metric: &str, n: [u64; 5]| PairCount {
        metric: metric.into(),
        cell: "cell=c cores=2".into(),
        a: a.into(),
        b: b.into(),
        above: n[0],
        below: n[1],
        level: n[2],
        lost: n[3],
        withheld: n[4],
    };
    let arms = ["x (a)".to_string(), "x (b)".to_string(), "y".to_string()];
    let rows = [
        row("x (b)", "y", "prism_t_n", [0, 0, 6, 0, 0]),
        row("x (a)", "x (b)", "prism_t_p99_us", [5, 1, 0, 1, 0]),
        row("x (a)", "x (b)", "prism_t_recorded_w99_us", [2, 1, 0, 0, 3]),
    ];
    let table = paired_table(6, &arms, &rows, 1.25);
    assert_eq!(
        table,
        [
            "PAIRED BY ROUND  (6 rounds, each read against itself)",
            "  a sign test needs six untied rounds, all one way, for two-sided p < 0.05",
            "  a reading of a draw's capture pairs only at like completeness, both known and within 1.25x; past it the round is WITHHELD",
            "",
            "  x (a) against x (b): The rounds x (b) read ABOVE x (a), BELOW it and LEVEL with it, the rounds that LOST one of the two and those WITHHELD",
            "    ABOVE BELOW LEVEL  LOST WITHHELD  ROW",
            "        5     1     0     1        0  prism_t_p99_us  [cell=c cores=2]",
            "        2     1     0     0        3  prism_t_recorded_w99_us  [cell=c cores=2]",
            "",
            "  x (b) against y: The rounds y read ABOVE x (b), BELOW it and LEVEL with it, the rounds that LOST one of the two and those WITHHELD",
            "    ABOVE BELOW LEVEL  LOST WITHHELD  ROW",
            "        0     0     6     0        0  prism_t_n  [cell=c cores=2]",
        ]
    );
    assert!(paired_table(6, &arms, &[], 1.25).is_empty(), "no row, no table");
}

#[test]
fn a_reading_two_cells_take_is_one_metric_the_cell_a_label() {
    let b = bench(
        r#"name = "t"
title = "T"
hist_edges = [1, 10]
[[reading]]
name = "p99_us"
of = "s"
stat = "quantile"
q = 0.99
help = "p99 (us)"
[[reading]]
name = "lat"
of = "s"
stat = "hist"
[[cell]]
name = "a"
title = "A"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell]]
name = "b"
title = "B"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
"#,
    );
    let cells: Vec<_> = b.cells.iter().collect();
    let hist = |n: u64| Hist { edges: vec![1.0, 10.0], cumulative: vec![1, n], count: n, sum: n as f64 };
    let cell = |name: &str, p99: f64, n: u64| CellResult {
        cell: name.into(),
        iterations: vec![Iteration {
            readings: Some(vec![("p99_us".into(), Value::Num(p99)), ("lat".into(), Value::Hist(hist(n)))]),
            ..Iteration::default()
        }],
        ..CellResult::default()
    };
    let arms = vec![ArmResult { scheduler: "eevdf".into(), cores: 2, cells: vec![cell("a", 11.0, 4), cell("b", 12.0, 6)], ..ArmResult::default() }];
    let p = prom(&b, &meta(&cells), &arms, 0, 0);
    let lines: Vec<&str> = p.lines().collect();
    for name in ["prism_t_p99_us", "prism_t_lat"] {
        let typed = lines.iter().filter(|l| l.starts_with(&format!("# TYPE {name} "))).count();
        assert_eq!(typed, 1, "{name} is one family across the cells:\n{p}");
    }
    let has = |l: &str| assert!(lines.contains(&l), "no {l:?} in:\n{p}");
    has("prism_t_p99_us{scheduler=\"eevdf\",cores=\"2\",cell=\"a\"} 11");
    has("prism_t_p99_us{scheduler=\"eevdf\",cores=\"2\",cell=\"b\"} 12");
    has("prism_t_lat_bucket{scheduler=\"eevdf\",cores=\"2\",cell=\"a\",le=\"+Inf\"} 4");
    has("prism_t_lat_count{scheduler=\"eevdf\",cores=\"2\",cell=\"b\"} 6");
    assert!(!p.contains("prism_t_a_") && !p.contains("prism_t_b_"), "no cell in a metric's name:\n{p}");
}

fn drawn_bench() -> Bench {
    let mut text = one_cell(
        "",
        r#"[cell.trace]
pattern = "x"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell.reading]]
name = "p99_us"
label = "P99"
of = "s"
stat = "quantile"
q = 0.99
unit = "us"
help = "p99 (us)"
"#,
    );
    text.push_str(
        r#"
[[draw_reading]]
name = "w99_us"
label = "WAKE2RUN P99"
report = "sched"
gauge = "g"
per_pid = true
unit = "us"
help = "wake p99 (us)"
[[draw_reading]]
name = "local_pct"
label = "LOCAL"
report = "locality"
gauge = "l"
unit = "%"
digits = 1
[[draw_reading]]
name = "completeness"
label = "COMPLETE"
capture = "capture_completeness"
digits = 3
[[draw_verdict]]
label = "locality, traced"
report = "locality"
[[draw_verdict]]
label = "dispatch-stall, measured"
report = "dispatch-stall"
per_pid = true
offenders = 2
"#,
    );
    bench(&text)
}

fn drawn_arms() -> Vec<ArmResult> {
    let held = || Iteration { readings: Some(vec![("p99_us".into(), Value::Num(11.0))]), ..Iteration::default() };
    let recorded = Draw {
        load: 3,
        drain: Some(3),
        readings: Some(vec![("p99_us".into(), Value::Num(20.0))]),
        traced: vec![("w99_us".into(), Some(150.0)), ("local_pct".into(), Some(76.17)), ("completeness".into(), Some(0.975))],
        verdicts: vec![
            Verdict { label: "locality, traced".into(), said: "76.2% of migrations stay cache-local".into(), ..Verdict::default() },
            Verdict {
                label: "dispatch-stall, measured".into(),
                said: "1 saturated wakes over the 900us floor; ORDER-STARVED 100%".into(),
                class: Some("ORDER-STARVED".into()),
                offenders: vec![
                    Offender { id: "fb-hub".into(), kind: "order-starved".into(), metric: "passover_picks".into(), value: Some(2.0), obj: None },
                    Offender { id: "prism-stress".into(), kind: "held".into(), obj: Some("cpu3".into()), metric: "held_ms".into(), value: Some(0.5) },
                ],
            },
        ],
        beside: vec![("chromium".into(), 34.51)],
        outside: Some(Outside {
            held: vec![
                Held { comm: "chromium".into(), cpu: 0, longest_ms: 40.556372, runs: 269 },
                Held { comm: String::new(), cpu: 6, longest_ms: 32.752478, runs: 58 },
            ],
            read: 25302,
            unread: 565,
            dropped: 0,
        }),
        thermal: [Some(50.0), Some(52.0)],
        ..Draw::default()
    };
    let refused = Draw { load: 3, drain: Some(3), not_recorded: Some("montauk exited 1 before it was ready".into()), ..Draw::default() };
    let arm = |scheduler: &str, draw: Draw| ArmResult {
        scheduler: scheduler.into(),
        cores: 4,
        cells: vec![CellResult {
            cell: "c".into(),
            iterations: vec![held()],
            pooled: Some(vec![("p99_us".into(), Value::Num(11.0))]),
            draws: vec![draw],
            ..CellResult::default()
        }],
        ..ArmResult::default()
    };
    vec![arm("eevdf", recorded), arm("scx_x", refused)]
}

#[test]
fn a_recorded_draw_follows_its_cell_apart_from_the_timed_readings() {
    let b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let report = text(&b, &meta(&cells), &drawn_arms());
    let lines: Vec<&str> = report.lines().collect();
    let at = lines
        .iter()
        .position(|l| *l == "RECORDED C, 4 CORES (TRACED: NOT COMPARABLE TO THE TIMED CELL)")
        .unwrap_or_else(|| panic!("{report}"));
    assert!(
        lines[..at].iter().any(|l| l.starts_with("scx_x ") && l.contains(" OK ")),
        "a draw that failed leaves its timed cell's own result: {report}"
    );
    assert_eq!(lines[at + 1], "LOAD ON 3 CPUS, montauk ALONE ON CPU 3");
    assert!(lines[at + 2].starts_with("READING") && lines[at + 2].ends_with("eevdf"), "the table is of recorded draws: {report}");
    let row = |label: &str| *lines[at..].iter().find(|l| l.starts_with(label)).unwrap_or_else(|| panic!("no {label} in {report}"));
    assert!(row("P99 ").ends_with("20us"), "{report}");
    assert!(row("WAKE2RUN P99").contains("150us"), "{report}");
    assert!(row("LOCAL").contains("76.2%"), "{report}");
    assert!(row("COMPLETE").contains("0.975"), "{report}");
    assert!(row("CPU MAX C, START").contains("50") && row("CPU MAX C, END").contains("52"), "{report}");
    assert!(lines.contains(&"scx_x: not recorded: montauk exited 1 before it was ready"), "{report}");
    assert!(!lines.iter().any(|l| l.starts_with("beside the draw, scx_x")), "{report}");
    assert!(lines.contains(&"locality, traced, eevdf: 76.2% of migrations stay cache-local"), "a verdict montauk gives no class: {report}");
    let stall = lines
        .iter()
        .position(|l| *l == "dispatch-stall, measured, eevdf [ORDER-STARVED]: 1 saturated wakes over the 900us floor; ORDER-STARVED 100%")
        .unwrap_or_else(|| panic!("the verdict with its class: {report}"));
    assert_eq!(
        lines[stall + 1..stall + 3],
        ["  fb-hub: order-starved, passover_picks 2", "  prism-stress on cpu3: held, held_ms 0.5"],
        "the causes montauk ranks first, under the verdict: {report}"
    );
    assert!(lines.contains(&"beside the draw, eevdf: chromium 35%"), "{report}");
    // The longest each thread that ran before the draw held a CPU at a
    // stretch, one montauk named none for by its hold alone, and what the
    // recording could not read said beside what it read.
    let held = "held a CPU longest beside the draw, eevdf: chromium 40.6ms on cpu0, 32.8ms on cpu6 (of the threads that ran before it; 25302 runs read, 565 unread)";
    assert!(lines.contains(&held), "{report}");
    assert!(!lines.iter().any(|l| l.starts_with("held a CPU longest beside the draw, scx_x")), "a draw never recorded read none: {report}");
    let with = |outside: Outside| {
        let mut arms = drawn_arms();
        arms[0].cells[0].draws[0].outside = Some(outside);
        text(&b, &meta(&cells), &arms)
    };
    let quiet = with(Outside { read: 40, ..Outside::default() });
    let none = "held a CPU longest beside the draw, eevdf: none (of the threads that ran before it; 40 runs read, 0 unread)";
    assert!(quiet.lines().any(|l| l == none), "{quiet}");
    let lossy = with(Outside { dropped: 8123, ..Outside::default() });
    let unread = "held a CPU longest beside the draw, eevdf: unread, the recording dropped 8123 events";
    assert!(lossy.lines().any(|l| l == unread), "a dropped switch lengthens a run: {lossy}");
    // A montauk among what ran before the draw is never the draw's recorder,
    // which the header places, and both lines call it another.
    let mut monitored = drawn_arms();
    monitored[0].cells[0].draws[0].beside = vec![("chromium".into(), 34.51), ("montauk".into(), 7.31)];
    monitored[0].cells[0].draws[0].outside =
        Some(Outside { held: vec![Held { comm: "montauk".into(), cpu: 6, longest_ms: 45.02, runs: 12 }], read: 80, ..Outside::default() });
    let monitored = text(&b, &meta(&cells), &monitored);
    assert!(monitored.lines().any(|l| l == "LOAD ON 3 CPUS, montauk ALONE ON CPU 3"), "{monitored}");
    assert!(monitored.lines().any(|l| l == "beside the draw, eevdf: chromium 35%, another montauk 7%"), "{monitored}");
    let another = "held a CPU longest beside the draw, eevdf: another montauk 45.0ms on cpu6 (of the threads that ran before it; 80 runs read, 0 unread)";
    assert!(monitored.lines().any(|l| l == another), "{monitored}");
    let detail_less = with(Outside::default());
    let no_switch = "held a CPU longest beside the draw, eevdf: unread, the recording holds no switch-in";
    assert!(detail_less.lines().any(|l| l == no_switch), "a draw taken without the per-switch detail says so in the line's place: {detail_less}");
    assert!(!detail_less.contains("eevdf: none (of the threads"), "which is not a draw nothing held a CPU beside: {detail_less}");
    assert!(lines.contains(&"scx_x at 4 cores, c draw: not recorded: montauk exited 1 before it was ready"), "{report}");
    let arms = drawn_arms();
    assert!(arms.iter().all(|a| a.cells[0].held()), "each timed cell held");
    assert!(arms[0].held() && !arms[1].held(), "an arm holds only when its draws do too");
}

#[test]
fn what_a_recording_holds_of_the_readings_served_to_montauk_prints_under_its_draw_a_series_a_row() {
    let b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let serve = |family: &str, labels: &[(&str, &str)], value: f64| Served {
        family: family.into(),
        labels: labels.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        value,
    };
    let said = "SERVED TO montauk OVER THE RECORDING: A _total ITS RISE, ANY OTHER ITS MEAN";
    let plain = text(&b, &meta(&cells), &drawn_arms());
    assert!(!plain.contains("SERVED") && !plain.contains("SERIES"), "no recording holds a served reading, so no table of nothing: {plain}");

    // Two arms of a scheduler that serves, beside EEVDF, whose recording
    // holds none, and an arm montauk never recorded.
    let mut arms = drawn_arms();
    let mut bpf = arms[0].clone();
    bpf.scheduler = "scx_y".into();
    bpf.mode = Some("bpf".into());
    bpf.cells[0].draws[0].served = vec![
        serve("y_kicks_total", &[("strength", "soft")], 18009.0),
        serve("y_kicks_total", &[("strength", "hard")], 72771.0),
        serve("y_kicks_total_declined", &[], 0.0),
        serve("y_dispatches_total", &[], 337866.0),
        serve("y_knob_ns", &[("knob", "batch")], 19999999.0),
    ];
    let mut adaptive = bpf.clone();
    adaptive.mode = Some("adaptive".into());
    adaptive.cells[0].draws[0].served = vec![
        serve("y_dispatches_total", &[], 291905.0),
        serve("y_kicks_total", &[("strength", "hard")], 70114.0),
        serve("y_knob_ns", &[("knob", "batch")], 26041666.7),
        serve("y_regime_share", &[("cpus", "0-5"), ("regime", "mixed")], 0.96875),
        serve("y_wait_ms", &[], 4.86),
        serve("y_wait_ms_ceiling", &[], 6.0),
    ];
    arms.extend([bpf, adaptive]);
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let at = lines.iter().position(|l| *l == said).unwrap_or_else(|| panic!("{report}"));
    let recorded = lines.iter().position(|l| l.starts_with("RECORDED C, ")).unwrap();
    let reading = lines.iter().position(|l| l.starts_with("CPU MAX C, END")).unwrap();
    assert!(recorded < reading && reading < at, "under the draw's own readings: {report}");
    let squeezed: Vec<String> = lines[at + 1..at + 10].iter().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    assert_eq!(
        squeezed,
        [
            // A column an arm whose recording holds any: Not EEVDF's, nor the arm never recorded.
            "SERIES scx_y (bpf) scx_y (adaptive)",
            "y_dispatches_total 337866 291905",
            // A family's series stand together in the order of their labels, ahead of a family whose name only begins with it.
            "y_kicks_total{strength=\"hard\"} 72771 70114",
            "y_kicks_total{strength=\"soft\"} 18009 --",
            "y_kicks_total_declined 0 --",
            "y_knob_ns{knob=\"batch\"} 19999999 26041666.7",
            "y_regime_share{cpus=\"0-5\",regime=\"mixed\"} -- 0.96875",
            "y_wait_ms -- 4.86",
            "y_wait_ms_ceiling -- 6",
        ],
        "a row a series as its provider writes it, a value at its plainest and -- where an arm's recording lacks it: {report}"
    );
    assert!(!lines[at + 10].starts_with("y_"), "nine series and no more: {report}");
    let header = lines[at + 1];
    let row = lines[at + 2];
    assert_eq!(header.len(), row.len(), "the values stand under their arms: {report}");
    assert_eq!(lines.iter().filter(|l| **l == said).count(), 1, "once a draw: {report}");
}

#[test]
fn a_draw_no_arm_recorded_says_so_with_no_table() {
    let b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let mut arms = drawn_arms();
    arms.remove(0);
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("RECORDED C, ")).unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[at + 1], "scx_x: not recorded: montauk exited 1 before it was ready", "no load ran: {report}");
    assert!(!lines.iter().any(|l| l.starts_with("READING") || l.starts_with("LOAD ON")), "no table of nothing: {report}");
}

#[test]
fn a_draw_s_layout_names_montauk_s_cpu_alone_or_pinned_beside_the_load() {
    let b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let layout = |draw: Draw| {
        let mut arms = drawn_arms();
        arms[0].cells[0].draws = vec![draw];
        let report = text(&b, &meta(&cells), &arms);
        let at = report.lines().position(|l| l.starts_with("RECORDED C, ")).unwrap_or_else(|| panic!("{report}"));
        report.lines().nth(at + 1).unwrap_or_default().to_string()
    };
    assert_eq!(layout(Draw { load: 4, pinned: Some(3), ..Draw::default() }), "LOAD ON 4 CPUS, montauk ON CPU 3", "the load's affinity its own");
    assert_eq!(layout(Draw { load: 4, ..Draw::default() }), "LOAD ON 4 CPUS", "montauk where the arm puts it");
}

#[test]
fn the_first_prom_alone_carries_each_recorded_draw() {
    let b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let first = prom(&b, &meta(&cells), &drawn_arms(), 0, 1_800_000_000);
    let lines: Vec<&str> = first.lines().collect();
    let has = |l: &str| assert!(lines.contains(&l), "no {l:?} in:\n{first}");
    has("# HELP prism_t_recorded_p99_us recorded draw: p99 (us)");
    has("prism_t_recorded_p99_us{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 20");
    has("# HELP prism_t_recorded_w99_us recorded draw: wake p99 (us)");
    has("prism_t_recorded_w99_us{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 150");
    has("prism_t_recorded_local_pct{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 76.17");
    has("prism_t_recorded_completeness{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 0.975");
    has("prism_t_recorded_cpu_max_c{scheduler=\"eevdf\",cores=\"4\",cell=\"c\",edge=\"start\"} 50");
    has("# HELP prism_t_recorded whether montauk recorded the cell's draw (1) or not (0)");
    has("prism_t_recorded{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 1");
    has("prism_t_recorded{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 0");
    has("prism_t_held{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 1");
    has("prism_t_survived{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 1");
    let unrecorded: Vec<&&str> = lines.iter().filter(|l| l.contains("scheduler=\"scx_x\"") && l.contains("_recorded")).collect();
    assert_eq!(unrecorded, [&"prism_t_recorded{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 0"], "a draw never recorded says only that");
    let second = prom(&b, &meta(&cells), &drawn_arms(), 1, 1_800_000_000);
    assert!(!second.contains("_recorded"), "a draw counts once:\n{second}");
}

/// How long a run and a recorded draw took stands on the prom of its own
/// iteration where it held: A failed one's seconds say nothing of the next.
#[test]
fn a_prom_says_how_long_each_run_and_draw_that_held_took() {
    let b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let mut arms = drawn_arms();
    for cell in arms.iter_mut().map(|arm| &mut arm.cells[0]) {
        cell.draws[0].took = Some(19.5);
        cell.iterations[0].took = Some(31.048);
        cell.iterations.push(Iteration { failures: vec!["boom".into()], took: Some(600.25), ..Iteration::default() });
    }
    let said = |k: usize| prom(&b, &meta(&cells), &arms, k, 0).lines().filter(|l| l.contains("took_s{")).map(String::from).collect::<Vec<_>>();
    let want = [
        "prism_t_took_s{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 31.048",
        "prism_t_took_s{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 31.048",
        "prism_t_recorded_took_s{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 19.5",
    ];
    assert_eq!(said(0), want, "montauk recorded no draw under the second arm");
    assert!(said(1).is_empty(), "{:?}", said(1));
}

#[test]
fn the_families_a_comparison_holds_to_like_completeness_are_those_the_prom_writes() {
    let mut b = drawn_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let first = prom(&b, &meta(&cells), &drawn_arms(), 0, 1_800_000_000);
    let (completeness, read) = captured(&b, "capture_completeness");
    assert_eq!(completeness.as_deref(), Some("prism_t_recorded_completeness"), "the draw's completeness, from the capture's header");
    assert_eq!(
        read,
        ["prism_t_recorded_w99_us", "prism_t_recorded_local_pct"],
        "what montauk read of the capture; the cell's own reading over the draw and its temperature are no capture's"
    );
    for family in completeness.iter().chain(&read) {
        assert!(first.contains(&format!("{family}{{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"}}")), "the prom writes {family}:\n{first}");
    }
    b.draw_readings.retain(|r| r.capture.is_none());
    assert_eq!(captured(&b, "capture_completeness"), (None, read), "a bench that reads no completeness names none");
}

#[test]
fn a_draw_only_cell_holds_as_its_draw_does_and_reports_it_alone() {
    let mut b = drawn_bench();
    b.cells[0].draw_only = true;
    let cells: Vec<_> = b.cells.iter().collect();
    let mut arms = drawn_arms();
    for c in arms.iter_mut().map(|a| &mut a.cells[0]) {
        c.iterations.clear();
        c.pooled = None;
        c.draw_only = true;
    }
    assert!(arms[0].cells[0].held() && arms[0].held(), "its draw held");
    assert!(!arms[1].cells[0].held(), "montauk recorded nothing, so nothing of it held");
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let at = lines.iter().position(|l| *l == "RECORDED C, 4 CORES").unwrap_or_else(|| panic!("no timed cell to set it apart from: {report}"));
    let head = lines[..at].iter().position(|l| l.starts_with("SCHEDULER")).unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[head].split_whitespace().collect::<Vec<_>>(), ["SCHEDULER", "STATUS"], "no timed reading: {report}");
    assert_eq!(lines[head + 1].split_whitespace().collect::<Vec<_>>(), ["eevdf", "OK"], "{report}");
    assert_eq!(lines[head + 2].split_whitespace().collect::<Vec<_>>(), ["scx_x", "FAILED"], "{report}");
    assert!(lines[at..].iter().any(|l| l.starts_with("P99 ") && l.ends_with("20us")), "its readings are its draw's: {report}");
    let first = prom(&b, &meta(&cells), &arms, 0, 1_800_000_000);
    let lines: Vec<&str> = first.lines().collect();
    for l in [
        "prism_t_held{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 1",
        "prism_t_held{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 0",
        "prism_t_survived{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 1",
    ] {
        assert!(lines.contains(&l), "no {l:?} in:\n{first}");
    }
    assert!(lines.contains(&"prism_t_recorded_p99_us{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 20"), "{first}");
    assert!(!lines.iter().any(|l| l.starts_with("prism_t_p99_us")), "no timed reading:\n{first}");
    let second = prom(&b, &meta(&cells), &arms, 1, 1_800_000_000);
    assert!(!second.contains("_recorded"), "its one draw is the first prom's:\n{second}");
}

#[test]
fn a_draw_only_cell_draws_once_an_iteration_each_draw_in_its_own_prom() {
    let mut b = drawn_bench();
    b.cells[0].draw_only = true;
    let cells: Vec<_> = b.cells.iter().collect();
    let drew = |p99: f64, failures: Vec<String>| Draw {
        load: 3,
        drain: Some(3),
        readings: Some(vec![("p99_us".into(), Value::Num(p99))]),
        failures,
        ..Draw::default()
    };
    let arm = |scheduler: &str, draws: Vec<Draw>| ArmResult {
        scheduler: scheduler.into(),
        cores: 4,
        cells: vec![CellResult { cell: "c".into(), draw_only: true, draws, ..CellResult::default() }],
        ..ArmResult::default()
    };
    let arms = vec![
        arm("eevdf", vec![drew(20.0, Vec::new()), drew(30.0, Vec::new())]),
        arm("scx_x", vec![drew(25.0, Vec::new()), drew(90.0, vec!["boom".into()])]),
    ];
    assert!(arms[0].cells[0].held() && !arms[1].cells[0].held(), "a draw-only cell holds when every draw does");
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let block = |k: usize| {
        let title = format!("RECORDED C, 4 CORES, DRAW {k} OF 2");
        lines.iter().position(|l| *l == title).unwrap_or_else(|| panic!("no {title} in {report}"))
    };
    let (one, two) = (block(1), block(2));
    let p99 = |at: usize| *lines[at..].iter().find(|l| l.starts_with("P99 ")).unwrap_or_else(|| panic!("{report}"));
    assert!(one < two && p99(one).contains("20us") && p99(one).ends_with("25us"), "{report}");
    assert!(p99(two).contains("30us") && p99(two).ends_with("90us"), "each block its draw: {report}");
    assert!(lines.contains(&"scx_x at 4 cores, c draw 2: boom"), "a failure names its draw: {report}");
    for (k, eevdf, scx) in [(0, 20, ("25", 1)), (1, 30, ("90", 0))] {
        let p = prom(&b, &meta(&cells), &arms, k, 1_800_000_000);
        let lines: Vec<&str> = p.lines().collect();
        let has = |l: String| assert!(lines.contains(&l.as_str()), "no {l:?} in prom {k}:\n{p}");
        has(format!("prism_t_recorded_p99_us{{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"}} {eevdf}"));
        has(format!("prism_t_recorded_p99_us{{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"}} {}", scx.0));
        has(format!("prism_t_held{{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"}} {}", scx.1));
        has("prism_t_survived{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 1".to_string());
        assert_eq!(lines.iter().filter(|l| l.starts_with("prism_t_recorded_p99_us{")).count(), 2, "one draw an arm in each: {p}");
    }
    // A draw its arm went in was not lived through, and neither was one the
    // arm was gone ahead of: survived says so where held says only that the
    // draw failed.
    let mut left = arms.clone();
    left[1].cells[0].draws[1].gone = true;
    left[1].ejected = Some("exited 1".into());
    let went = prom(&b, &meta(&cells), &left, 1, 1_800_000_000);
    for l in ["prism_t_survived{scheduler=\"eevdf\",cores=\"4\",cell=\"c\"} 1", "prism_t_survived{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 0"] {
        assert!(went.lines().any(|line| line == l), "no {l:?} in:\n{went}");
    }
    let after = prom(&b, &meta(&cells), &left, 2, 1_800_000_000);
    for l in ["prism_t_held{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 0", "prism_t_survived{scheduler=\"scx_x\",cores=\"4\",cell=\"c\"} 0"] {
        assert!(after.lines().any(|line| line == l), "no {l:?} in:\n{after}");
    }
}

/// Two draw-only cells whose draws read a wake and their capture's
/// completeness, with what follows the readings.
fn compared_bench(comparison: &str) -> Bench {
    let cell = |name: &str, title: &str| {
        format!("[[cell]]\nname = \"{name}\"\ntitle = \"{title}\"\ndraw_only = true\n[cell.trace]\npattern = \"x\"\n[[cell.phase]]\nname = \"p\"\nproc = [{{ run = [\"true\"] }}]\n")
    };
    bench(&format!(
        "name = \"t\"\ntitle = \"T\"\n{}{}[[draw_reading]]\nname = \"w99_us\"\nlabel = \"WAKE2RUN P99\"\nreport = \"sched\"\ngauge = \"g\"\nunit = \"us\"\n\
         [[draw_reading]]\nname = \"completeness\"\nlabel = \"COMPLETE\"\ncapture = \"capture_completeness\"\ndigits = 3\n{comparison}",
        cell("a", "A"),
        cell("b", "B")
    ))
}

const COMPARISON: &str = "[comparison]\nreading = \"w99_us\"\ncompleteness = \"completeness\"\n";

fn compared_draw((wake, kept): (Option<f64>, Option<f64>)) -> Draw {
    Draw { load: 3, traced: vec![("w99_us".into(), wake), ("completeness".into(), kept)], ..Draw::default() }
}

/// An arm at 4 cores whose draw of each cell read a wake and a completeness.
fn compared_arm(scheduler: &str, draws: [(Option<f64>, Option<f64>); 2]) -> ArmResult {
    let cell = |name: &str, read| CellResult { cell: name.into(), draw_only: true, draws: vec![compared_draw(read)], ..CellResult::default() };
    ArmResult { scheduler: scheduler.into(), cores: 4, cells: vec![cell("a", draws[0]), cell("b", draws[1])], ..ArmResult::default() }
}

/// A report's lines, each with its runs of spaces made one.
fn squeezed(report: &str) -> Vec<String> {
    report.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

#[test]
fn a_comparison_leads_a_width_s_cells_each_arm_against_the_field_s_first() {
    let b = compared_bench(COMPARISON);
    let cells: Vec<_> = b.cells.iter().collect();
    let arms = vec![
        compared_arm("eevdf", [(Some(200.0), Some(0.9)), (Some(150.0), Some(0.9))]),
        compared_arm("scx_a", [(Some(100.0), Some(0.8)), (Some(150.0), Some(0.9))]),
        compared_arm("scx_b", [(Some(300.0), Some(0.5)), (Some(90.0), Some(0.3))]),
    ];
    let report = text(&b, &meta(&cells), &arms);
    let lines = squeezed(&report);
    let head = "COMPARISON (WAKE2RUN P99 of each recorded draw, lower the better: each arm against eevdf)";
    let at = lines.iter().position(|l| l == head).unwrap_or_else(|| panic!("{report}"));
    // A faster arm is better and a slower one worse, by how many times; one
    // that read the same is level; and two captures past the check keep
    // their readings and lose what stands between them.
    assert_eq!(
        lines[at - 1..at + 6],
        [
            "",
            head,
            "what an arm stands at against eevdf is said only at like completeness, both captures' known and within 2x; past it that is WITHHELD and both readings stay",
            "DRAW eevdf scx_a scx_b",
            "A 200us 100us 2.0x better 300us 1.5x worse",
            "B 150us 150us level 90us WITHHELD at 90.0% against 30.0%",
            "",
        ],
        "{report}"
    );
    assert!(lines[..at].contains(&"[4 CORES]".to_string()) && at < lines.iter().position(|l| l == "A").expect("the first cell"), "it leads its width's cells: {report}");

    // A completeness no draw read is unknown, and unknown is not like. An
    // arm whose draw montauk did not record reads nothing, the first arm
    // unread leaves the others' readings bare, and so does a zero.
    let mut odd = arms.clone();
    odd[1].cells[0].draws[0].traced[1].1 = None;
    odd[2].cells[0].draws[0].not_recorded = Some("montauk exited 1 before it was ready".into());
    odd[0].cells[1].draws[0].traced[0].1 = None;
    let lines = squeezed(&text(&b, &meta(&cells), &odd));
    assert!(lines.contains(&"A 200us 100us WITHHELD at 90.0% against unknown --".to_string()), "{lines:?}");
    assert!(lines.contains(&"B -- 150us 90us".to_string()), "{lines:?}");
    let mut zero = arms.clone();
    zero[0].cells[0].draws[0].traced[0].1 = Some(0.0);
    assert!(squeezed(&text(&b, &meta(&cells), &zero)).contains(&"A 0us 100us 300us".to_string()));
    let mut theirs = arms.clone();
    theirs[1].cells[0].draws[0].traced[0].1 = Some(0.0);
    assert!(squeezed(&text(&b, &meta(&cells), &theirs)).contains(&"A 200us 0us 300us 1.5x worse".to_string()));

    // A row no arm read is left out, and each of a cell's draws is a row.
    let mut twice = arms.clone();
    for (arm, wake) in twice.iter_mut().zip([None, None, None]) {
        arm.cells[1].draws[0].traced[0].1 = wake;
        arm.cells[0].draws.push(compared_draw((Some(400.0), Some(0.9))));
    }
    let lines = squeezed(&text(&b, &meta(&cells), &twice));
    let at = lines.iter().position(|l| l == head).expect("the comparison");
    assert_eq!(lines[at + 2..at + 6], ["DRAW eevdf scx_a scx_b", "A, DRAW 1 200us 100us 2.0x better 300us 1.5x worse", "A, DRAW 2 400us 400us level 400us level", ""]);

    // An arm short a draw leaves its place in that draw's row.
    let mut short = arms.clone();
    short[0].cells[0].draws.push(compared_draw((Some(400.0), Some(0.9))));
    let lines = squeezed(&text(&b, &meta(&cells), &short));
    assert!(lines.contains(&"A, DRAW 1 200us 100us 2.0x better 300us 1.5x worse".to_string()) && lines.contains(&"A, DRAW 2 400us -- --".to_string()), "{lines:?}");

    // One arm alone has nothing to stand against, and a bench that asks no
    // comparison prints none.
    assert!(!text(&b, &meta(&cells), &arms[..1]).contains("COMPARISON"));
    let plain = compared_bench("");
    let cells: Vec<_> = plain.cells.iter().collect();
    assert!(!text(&plain, &meta(&cells), &arms).contains("COMPARISON"));
}

fn armed_bench() -> Bench {
    bench(
        r#"name = "t"
title = "T"
order = "rotate"
iterations = 2
[arm]
under = ["stress", "{cpus}"]
hold = 45
stop = "SIGTERM"
bound = 30
exit = [0]
head = 2
tail = 1
[arm.scan]
fail = ["BUG:"]
"#,
    )
}

fn armed_arms() -> Vec<ArmResult> {
    let held = Load { after: 0, pid: 10, output: "/x/a.log".into(), ended: "exited 0 (PRISM sent signal 15)".into(), ..Load::default() };
    let failed = Load {
        after: 1,
        pid: 11,
        output: "/x/b.log".into(),
        ended: "ended by signal 15 (PRISM sent signal 15)".into(),
        failures: vec!["it ended by signal 15 (PRISM sent signal 15), and its stop takes exit 0".into(), "its output, line 3: BUG: x".into()],
        flagged: 1,
        head: vec!["one".into(), "two".into()],
        between: 4,
        tail: vec!["last".into()],
    };
    vec![ArmResult { scheduler: "scx_x".into(), cores: 4, loads: vec![held, failed], ..ArmResult::default() }]
}

#[test]
fn an_arm_s_loads_are_its_bench_s_grade_with_the_last_one_s_output() {
    let b = armed_bench();
    assert!(b.cells.is_empty(), "a bench whose [arm] holds each load may run no cell");
    let arms = armed_arms();
    assert!(!arms[0].held(), "a load that failed at its stop fails the arm");
    let report = text(&b, &meta(&[]), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let at = lines.iter().position(|l| *l == "LOADS").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[at + 1], "under stress, held 45s from its start, stopped by SIGTERM, SIGKILL past 30s, exit 0 holds, its output scanned");
    assert_eq!(lines[at + 2].split_whitespace().collect::<Vec<_>>(), ["SCHEDULER", "HELD", "FLAGGED", "LAST", "ENDED"], "{report}");
    assert!(lines[at + 3].starts_with("scx_x ") && lines[at + 3].contains(" 1/2 ") && lines[at + 3].ends_with("ended by signal 15 (PRISM sent signal 15)"));
    let output = lines.iter().position(|l| *l == "scx_x: its own output (/x/b.log)").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(lines[output + 1..output + 5], ["  one", "  two", "  ... 4 more line(s) in the file ...", "  last"]);
    let mut whole = armed_arms();
    whole[0].loads[1].between = 0;
    assert!(!text(&b, &meta(&[]), &whole).contains("more line(s)"), "an output shown whole leaves none out");
    let failures = lines.iter().position(|l| *l == "FAILURES").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(
        lines[failures + 1..failures + 3],
        [
            "scx_x at 4 cores, load 2: it ended by signal 15 (PRISM sent signal 15), and its stop takes exit 0",
            "scx_x at 4 cores, load 2: its output, line 3: BUG: x"
        ]
    );
    let first = prom(&b, &meta(&[]), &arms, 0, 1_800_000_000);
    let second = prom(&b, &meta(&[]), &arms, 1, 1_800_000_000);
    for (prom, held, flagged) in [(&first, 1, 0), (&second, 0, 1)] {
        let lines: Vec<&str> = prom.lines().collect();
        assert!(lines.contains(&format!("prism_t_stop_held{{scheduler=\"scx_x\",cores=\"4\"}} {held}").as_str()), "{prom}");
        assert!(lines.contains(&format!("prism_t_output_flagged{{scheduler=\"scx_x\",cores=\"4\"}} {flagged}").as_str()), "{prom}");
        assert!(!prom.contains("survived"), "no cell: {prom}");
    }
}

#[test]
fn a_bench_with_no_arm_table_shows_no_loads_and_writes_no_stop() {
    let b = the_bench();
    let cells: Vec<_> = b.cells.iter().collect();
    let mut arms = arms();
    arms[0].loads.push(Load { pid: 1, output: "/x/c.log".into(), ended: "exited 0".into(), ..Load::default() });
    let report = text(&b, &meta(&cells), &arms);
    assert!(!report.lines().any(|l| l == "LOADS"), "{report}");
    assert!(!prom(&b, &meta(&cells), &arms, 0, 1_800_000_000).contains("stop_held"));
    arms[0].loads[0].failures.push("the kernel logged at its stop: runnable task stall".into());
    assert!(!arms[0].held(), "a crash at a stop fails any bench's arm");
    let report = text(&b, &meta(&cells), &arms);
    assert!(report.lines().any(|l| l == "eevdf at 2 cores, load 1: the kernel logged at its stop: runnable task stall"), "{report}");
}

#[test]
fn a_workload_reads_its_passes_out_of_its_runs_and_says_when_its_capture_holds_no_failure() {
    let b = bench(include_str!("../../../benches/workload.toml"));
    let cells: Vec<_> = b.cells.iter().collect();
    let ran = |status: i64, out: String| Iteration {
        readings: Some(Vec::new()),
        statuses: BTreeMap::from([("exit_status".to_string(), vec![status])]),
        outputs: vec![out.into()],
        ..Iteration::default()
    };
    let read = |exit: f64, runs: f64, passed: f64, seconds: f64| {
        Some(vec![
            ("exit_status".into(), Value::Num(exit)),
            ("runs".into(), Value::Num(runs)),
            ("passed".into(), Value::Num(passed)),
            ("seconds".into(), Value::Num(seconds)),
        ])
    };
    let arm = |scheduler: &str, ends: [i64; 2], exit: f64, passed: f64| ArmResult {
        scheduler: scheduler.into(),
        cores: 2,
        cells: vec![CellResult {
            cell: "command".into(),
            iterations: vec![ran(ends[0], format!("/tmp/w/{scheduler}-1.out")), ran(ends[1], format!("/tmp/w/{scheduler}-2.out"))],
            pooled: read(exit, 2.0, passed, 1.5),
            draws: vec![Draw {
                load: 2,
                readings: read(0.0, 1.0, 1.0, 2.25),
                statuses: BTreeMap::from([("exit_status".to_string(), vec![0])]),
                outputs: vec![format!("/tmp/w/{scheduler}-draw.out").into()],
                traced: vec![("waits".into(), Some(1200.0)), ("wake2run_p99_ns".into(), Some(35000.0))],
                reports: vec![("THREAD LEDGER".into(), "REPORT thread-ledger\nVERDICT: 3 thread(s)".into())],
                ..Draw::default()
            }],
            ..CellResult::default()
        }],
        ..ArmResult::default()
    };
    let arms = vec![arm("eevdf", [0, 0], 0.0, 2.0), arm("scx_x", [101, 0], 101.0, 1.0)];
    let report = text(&b, &meta(&cells), &arms);
    let lines: Vec<&str> = report.lines().collect();
    let row = |start: &str| *lines.iter().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start} in {report}"));
    let header = row("SCHEDULER");
    assert!(header.contains("EXIT") && header.contains("PASSED") && header.contains("SECONDS"), "{report}");
    assert!(!header.contains("RUNS"), "the runs show as PASSED's n/N alone: {report}");
    assert!(row("eevdf ").contains(" 2/2 "), "{report}");
    assert!(row("scx_x ").contains(" 101 ") && row("scx_x ").contains(" 1/2 "), "{report}");
    let out = lines.iter().position(|l| *l == "OUTPUT").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(
        lines[out + 1..out + 5],
        [
            "eevdf, iteration 1: /tmp/w/eevdf-1.out",
            "eevdf, iteration 2: /tmp/w/eevdf-2.out",
            "scx_x, iteration 1: /tmp/w/scx_x-1.out",
            "scx_x, iteration 2: /tmp/w/scx_x-2.out"
        ],
        "{report}"
    );
    let at = lines.iter().position(|l| l.starts_with("RECORDED COMMAND, 2 CORES")).unwrap_or_else(|| panic!("{report}"));
    let drawn = &lines[at..];
    let row = |start: &str| *drawn.iter().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start} in {report}"));
    assert!(row("PASSED").contains("1/1") && row("SECONDS").contains("2.250s"), "the draw's own status and seconds beside its readings: {report}");
    assert!(row("WAKE2RUN P99").contains("35000ns") && row("WAITS").contains("1200"), "{report}");
    assert!(
        drawn.contains(&"scx_x: The draw's exit_status read 0 where 1 of 2 timed iterations' did not: Its capture holds no failing run"),
        "{report}"
    );
    assert!(!drawn.iter().any(|l| l.starts_with("eevdf: The draw's")), "every timed run passed as the draw did: {report}");
    let mut failing = arms.clone();
    failing[1].cells[0].draws[0].statuses = BTreeMap::from([("exit_status".to_string(), vec![0, 3])]);
    assert!(!text(&b, &meta(&cells), &failing).contains("holds no failing run"), "one of the draw's own processes failed, and its capture holds it");
    assert!(drawn.contains(&"eevdf, draw output: /tmp/w/eevdf-draw.out"), "{report}");
    let ledger = drawn.iter().position(|l| *l == "THREAD LEDGER, scx_x:").unwrap_or_else(|| panic!("{report}"));
    assert_eq!(drawn[ledger + 1..ledger + 3], ["  REPORT thread-ledger", "  VERDICT: 3 thread(s)"], "montauk's text, whole: {report}");
}

#[test]
fn the_profile_prints_each_draw_s_digest_a_failed_one_s_too_and_names_no_process_beside_it() {
    let b = bench(include_str!("../../../benches/profile.toml"));
    let cells: Vec<_> = b.cells.iter().filter(|c| c.name == "storm").collect();
    let arm = |scheduler: &str, draw: Draw, ejected: Option<&str>| ArmResult {
        scheduler: scheduler.into(),
        cores: 12,
        ejected: ejected.map(String::from),
        cells: vec![CellResult { cell: "storm".into(), draw_only: true, draws: vec![draw], ..CellResult::default() }],
        ..ArmResult::default()
    };
    let clean = Draw {
        load: 11,
        drain: Some(11),
        traced: vec![("storm_pct".into(), Some(0.0))],
        reports: vec![("DIGEST".into(), "SCHEDULER STABILITY\n  no ejection -- scheduler ran clean".into())],
        beside: vec![("chromium".into(), 34.51), ("firefox".into(), 12.2), ("steam".into(), 10.0)],
        outside: Some(Outside { held: vec![Held { comm: "chromium".into(), cpu: 3, longest_ms: 21.3, runs: 38 }], read: 900, ..Outside::default() }),
        ..Draw::default()
    };
    let ejected = Draw {
        load: 11,
        drain: Some(11),
        failures: vec!["scx_x the kernel logged: runnable task stall".into()],
        reports: vec![("DIGEST".into(), "SCHEDULER STABILITY\n  EJECTED      scx_x -- \"the kernel logged: runnable task stall\"".into())],
        beside: vec![("chromium".into(), 40.0)],
        ..Draw::default()
    };
    let left = "scx_x the kernel logged: runnable task stall";
    let report = text(&b, &meta(&cells), &[arm("eevdf", clean, None), arm("scx_x", ejected, Some(left))]);
    let lines: Vec<&str> = report.lines().collect();
    let row = |start: &str| *lines.iter().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start} in {report}"));
    assert!(row("eevdf ").ends_with(" OK") && row("scx_x ").ends_with(" EJECTED"), "a draw-only cell is graded by its draw: {report}");
    let at = lines.iter().position(|l| *l == "RECORDED STORM, 12 CORES").unwrap_or_else(|| panic!("a draw-only cell's draw: {report}"));
    let drawn = &lines[at..];
    let digest = |arm: &str| drawn.iter().position(|l| *l == format!("DIGEST, {arm}:")).unwrap_or_else(|| panic!("{arm}'s digest: {report}"));
    assert_eq!(drawn[digest("eevdf") + 1..digest("eevdf") + 3], ["  SCHEDULER STABILITY", "    no ejection -- scheduler ran clean"], "{report}");
    assert_eq!(
        drawn[digest("scx_x") + 2],
        "    EJECTED      scx_x -- \"the kernel logged: runnable task stall\"",
        "the draw its scheduler left prints montauk's digest of it, the evidence: {report}"
    );
    assert!(drawn.contains(&"beside the draw, eevdf: 3 processes, 35%, 12% and 10%"), "{report}");
    assert!(drawn.contains(&"beside the draw, scx_x: 1 process, 40%"), "{report}");
    let held = "held a CPU longest beside the draw, eevdf: 21.3ms on cpu3 (of the threads that ran before it; 900 runs read, 0 unread)";
    assert!(drawn.contains(&held), "its hold and not its name: {report}");
    assert!(["chromium", "firefox", "steam"].iter().all(|n| !report.contains(n)), "no process the user runs is named: {report}");
    assert!(lines.contains(&"scx_x at 12 cores, storm draw: scx_x the kernel logged: runnable task stall"), "{report}");
    assert!(lines.contains(&"scx_x at 12 cores: ejected: scx_x the kernel logged: runnable task stall"), "{report}");
}
