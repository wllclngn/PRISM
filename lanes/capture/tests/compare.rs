//! The comparison across arms, held to what montauk's comparison answered
//! before it left montauk, over two made sets kept beside those answers:
//! Twelve runs a group, whose sampled p moves with the seed, and twelve
//! versions with a jump in each of two metrics. The rows are montauk's own
//! over each set, and every statistic is the sublimation PATH finds.

#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::cmp::Ordering::{Equal, Less};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{fixture, program};
use prism_capture::Means;
use prism_capture::compare::{
    Ask, Axis, Cell, Compared, Group, Metric, Pair, Pairs, Row, Scan, by_run, cell_seed, compared, in_version_order, metric_seed, pairs_under, refusal,
    rows, text, trajectories, trajectory_text, version_cmp, without,
};
use serde_json::Value;

/// An executable at `dir`/montauk running `body` under sh.
fn stub(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("montauk");
    program(&path, &format!("#!/bin/sh\n{body}\n"));
    path
}

/// A file kept beside the tests.
fn kept(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/compare").join(name)
}

/// A made set's rows, read through a montauk that answers what montauk
/// answered over the set.
fn made(set: &str) -> Vec<Row> {
    let dir = fixture(set);
    let answer = kept(&format!("{set}.rows.json"));
    let montauk = stub(&dir, &format!("while IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\"; done < '{}'", answer.display()));
    rows(montauk.as_os_str(), &[PathBuf::from(set)], None).unwrap()
}

/// Every number of `c` against the answer montauk's comparison gave, by
/// name: Each group's n, mean, min, max, MCB word and runs, and each pair's.
fn holds(c: &Compared, answer: &str) {
    let old: Value = serde_json::from_str(&fs::read_to_string(kept(&format!("answers/{answer}.json"))).unwrap()).unwrap();
    let metrics = old["population"]["metrics"].as_array().unwrap();
    assert_eq!(c.metrics.len(), metrics.len(), "{answer}: its metrics");
    for (metric, was) in c.metrics.iter().zip(metrics) {
        assert_eq!(metric.metric, was["metric"], "{answer}");
        let cells = was["cells"].as_array().unwrap();
        assert_eq!(metric.cells.len(), cells.len(), "{answer}: {}'s cells", metric.metric);
        for (cell, was) in metric.cells.iter().zip(cells) {
            let at = format!("{answer}: {} [{}]", metric.metric, cell.name());
            assert_eq!(cell.name(), was["cell"], "{at}");
            let groups = was["groups"].as_array().unwrap();
            assert_eq!(cell.groups.len(), groups.len(), "{at}: its groups");
            for (group, was) in cell.groups.iter().zip(groups) {
                let at = format!("{at} {}", group.group);
                assert_eq!(group.group, was["group"], "{at}");
                assert_eq!(Some(group.n), was["n"].as_u64(), "{at}: n");
                assert_eq!(group.mean, was["mean"].as_f64(), "{at}: mean");
                assert_eq!(group.min, was["min"].as_f64(), "{at}: min");
                assert_eq!(group.max, was["max"].as_f64(), "{at}: max");
                assert_eq!(group.mcb.as_deref(), was["mcb"].as_str(), "{at}: mcb");
                let runs: Vec<f64> = was["values"].as_array().unwrap().iter().filter_map(Value::as_f64).collect();
                assert_eq!(group.values, runs, "{at}: its runs, in the order read");
            }
            let pairs = was["pairs"].as_array().unwrap();
            assert_eq!(cell.pairs.len(), pairs.len(), "{at}: its pairs");
            for (pair, was) in cell.pairs.iter().zip(pairs) {
                let at = format!("{at} {} vs {}", pair.a, pair.b);
                assert_eq!((pair.a.as_str(), pair.b.as_str()), (was["a"].as_str().unwrap(), was["b"].as_str().unwrap()), "{at}");
                assert_eq!(pair.cliff, was["cliff"].as_f64(), "{at}: cliff");
                assert_eq!(pair.magnitude.as_deref(), was["magnitude"].as_str(), "{at}: magnitude");
                assert_eq!(pair.mw_p, was["mw_p"].as_f64(), "{at}: mw_p");
                assert_eq!(pair.perm_p, was["perm_p"].as_f64(), "{at}: perm_p");
                assert_eq!(pair.power_n, was["power_n"].as_u64(), "{at}: power_n");
                assert_eq!(Some(pair.power_censored), was["power_censored"].as_bool(), "{at}: power_censored");
            }
        }
    }
    assert_eq!(format!("{}\n", text(c)), fs::read_to_string(kept(&format!("answers/{answer}.txt"))).unwrap(), "{answer}: its text");
}

/// The rows every case here reads are what the box's own montauk answers
/// over the made sets: One that names a row otherwise is seen here, and not
/// in the first comparison of a real pass.
#[test]
fn the_box_s_montauk_answers_the_rows_kept_beside_the_made_sets() {
    for set in ["big", "traj"] {
        let out = Command::new("montauk").args(["--analyze", set, "--rows", "--json"]).current_dir(kept("")).output().expect("montauk is on PATH");
        assert!(out.status.success(), "{set}: {}", String::from_utf8_lossy(&out.stderr));
        let now: Value = serde_json::from_slice(&out.stdout).expect("montauk's rows");
        let then: Value = serde_json::from_str(&fs::read_to_string(kept(&format!("{set}.rows.json"))).unwrap()).unwrap();
        assert!(now["rows"].as_array().is_some_and(|rows| !rows.is_empty()), "{set}");
        assert_eq!(now, then, "{set}");
    }
}

fn label(row: &Row, name: &str) -> Option<String> {
    row.labels.get(name).cloned()
}

#[test]
fn montauk_is_asked_for_its_rows_over_every_path_narrowed_to_a_metric() {
    let dir = fixture("rows");
    let answer = r#"{"schema_version":1,"rows":[{"metric":"prism_t_p99_us","labels":{"cell":"c","scheduler":"a"},"capture":"r","version":"1.0","commit":"abc","kind":"gauge","value":11.5,"scrapes":1,"file":"r-1.prom"},{"metric":"prism_t_p99_us","labels":{"cell":"c","scheduler":"b"},"capture":"r","version":"1.0","commit":"abc","kind":"gauge","value":null,"scrapes":1,"file":"r-1.prom"}]}"#;
    let body = format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}/argv'\nprintf '%s' '{answer}'", dir.display());
    let montauk = stub(&dir, &body);
    let paths = [dir.join("r-1.prom"), dir.join("runs")];
    let read = rows(montauk.as_os_str(), &paths, Some("prism_t_")).unwrap();
    let argv = fs::read_to_string(dir.join("argv")).unwrap();
    assert_eq!(argv, format!("--analyze\n{}\n{}\n--rows\n--metric\nprism_t_\n--json\n", paths[0].display(), paths[1].display()));
    assert_eq!(read.len(), 2);
    assert_eq!((read[0].metric.as_str(), read[0].value, read[0].scrapes), ("prism_t_p99_us", Some(11.5), 1));
    assert_eq!((read[0].capture.as_str(), read[0].version.as_str(), read[0].commit.as_str(), read[0].file.as_str()), ("r", "1.0", "abc", "r-1.prom"));
    assert_eq!(label(&read[0], "scheduler").as_deref(), Some("a"));
    assert_eq!(read[1].value, None, "a value montauk could not write as a number");
    let c = compared(&read, &Ask::by("scheduler")).unwrap();
    let groups: Vec<&str> = c.metrics[0].cells[0].groups.iter().map(|g| g.group.as_str()).collect();
    assert_eq!(groups, ["a"], "a row with no value is in no cell");
    rows(montauk.as_os_str(), &paths[..1], None).unwrap();
    let argv = fs::read_to_string(dir.join("argv")).unwrap();
    assert_eq!(argv, format!("--analyze\n{}\n--rows\n--json\n", paths[0].display()), "every metric, with no --metric");
    let failing = stub(&dir, "echo 'montauk: cannot read r-1.prom' >&2\nexit 1");
    let err = rows(failing.as_os_str(), &paths, None).unwrap_err();
    assert!(err.contains("cannot read r-1.prom"), "{err}");
}

#[test]
fn twelve_runs_a_group_read_as_montauk_s_comparison_answered_them() {
    let rows = made("big");
    let all = Ask { pairs: Some(Pairs::All), ..Ask::by("scheduler") };
    let c = compared(&rows, &all).unwrap();
    holds(&c, "syn-big.scheduler.all");
    assert_eq!((c.files, c.by.as_str(), c.better, c.pairs, c.seed, c.skipped), (12, "scheduler", "lower", "all", 1729, 0));
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);
    let heavy = &c.metrics[0].cells[0];
    assert_eq!(heavy.labels, [("cell", "heavy"), ("commit", "unknown"), ("version", "unknown")].map(|(k, v)| (k.to_string(), v.to_string())));
    assert_eq!(heavy.groups[0].median, Some(96.5), "the median is sublimation's, which montauk's answer did not carry");
    assert!(heavy.games_howell.is_none(), "two groups are one pair");
    let mean = Means {
        metric: "syn_wait_us".into(),
        cell: "cell=heavy commit=unknown version=unknown".into(),
        groups: vec![("eevdf".into(), 97.25), ("other (bpf)".into(), 102.66666666666667)],
    };
    assert_eq!(c.means()[0], mean);
    let higher = compared(&rows, &Ask { higher_better: true, ..all.clone() }).unwrap();
    holds(&higher, "syn-big.scheduler.all.higher");
    assert_eq!(higher.better, "higher");
    let seeded = compared(&rows, &Ask { seed: 2501, ..all.clone() }).unwrap();
    holds(&seeded, "syn-big.scheduler.all.seed2501");
    let sampled = |c: &Compared| c.metrics[0].cells.iter().flat_map(|cell| cell.pairs.iter().map(|p| p.perm_p)).collect::<Vec<_>>();
    assert_ne!(sampled(&c), sampled(&seeded), "the sampled p moves with the seed");
    assert_eq!(sampled(&c), sampled(&compared(&rows, &all).unwrap()), "and stands still on one seed");
}

#[test]
fn twelve_versions_read_in_version_order_as_montauk_s_comparison_answered_them() {
    let rows = made("traj");
    let by = Ask::by("version");
    let adjacent = compared(&rows, &by).unwrap();
    holds(&adjacent, "syn-traj.version.default");
    assert_eq!(adjacent.pairs, "adjacent", "versions compare each with the one before it unless told otherwise");
    let order: Vec<&str> = adjacent.metrics[0].cells[0].groups.iter().map(|g| g.group.as_str()).collect();
    assert_eq!(order, ["1.0.0", "1.1.0", "1.2.0", "1.3.0", "1.4.0", "1.5.0", "1.6.0", "1.7.0", "1.8.0", "1.9.0", "1.10.0", "1.11.0"]);
    let beside = |c: &Compared| c.metrics.iter().flat_map(|m| &m.cells).flat_map(|cell| cell.labels.iter().map(|(k, _)| k.clone())).collect::<Vec<_>>();
    assert!(beside(&adjacent).iter().all(|k| k == "cell"), "neither the axis nor the commit that moves with it is in a cell");
    assert!(!adjacent.ranked(&adjacent.metrics[0].cells[0]), "an axis with an order of its own is not ranked by mean");
    holds(&compared(&rows, &Ask { pairs: Some(Pairs::All), ..by.clone() }).unwrap(), "syn-traj.version.all");
    holds(&compared(&rows, &Ask { pairs: Some(Pairs::All), seed: 2501, ..by.clone() }).unwrap(), "syn-traj.version.all.seed2501");
    holds(&compared(&rows, &Ask { pairs: Some(Pairs::VsBest), ..by.clone() }).unwrap(), "syn-traj.version.vs-best");
    holds(&compared(&rows, &Ask { pairs: Some(Pairs::VsBest), higher_better: true, ..by.clone() }).unwrap(), "syn-traj.version.vs-best.higher");
}

#[test]
fn a_trajectory_reads_each_metric_s_shared_change_point_as_montauk_s_answered_it() {
    let rows = made("traj");
    let by = Ask::by("version");
    let scanned = |ask: &Ask, scan: &Scan, answer: &str| {
        let t = trajectories(&rows, ask, scan).unwrap();
        assert_eq!(format!("{}\n", trajectory_text(&t)), fs::read_to_string(kept(&format!("answers/{answer}.txt"))).unwrap(), "{answer}");
        t
    };
    let t = scanned(&by, &Scan::default(), "syn-traj.trajectory");
    assert_eq!((t.files, t.by.as_str(), t.seed, t.skipped), (36, "version", 1729, 0));
    let latency = &t.metrics[0];
    assert_eq!((latency.metric.as_str(), latency.trajectory.segments.len(), latency.trajectory.cells), ("syn_latency_us", 12, 4));
    assert_eq!(latency.trajectory.shape, None, "a shape is one cell's alone");
    let jump = &latency.trajectory.jumps[0];
    assert_eq!((jump.from.as_str(), jump.to.as_str(), jump.cells_moved, jump.cells_total), ("1.5.0", "1.6.0", 3, 4));
    assert_eq!((jump.top[0].cell.as_str(), &jump.top[0].labels), ("cell=a", &vec![("cell".to_string(), "a".to_string())]));
    scanned(&Ask { seed: 2501, ..by.clone() }, &Scan::default(), "syn-traj.trajectory.seed2501");
    scanned(&by, &Scan { perms: Some(1999), ..Scan::default() }, "syn-traj.trajectory.perms1999");
    scanned(&by, &Scan { alpha: Some("0.01".into()), ..Scan::default() }, "syn-traj.trajectory.alpha01");
    scanned(&by, &Scan { min_effect: Some("0.5".into()), ..Scan::default() }, "syn-traj.trajectory.effect05");
    scanned(&Ask { higher_better: true, ..by.clone() }, &Scan::default(), "syn-traj.trajectory.higher");
    let one: Vec<Row> = rows.iter().filter(|r| r.version == "1.4.0").cloned().collect();
    assert!(trajectories(&one, &by, &Scan::default()).unwrap().metrics.is_empty(), "one version has nothing to scan along");
}

#[test]
fn versions_stand_by_their_numbers_and_a_pre_release_before_its_release() {
    assert_eq!(version_cmp("1.9.0", "1.10.0"), Less, "two runs of digits compare as integers");
    assert_eq!(version_cmp("1.02", "1.2"), Equal);
    assert_eq!(version_cmp("v1.2", "1.2"), Equal, "one leading v aside");
    assert_eq!(version_cmp("9.1.0-dirty", "9.1.0"), Less, "the longer sorts first when it goes on with a -");
    assert_eq!(version_cmp("9.1.0~rc1", "9.1.0"), Less);
    assert_eq!(version_cmp("9.1.0a", "9.1.0"), Less);
    assert_eq!(version_cmp("1.2", "1.2.1"), Less, "and the shorter otherwise");
    assert_eq!(version_cmp("1.2.0", "1.2.x"), Less, "a digit sorts before any other byte");
    let given = ["1.10.0", "9.1.0", "unknown", "1.9.0", "v1.2", "9.1.0-dirty", "1.2.1", "1.2"].map(String::from).to_vec();
    assert_eq!(in_version_order(given), ["1.2", "v1.2", "1.2.1", "1.9.0", "1.10.0", "9.1.0-dirty", "9.1.0", "unknown"], "ties in byte order");
}

#[test]
fn a_seed_is_the_fnv_of_the_seed_given_the_metric_and_then_the_cell() {
    assert_eq!(metric_seed(1729, "syn_latency_us"), 588668622604405736);
    assert_eq!(cell_seed(1729, "syn_wait_us", "cell=heavy,commit=unknown,version=unknown"), 14530419964257398841);
    assert_eq!(cell_seed(2501, "syn_wait_us", "cell=heavy,commit=unknown,version=unknown"), 10254771122882430797);
    assert_eq!(cell_seed(1729, "m", ""), 3553719394445016030, "a cell with no label beside the axis");
}

#[test]
fn one_group_alone_answers_its_numbers_and_no_comparison() {
    let rows: Vec<Row> = made("big").into_iter().filter(|r| label(r, "scheduler").as_deref() == Some("eevdf")).collect();
    let c = compared(&rows, &Ask::by("scheduler")).unwrap();
    let heavy = &c.metrics[0].cells[0];
    assert_eq!(heavy.groups.len(), 1);
    assert_eq!((heavy.groups[0].n, heavy.groups[0].mean, heavy.groups[0].mcb.as_deref()), (12, Some(97.25), None));
    assert!(heavy.pairs.is_empty() && heavy.games_howell.is_none());
    assert!(text(&c).contains("\n  [cell=heavy commit=unknown version=unknown]\n    only eevdf [N=12]: mean 97.25 (92..105), no comparison\n"), "{}", text(&c));
    assert!(c.warnings.is_empty(), "one group is no comparison to warn of: {:?}", c.warnings);
}

#[test]
fn any_label_s_name_or_the_capture_is_an_axis_and_a_series_without_it_is_left_out() {
    let rows = made("big");
    let by_cell = compared(&rows, &Ask::by("cell")).unwrap();
    let first = &by_cell.metrics[0].cells[0];
    assert_eq!(first.name(), "commit=unknown scheduler=eevdf version=unknown");
    assert_eq!(first.groups.iter().map(|g| (g.group.as_str(), g.n)).collect::<Vec<_>>(), [("heavy", 12), ("light", 12)]);
    let by_capture = compared(&rows[..8], &Ask::by("capture")).unwrap();
    assert_eq!(by_capture.pairs, "adjacent", "captures read in their own order, as versions do");
    let captures: Vec<&str> = by_capture.metrics[0].cells[0].groups.iter().map(|g| g.group.as_str()).collect();
    assert_eq!(captures, ["syn-big-01", "syn-big-02"]);
    let none = compared(&rows, &Ask::by("backend")).unwrap();
    assert_eq!((none.skipped, none.metrics.len(), none.files), (48, 0, 12), "no series carries a backend");
    let bare: Vec<Row> = rows[..4].iter().cloned().map(|r| Row { labels: [("scheduler".to_string(), label(&r, "scheduler").unwrap())].into(), ..r }).collect();
    let bare = compared(&bare[2..], &Ask { drop: vec!["version".into(), "commit".into()], ..Ask::by("scheduler") }).unwrap();
    assert_eq!(bare.metrics[0].cells[0].name(), "(no labels)", "a series with no label beside the axis is its metric's one cell");
    assert!(bare.metrics[0].cells[0].labels.is_empty());
}

#[test]
fn three_groups_with_no_order_of_their_own_are_ranked_by_mean() {
    let mut rows = made("big");
    for row in rows.iter_mut().filter(|r| r.file.as_str() > "big/syn-big-06.prom" && label(r, "scheduler").as_deref() == Some("other (bpf)")) {
        row.labels.insert("scheduler".into(), "third".into());
        row.value = row.value.map(|v| v + 40.0);
    }
    let c = compared(&rows, &Ask::by("scheduler")).unwrap();
    let heavy = &c.metrics[0].cells[0];
    assert_eq!(heavy.groups.iter().map(|g| (g.group.as_str(), g.n)).collect::<Vec<_>>(), [("eevdf", 12), ("other (bpf)", 6), ("third", 6)]);
    assert!(c.ranked(heavy));
    assert_eq!(heavy.rank(), ["third", "other (bpf)", "eevdf"], "the largest mean first");
    assert_eq!(heavy.pairs.len(), 3, "every pair unless told otherwise");
    assert_eq!(heavy.games_howell.as_ref().map(Vec::len), Some(3), "Games-Howell's p from three groups up");
    let said = text(&c);
    assert!(said.contains("    rank by mean, largest first:\n      third        "), "{said}");
}

#[test]
fn named_groups_take_their_rows_by_file_and_a_name_given_again_adds_a_run() {
    let rows = made("big");
    let named = |groups: &[(&str, &[&str])]| {
        let groups = groups.iter().map(|(name, files)| (name.to_string(), files.iter().map(PathBuf::from).collect())).collect();
        Ask { axis: Axis::Group(groups), ..Ask::by("scheduler") }
    };
    let ask = named(&[("b", &["big/syn-big-01.prom", "big/syn-big-02.prom"]), ("a", &["big/syn-big-03.prom"])]);
    let c = compared(&rows, &ask).unwrap();
    assert_eq!((c.by.as_str(), c.pairs, c.skipped), ("group", "all", 36), "the nine files in no group are left out");
    let cell = c.metrics[0].cells.iter().find(|cell| cell.name() == "cell=heavy commit=unknown scheduler=eevdf version=unknown").expect("the scheduler is beside the axis");
    let groups: Vec<(&str, &[f64])> = cell.groups.iter().map(|g| (g.group.as_str(), g.values.as_slice())).collect();
    assert_eq!(groups, [("a", &[103.0][..]), ("b", &[98.0, 105.0][..])], "groups in byte order, a group's runs in the order read");
    assert_eq!(c.warnings.len(), 1, "{:?}", c.warnings);
    assert!(c.warnings[0].starts_with("group value(s) one run backs: a. "), "{}", c.warnings[0]);
    let whole = compared(&rows, &named(&[("all", &["big"])])).unwrap();
    assert_eq!((whole.skipped, whole.metrics[0].cells[0].groups[0].n), (0, 12), "a directory names every file under it");
    let twice = refusal(&rows, &named(&[("a", &["big"]), ("b", &["big/syn-big-01.prom"])])).expect("one file in two groups");
    assert!(twice.contains("big/syn-big-01.prom is in two groups, a and b"), "{twice}");
}

#[test]
fn the_pairs_under_a_p_are_a_table_s_rows_the_lowest_p_first() {
    let ask = Ask { drop: vec!["version".into(), "commit".into()], pairs: Some(Pairs::All), ..Ask::by("scheduler") };
    let c = compared(&made("big"), &ask).unwrap();
    let heavy = ["syn_wait_us{cell=heavy}", "eevdf vs other (bpf)", "97.25", "102.667", "-0.60", "large", "0.0125"].map(String::from);
    let light = ["syn_wait_us{cell=light}", "eevdf vs other (bpf)", "100.417", "104.167", "-0.38", "medium", "0.1249"].map(String::from);
    assert_eq!(pairs_under(&c, 0.05), std::slice::from_ref(&heavy));
    assert_eq!(pairs_under(&c, 0.2), [heavy, light]);
    assert!(pairs_under(&c, 0.0124).is_empty(), "a p is under the bound or it is not listed");

    // A series with no label beside the axis is named by its metric alone, a
    // pair the comparison gave no p is left out, and one p keeps the
    // comparison's own order.
    let group = |name: &str, mean: f64| Group { group: name.into(), n: 4, mean: Some(mean), ..Group::default() };
    let pair = |a: &str, b: &str, p: Option<f64>| Pair { a: a.into(), b: b.into(), cliff: Some(1.0), magnitude: None, perm_p: p, ..Pair::default() };
    let cell = |labels: &[(&str, &str)], pairs: Vec<Pair>| Cell {
        labels: labels.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        groups: vec![group("a", 2.0), group("b", 1.0), group("c", 0.5)],
        pairs,
        games_howell: None,
    };
    let made = Compared {
        metrics: vec![
            Metric { metric: "late".into(), cells: vec![cell(&[("core", "1"), ("op", "read")], vec![pair("a", "b", Some(0.03)), pair("a", "c", None)])] },
            Metric { metric: "bare".into(), cells: vec![cell(&[], vec![pair("a", "c", Some(0.01)), pair("b", "c", Some(0.03))])] },
        ],
        ..Compared::default()
    };
    let row = |series: &str, pair: &str, a: &str, b: &str, p: &str| [series, pair, a, b, "+1.00", "-", p].map(String::from);
    let want = [row("bare", "a vs c", "2", "0.5", "0.0100"), row("late{core=1 op=read}", "a vs b", "2", "1", "0.0300"), row("bare", "b vs c", "1", "0.5", "0.0300")];
    assert_eq!(pairs_under(&made, 0.05), want);
}

#[test]
fn a_word_names_the_pairs_that_give_it_and_no_other_word_names_any() {
    for pairs in [Pairs::All, Pairs::Adjacent, Pairs::VsBest] {
        assert_eq!(Pairs::named(pairs.word()), Some(pairs));
    }
    assert_eq!(Pairs::named("best"), None);
}

/// A number prints as C's %g has it: Past its digits, and under a
/// ten-thousandth, by its power of ten.
#[test]
fn a_number_past_its_digits_or_far_under_one_is_written_by_its_power_of_ten() {
    let shown = |mean: f64| {
        let group = |name: &str, mean: f64| Group { group: name.into(), n: 4, mean: Some(mean), ..Group::default() };
        let pair = Pair { a: "a".into(), b: "b".into(), perm_p: Some(0.01), ..Pair::default() };
        let cell = Cell { labels: Default::default(), groups: vec![group("a", mean), group("b", 1.0)], pairs: vec![pair], games_howell: None };
        let made = Compared { metrics: vec![Metric { metric: "m".into(), cells: vec![cell] }], ..Compared::default() };
        pairs_under(&made, 0.05)[0][2].clone()
    };
    let read = [0.0, 0.00001234, 0.0001234, 1.0, 123456.0, 1234567.0, 1.5e9].map(shown);
    assert_eq!(read, ["0", "1.234e-05", "0.0001234", "1", "123456", "1.23457e+06", "1.5e+09"]);
}

#[test]
fn a_series_a_label_of_one_boot_keys_is_left_out_and_counted_once() {
    let row = |metric: &str, labels: &[(&str, &str)], capture: &str| Row {
        metric: metric.into(),
        labels: labels.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        capture: capture.into(),
        value: Some(1.0),
        ..Row::default()
    };
    let rows = vec![
        row("ctx_total", &[], "a"),
        row("proc_cpu", &[("cmd", "load"), ("pid", "140")], "a"),
        row("proc_cpu", &[("cmd", "load"), ("pid", "140")], "b"),
        row("proc_cpu", &[("cmd", "load"), ("pid", "144")], "b"),
        row("thread_moves", &[("tid", "140")], "a"),
        row("busy", &[("core", "0")], "b"),
    ];
    // A series is its metric and labels, whatever runs hold it: Two pids of
    // one metric are two, and one pid in two runs is one.
    let (kept, left_out) = without(rows.clone(), &["pid", "tid"]);
    assert_eq!(kept, [rows[0].clone(), rows[5].clone()]);
    assert_eq!(left_out, 3);
    assert_eq!(without(rows.clone(), &[]), (rows.clone(), 0));
    assert_eq!(without(rows.clone(), &["core"]), (rows[..5].to_vec(), 1));
}

#[test]
fn a_run_counts_once_so_a_label_left_out_may_not_fold_two_of_its_series() {
    let rows = made("big");
    let folded = Ask { drop: vec!["cell".into()], ..Ask::by("scheduler") };
    let why = refusal(&rows, &folded).expect("heavy and light of one run would both count");
    assert!(why.contains("syn_wait_us [commit=unknown version=unknown] holds two rows of one run under scheduler eevdf (big/syn-big-01.prom)"), "{why}");
    assert_eq!(compared(&rows, &folded).unwrap_err(), why);
    let axis = refusal(&rows, &Ask { drop: vec!["scheduler".into()], ..Ask::by("scheduler") }).expect("the axis is not a label to leave out");
    assert!(axis.contains("--drop-label scheduler leaves out the axis itself"), "{axis}");
    assert_eq!(refusal(&rows, &Ask { drop: vec!["version".into(), "commit".into()], ..Ask::by("scheduler") }), None);
}

#[test]
fn two_builds_share_no_cell_until_version_and_commit_leave_it() {
    let mut rows = made("big");
    rows.truncate(8);
    for row in &mut rows {
        let second = row.file.ends_with("02.prom");
        row.version = if second { "2.0" } else { "1.0" }.into();
        row.commit = if second { "bbb" } else { "aaa" }.into();
    }
    let axis = Axis::Group(vec![("before".into(), vec!["big/syn-big-01.prom".into()]), ("after".into(), vec!["big/syn-big-02.prom".into()])]);
    let split = compared(&rows, &Ask { axis: axis.clone(), ..Ask::by("scheduler") }).unwrap();
    assert!(split.metrics[0].cells.iter().all(|cell| cell.groups.len() == 1), "each build's cells are its own");
    assert_eq!(
        split.warnings,
        [
            "group value(s) one run backs: after, before. A run is what a comparison resamples, so a p-value says nothing of a group of one: Repeat the run for each",
            "label 'commit' moves with group and keeps 8 of 8 cells in 1 metric(s) to one group value: Where it is each value's own, leave it out with --drop-label commit to compare across it",
            "label 'version' moves with group and keeps 8 of 8 cells in 1 metric(s) to one group value: Where it is each value's own, leave it out with --drop-label version to compare across it",
        ]
    );
    let paired = compared(&rows, &Ask { axis, drop: vec!["version".into(), "commit".into()], ..Ask::by("scheduler") }).unwrap();
    let cell = &paired.metrics[0].cells[0];
    assert_eq!(cell.name(), "cell=heavy scheduler=eevdf");
    assert_eq!(cell.groups.iter().map(|g| (g.group.as_str(), g.mean)).collect::<Vec<_>>(), [("after", Some(105.0)), ("before", Some(98.0))]);
    assert_eq!(paired.warnings.len(), 1, "only the lone runs are left to say: {:?}", paired.warnings);

    // A metric one group alone read has no other value of the axis to be
    // kept from, whatever labels its cells have.
    let mut lone = made("big");
    for row in lone.iter_mut().filter(|row| label(row, "scheduler").as_deref() == Some("eevdf")) {
        row.metric = "syn_other_us".into();
    }
    assert_eq!(compared(&lone, &Ask::by("scheduler")).unwrap().warnings, Vec::<String>::new());

    // A label one group's rows alone carry keeps the two apart as well.
    let mut tagged = made("big");
    for row in tagged.iter_mut().filter(|row| label(row, "scheduler").as_deref() == Some("eevdf")) {
        row.labels.insert("tag".into(), "new".into());
    }
    let said = compared(&tagged, &Ask::by("scheduler")).unwrap().warnings;
    assert_eq!(said, ["label 'tag' moves with scheduler and keeps 4 of 4 cells in 1 metric(s) to one scheduler value: Where it is each value's own, leave it out with --drop-label tag to compare across it"]);
}

#[test]
fn each_run_reads_its_own_value_for_every_cell_and_group() {
    let rows = made("big");
    let runs = by_run(&rows, &Ask::by("scheduler")).unwrap();
    assert_eq!(runs.len(), 12);
    assert_eq!(runs.iter().map(|(file, _)| file.as_str()).take(2).collect::<Vec<_>>(), ["big/syn-big-01.prom", "big/syn-big-02.prom"], "in the order read");
    let cell = |name: &str, eevdf: f64, other: f64| Means {
        metric: "syn_wait_us".into(),
        cell: format!("cell={name} commit=unknown version=unknown"),
        groups: vec![("eevdf".into(), eevdf), ("other (bpf)".into(), other)],
    };
    assert_eq!(runs[0].1, [cell("heavy", 98.0, 101.0), cell("light", 109.0, 101.0)]);
    assert_eq!(runs[1].1, [cell("heavy", 105.0, 110.0), cell("light", 106.0, 95.0)]);
}
