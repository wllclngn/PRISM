mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use prism_bench::stats::{FILES, count_by_first, mean_and_spread, medians};
use prism_bench::{Bench, Iteration, Value, most_disturbed, pool, pool_counted, take_readings};

use common::{as_helper, bench, fixture, one_cell, program, role, write};

/// Every statistic over the series s, the hist at 2, 5 and 20.
fn every_stat() -> Bench {
    bench(&one_cell(
        "hist_edges = [2, 5, 20]",
        r#"[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell.reading]]
name = "count"
of = "s"
stat = "count"
[[cell.reading]]
name = "p50"
of = "s"
stat = "quantile"
q = 0.5
[[cell.reading]]
name = "p90"
of = "s"
stat = "quantile"
q = 0.9
[[cell.reading]]
name = "p999"
of = "s"
stat = "quantile"
q = 0.999
[[cell.reading]]
name = "min"
of = "s"
stat = "min"
[[cell.reading]]
name = "max"
of = "s"
stat = "max"
[[cell.reading]]
name = "mean"
of = "s"
stat = "mean"
pool = "mean"
[[cell.reading]]
name = "sum"
of = "s"
stat = "sum"
[[cell.reading]]
name = "stdev"
of = "s"
stat = "stdev"
[[cell.reading]]
name = "above"
of = "s"
stat = "above"
over = 7
[[cell.reading]]
name = "share"
of = "s"
stat = "share_above"
over = 7
[[cell.reading]]
name = "equal"
of = "s"
stat = "equal"
over = 7
[[cell.reading]]
name = "hist"
of = "s"
stat = "hist"
"#,
    ))
}

fn series(files: &[PathBuf]) -> BTreeMap<String, Vec<PathBuf>> {
    BTreeMap::from([("s".to_string(), files.to_vec())])
}

fn get<'a>(readings: &'a [(String, Value)], name: &str) -> &'a Value {
    &readings.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("no {name}")).1
}

#[test]
fn every_statistic_is_sublimation_s_answer_over_every_file() {
    let b = every_stat();
    let dir = fixture("stats");
    let a = write(&dir, "a.txt", &[1.0, 2.0, 3.0, 4.0, 5.0]);
    let c = write(&dir, "b.txt", &[6.0, 7.0, 8.0, 9.0, 10.0]);
    let r = take_readings(&b.cells[0], &series(&[a, c]), &b.hist_edges).expect("readings").readings;
    let expect = [
        ("count", 10.0),
        ("p50", 5.0),
        ("p90", 9.0),
        ("p999", 10.0),
        ("min", 1.0),
        ("max", 10.0),
        ("mean", 5.5),
        ("sum", 55.0),
        ("stdev", 3.0276503540974917),
        ("above", 3.0),
        ("share", 0.3),
        ("equal", 1.0),
    ];
    for (name, want) in expect {
        assert_eq!(get(&r, name), &Value::Num(want), "{name}");
    }
    let Value::Hist(h) = get(&r, "hist") else { panic!("{:?}", get(&r, "hist")) };
    assert_eq!((h.edges.as_slice(), h.cumulative.as_slice()), (&[2.0, 5.0, 20.0][..], &[2, 5, 10][..]));
    assert_eq!((h.count, h.sum), (10, 55.0));
}

/// The one the case below runs again, under a PATH of its own: The hist of
/// the series file it is handed, and nothing else read.
#[test]
fn helper() {
    match role().as_deref() {
        None => {}
        Some("hist") => {
            let file = PathBuf::from(std::env::var_os("PRISM_TEST_FILE").expect("a series file"));
            let b = bench(&one_cell(
                "hist_edges = [2, 5, 20]",
                "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"true\"], series = \"s\" }]\n[[cell.reading]]\nname = \"hist\"\nof = \"s\"\nstat = \"hist\"\n",
            ));
            let r = take_readings(&b.cells[0], &series(&[file]), &b.hist_edges).expect("readings").readings;
            let Value::Hist(h) = get(&r, "hist") else { panic!("{:?}", get(&r, "hist")) };
            println!("HIST {:?} {} {}", h.cumulative, h.count, h.sum);
        }
        Some(other) => panic!("unknown role {other}"),
    }
}

/// A histogram starts one sublimation, whatever its edges count: A stand-in
/// ahead of it on PATH writes the words of each call and becomes the one
/// behind it.
#[test]
fn a_histogram_is_one_call_of_sublimation_s_whatever_its_edges() {
    let dir = fixture("hist-calls");
    let file = write(&dir, "s.txt", &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
    let calls = dir.join("calls");
    let stand_in = format!("#!/bin/sh\necho \"$*\" >> '{}'\nPATH=\"${{PATH#*:}}\"\nexport PATH\nexec sublimation \"$@\"\n", calls.display());
    program(&dir.join("bin/sublimation"), &stand_in);
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let out = as_helper("hist").env("PATH", path).env("PRISM_TEST_FILE", &file).output().expect("the helper runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.lines().any(|line| line == "HIST [2, 5, 10] 10 55"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    let calls = fs::read_to_string(&calls).expect("the calls the stand-in wrote");
    assert_eq!(calls, format!("histogram --edges 2,5,20 {} --json\n", file.display()), "one call, the histogram's own");
}

#[test]
fn an_empty_series_reads_as_missing_and_an_empty_file_counts_zero() {
    let b = every_stat();
    let r = take_readings(&b.cells[0], &BTreeMap::new(), &b.hist_edges).expect("readings").readings;
    assert!(r.iter().all(|(_, v)| *v == Value::Missing), "{r:?}");
    let empty = write(&fixture("empty"), "e.txt", &[]);
    let r = take_readings(&b.cells[0], &series(&[empty]), &b.hist_edges).expect("readings").readings;
    assert_eq!(get(&r, "count"), &Value::Num(0.0));
    for name in ["p50", "max", "mean", "share", "hist"] {
        assert_eq!(get(&r, name), &Value::Missing, "{name}");
    }
}

#[test]
fn a_count_by_the_first_column_is_sublimation_s_group_count_of_the_lines_a_test_holds() {
    let dir = fixture("count-by");
    let rows = dir.join("pairs.txt");
    std::fs::write(&rows, "0 1 2\n0 2 2\n1 3 1\n0 5 9\n").unwrap();
    let counted = |test: Option<&str>| count_by_first(&rows, test).unwrap();
    let of = |pairs: &[(&str, u64)]| pairs.iter().map(|(k, n)| (k.to_string(), *n)).collect::<BTreeMap<_, _>>();
    assert_eq!(counted(Some("3 > $2")), of(&[("0", 2)]), "the third column above the second");
    assert_eq!(counted(Some("3 < $2")), of(&[("1", 1)]));
    assert_eq!(counted(Some("3 == $2")), of(&[("0", 1)]));
    assert_eq!(counted(None), of(&[("0", 3), ("1", 1)]), "every line");
    let empty = dir.join("lone.txt");
    std::fs::write(&empty, "").unwrap();
    assert!(count_by_first(&empty, None).unwrap().is_empty(), "no line, no key");
}

#[test]
fn each_group_s_median_is_sublimation_s_in_the_groups_own_order() {
    let eleven: Vec<Vec<f64>> = (0..11).map(|at| vec![f64::from(at), f64::from(at) + 0.5, 900.0]).collect();
    assert_eq!(medians(&eleven).unwrap(), (0..11).map(|at| f64::from(at) + 0.5).collect::<Vec<_>>());
    assert_eq!(medians(&[vec![3.25], vec![4.0, 2.0, 1.0, 9.0]]).unwrap(), [3.25, 3.0], "the middle two's mean of an even count");
    assert!(medians(&[]).unwrap().is_empty());
    assert!(medians(&[vec![1.0], Vec::new()]).unwrap_err().ends_with("a group of no value has no median"));
}

#[test]
fn a_mean_and_its_spread_are_sublimation_s_describe_of_one_file() {
    let dir = fixture("mean-and-spread");
    let (mean, spread) = mean_and_spread(&write(&dir, "three.txt", &[7.0, 8.5, 10.0])).unwrap().expect("three values");
    assert_eq!((mean, spread), (8.5, Some(1.5)), "the sample (n-1) standard deviation beside the mean");
    assert_eq!(mean_and_spread(&write(&dir, "one.txt", &[7.0])).unwrap(), Some((7.0, None)), "one value has no spread");
    assert_eq!(mean_and_spread(&write(&dir, "none.txt", &[])).unwrap(), None, "no value has neither");
    std::fs::write(dir.join("text.txt"), "7\nseven\n").unwrap();
    let err = mean_and_spread(&dir.join("text.txt")).expect_err("a line that is no number");
    assert!(err.contains("seven"), "sublimation names the line: {err}");
}

#[test]
fn what_iterations_come_to_beside_their_readings_is_pooled_by_sublimation() {
    let ran = |share: Option<f64>| Iteration { other_work: share, ..Iteration::default() };
    assert_eq!(most_disturbed(&[ran(Some(3.0)), ran(None), ran(Some(12.34)), ran(Some(0.5))]).unwrap(), Some(2));
    assert_eq!(most_disturbed(&[ran(Some(4.0)), ran(Some(4.0)), ran(Some(1.0))]).unwrap(), Some(1), "the last of several that took as much");
    assert_eq!(most_disturbed(&[ran(None), ran(None)]).unwrap(), None, "none read a share");
    assert_eq!(most_disturbed(&[]).unwrap(), None);

    let gave = |series: &str, rose: &[(&str, f64)]| prism_bench::Counted {
        series: series.into(),
        each: "node".into(),
        rose: rose.iter().map(|(value, rise)| (value.to_string(), *rise)).collect(),
        ..Default::default()
    };
    let read = |counted| Iteration { counted, ..Iteration::default() };
    let iterations = [
        read(vec![gave("missed", &[("stream", 2.0), ("Chromium", 1.0)]), gave("late", &[("x", 1.0)])]),
        read(Vec::new()),
        read(vec![gave("missed", &[("Chromium", 4.0), ("new", 0.5)])]),
    ];
    let pooled = pool_counted(&iterations).unwrap();
    let rose = |at: usize| pooled[at].rose.iter().map(|(value, rise)| (value.as_str(), *rise)).collect::<Vec<_>>();
    assert_eq!(pooled.iter().map(|k| (k.series.as_str(), k.each.as_str())).collect::<Vec<_>>(), [("missed", "node"), ("late", "node")], "in the order first named");
    assert_eq!(rose(0), [("Chromium", 5.0), ("stream", 2.0), ("new", 0.5)], "summed under each value, the largest first");
    assert_eq!(rose(1), [("x", 1.0)]);
    assert!(pool_counted(&[read(Vec::new())]).unwrap().is_empty());
}

#[test]
fn a_line_that_is_no_number_fails_its_readings() {
    let b = every_stat();
    let dir = fixture("garbage");
    let bad = dir.join("bad.txt");
    std::fs::write(&bad, "1\nx\n").unwrap();
    let failures = take_readings(&b.cells[0], &series(&[bad]), &b.hist_edges).expect_err("no number");
    assert!(failures.iter().any(|f| f.starts_with("p50: ") && f.contains("no number")), "{failures:?}");
}

#[test]
fn a_series_of_more_files_than_sublimation_takes_reads_as_the_same_values_in_one() {
    let b = every_stat();
    // A value a file, as a burst's copies each write one: The most
    // sublimation's command line takes, one more, and three iterations of a
    // hundred.
    for n in [FILES, FILES + 1, 300] {
        let dir = fixture("many");
        let values: Vec<f64> = (1..=n).map(|k| k as f64).collect();
        let many: Vec<PathBuf> = values.iter().map(|v| write(&dir, &format!("{v}.txt"), &[*v])).collect();
        let one = write(&dir, "all.txt", &values);
        let over_many = take_readings(&b.cells[0], &series(&many), &b.hist_edges).expect("readings").readings;
        let over_one = take_readings(&b.cells[0], &series(&[one]), &b.hist_edges).expect("readings").readings;
        assert_eq!(get(&over_many, "count"), &Value::Num(n as f64), "{n} files");
        assert_eq!(get(&over_many, "p999"), &Value::Num(n as f64), "{n} files");
        assert_eq!(over_many, over_one, "{n} files read as the one that holds their values");
    }
}

#[test]
fn many_files_read_as_one_keep_each_file_s_last_value_apart_and_say_what_did_not_read() {
    let b = every_stat();
    let dir = fixture("many-as-one");
    // No file ends in a newline: Run together, 257 of them would read as one
    // number.
    let mut files: Vec<PathBuf> = (0..=FILES)
        .map(|k| {
            let path = dir.join(format!("{k}.txt"));
            std::fs::write(&path, "12").unwrap();
            path
        })
        .collect();
    let r = take_readings(&b.cells[0], &series(&files), &b.hist_edges).expect("readings").readings;
    let n = (FILES + 1) as f64;
    assert_eq!((get(&r, "count"), get(&r, "max"), get(&r, "sum")), (&Value::Num(n), &Value::Num(12.0), &Value::Num(12.0 * n)));
    // A line that is no number is sublimation's refusal, counted across them.
    std::fs::write(&files[40], "x\n").unwrap();
    let failures = take_readings(&b.cells[0], &series(&files), &b.hist_edges).expect_err("no number");
    let said = failures.iter().find(|f| f.starts_with("p50: ")).unwrap_or_else(|| panic!("{failures:?}"));
    assert!(said.contains("line 41 is no number") && said.ends_with(", its lines those of 257 files in turn") && !said.contains('\n'), "{said}");
    // A file that is gone is named, and nothing is read of the rest.
    files[40] = dir.join("gone.txt");
    let failures = take_readings(&b.cells[0], &series(&files), &b.hist_edges).expect_err("a file gone");
    assert!(failures.iter().all(|f| f.contains("gone.txt: ")), "{failures:?}");
}

#[test]
fn the_pool_reads_every_iteration_that_read_and_no_other() {
    let b = every_stat();
    let dir = fixture("pool");
    let cell = &b.cells[0];
    let held = |name: &str, values: &[f64]| {
        let s = series(&[write(&dir, name, values)]);
        let readings = take_readings(cell, &s, &b.hist_edges).expect("readings").readings;
        Iteration { readings: Some(readings), series: s, ..Iteration::default() }
    };
    let failed = Iteration {
        readings: None,
        failures: vec!["it failed".into()],
        series: series(&[write(&dir, "c.txt", &[100.0])]),
        ..Iteration::default()
    };
    let iterations = [held("a.txt", &[1.0, 2.0, 3.0]), failed, held("b.txt", &[4.0, 5.0, 6.0, 7.0, 8.0])];
    let (pooled, spread) = pool(cell, &iterations, &b.hist_edges, &dir, None).expect("pooled");
    assert_eq!(get(&pooled, "count"), &Value::Num(8.0));
    assert_eq!(get(&pooled, "max"), &Value::Num(8.0));
    assert_eq!(get(&pooled, "mean"), &Value::Num(4.0), "the mean of the iterations' means, 2 and 6");
    assert_eq!(common::values(&dir.join("mean-iterations.txt")), [2.0, 6.0]);
    assert_eq!(spread, [("mean".to_string(), 8.0_f64.sqrt())], "a pooled mean's sample stdev, and no series reading's");
    let (none, spread) = pool(cell, &iterations[1..2], &b.hist_edges, &dir, None).expect("pooled");
    assert!(none.iter().all(|(_, v)| *v == Value::Missing), "{none:?}");
    assert!(spread.is_empty());
    let (one, spread) = pool(cell, &iterations[..1], &b.hist_edges, &dir, None).expect("pooled");
    assert_eq!(get(&one, "mean"), &Value::Num(2.0));
    assert!(spread.is_empty(), "one iteration has no spread: {spread:?}");
    let mut past = held("d.txt", &[9.0, 11.0]);
    past.failures = vec!["max: 11 is over its ceiling of 10".into()];
    assert!(!past.held(), "a reading past its ceiling fails its iteration");
    let (with, spread) = pool(cell, &[held("a.txt", &[1.0, 2.0, 3.0]), past], &b.hist_edges, &dir, None).expect("pooled");
    assert_eq!(get(&with, "count"), &Value::Num(5.0), "an iteration past its gate read, so the pool takes its series");
    assert_eq!(get(&with, "max"), &Value::Num(11.0));
    assert_eq!(get(&with, "mean"), &Value::Num(6.0), "and its mean, 10 beside 2");
    assert_eq!(spread, [("mean".to_string(), 32.0_f64.sqrt())]);
}

/// A frame bench's readings, each derived from a statistic as the Python
/// media bench derived it.
const FRAMES: &str = r#"[[cell.phase]]
name = "p"
proc = [{ run = ["true", "{series:frames}"], summary = ["measured_s", "stutters"] }]
[[cell.reading]]
name = "frames"
of = "frames"
stat = "count"
[[cell.reading]]
name = "measured_s"
of = "measured_s"
stat = "sum"
[[cell.reading]]
name = "fps"
of = "frames"
stat = "count"
per = "measured_s"
[[cell.reading]]
name = "low1"
of = "frames"
stat = "quantile"
q = 0.99
invert = true
scale = 1e9
[[cell.reading]]
name = "low1_avg"
of = "frames"
stat = "tail_mean"
q = 0.99
invert = true
scale = 1e9
[[cell.reading]]
name = "ft_p50"
of = "frames"
stat = "quantile"
q = 0.5
scale = 1e-6
[[cell.reading]]
name = "stutter_pk"
of = "stutters"
stat = "sum"
per = "frames"
scale = 1000
[[cell.reading]]
name = "late_pct"
of = "frames"
stat = "share_above"
over = 7638888.889
scale = 100
[[cell.reading]]
name = "frames_a_stutter"
of = "stutters"
stat = "sum"
per = "frames"
invert = true
scale = 10
[[cell.reading]]
name = "none_late"
of = "frames"
stat = "above"
over = 1e12
[[cell.reading]]
name = "per_nothing"
of = "stutters"
stat = "sum"
per = "none_late"
"#;

#[test]
fn a_derived_reading_is_its_statistic_scaled_over_its_per_or_inverted() {
    let b = bench(&one_cell("", FRAMES));
    let dir = fixture("derived");
    let ms = 1_000_000.0;
    let mut times: Vec<f64> = (0..98).map(|i| 6.0 * ms + f64::from(i)).collect();
    times.extend([8.0 * ms, 10.0 * ms]);
    let s = BTreeMap::from([
        ("frames".to_string(), vec![write(&dir, "frames.txt", &times)]),
        ("measured_s".to_string(), vec![write(&dir, "measured_s.txt", &[0.5])]),
        ("stutters".to_string(), vec![write(&dir, "stutters.txt", &[3.0])]),
    ]);
    let r = take_readings(&b.cells[0], &s, &b.hist_edges).expect("readings").readings;
    let num = |name: &str| get(&r, name).num().unwrap_or_else(|| panic!("{name}: {:?}", get(&r, name)));
    let near = |name: &str, want: f64| assert!((num(name) - want).abs() <= want.abs() * 1e-12, "{name}: {} against {want}", num(name));
    assert_eq!(num("fps"), 200.0, "frames over the seconds measured");
    assert_eq!(num("low1"), 1e9 / (8.0 * ms), "the p99 frame time as frames a second, one division as 1e9 / p99");
    assert_eq!(num("low1_avg"), 1e9 / (9.0 * ms), "the mean of the frames at or past the p99, as frames a second");
    near("ft_p50", 6.000049);
    assert_eq!(num("stutter_pk"), 30.0, "stutters a thousand frames, 1000 * 3 / 100");
    near("late_pct", 2.0);
    near("frames_a_stutter", 10.0 * 100.0 / 3.0);
    assert_eq!(get(&r, "per_nothing"), &Value::Missing, "a value over zero is missing");
}

/// One series counted and its longest value read, the count held to a floor
/// spelled as `floor`.
fn floored(floor: &str) -> Bench {
    bench(&one_cell(
        "",
        &format!(
            r#"[[cell.phase]]
name = "p"
proc = [{{ run = ["true"], series = "frames" }}]
[[cell.reading]]
name = "frames"
of = "frames"
stat = "count"
{floor}
[[cell.reading]]
name = "longest"
of = "frames"
stat = "max"
"#
        ),
    ))
}

#[test]
fn a_reading_under_its_floor_fails_the_iteration_which_keeps_what_it_read() {
    let b = floored("at_least = 3");
    let dir = fixture("floor");
    let cell = &b.cells[0];
    let frames = |name: &str, values: &[f64]| BTreeMap::from([("frames".to_string(), vec![write(&dir, name, values)])]);
    let at = take_readings(cell, &frames("three.txt", &[1.0, 2.0, 3.0]), &b.hist_edges).expect("at its floor");
    assert_eq!(get(&at.readings, "frames"), &Value::Num(3.0));
    assert!(at.past.is_empty(), "a reading at its floor stands: {:?}", at.past);
    let under = take_readings(cell, &frames("two.txt", &[1.0, 2.0]), &b.hist_edges).expect("what it read");
    assert_eq!(under.past, ["frames: 2 is under its floor of 3"]);
    assert_eq!(get(&under.readings, "frames"), &Value::Num(2.0), "the reading under its floor stays beside its failure");
    assert_eq!(get(&under.readings, "longest"), &Value::Num(2.0), "and so does every other the iteration took");
    let nothing = take_readings(cell, &BTreeMap::new(), &b.hist_edges).expect("what it read");
    assert_eq!(nothing.past, ["frames: read nothing, and its floor is 3"]);
    assert!(nothing.readings.iter().all(|(_, v)| *v == Value::Missing), "{:?}", nothing.readings);
}

#[test]
fn a_reading_at_its_ceiling_stands_and_one_over_it_fails_the_iteration() {
    let b = floored("at_most = 3");
    let dir = fixture("ceiling");
    let past = |name: &str, values: &[f64]| {
        let frames = BTreeMap::from([("frames".to_string(), vec![write(&dir, name, values)])]);
        take_readings(&b.cells[0], &frames, &b.hist_edges).expect("what it read").past
    };
    assert_eq!(past("three.txt", &[1.0, 2.0, 3.0]), Vec::<String>::new());
    assert_eq!(past("four.txt", &[1.0, 2.0, 3.0, 4.0]), ["frames: 4 is over its ceiling of 3"]);
}

#[test]
fn a_reading_that_voids_its_run_keeps_nothing_past_its_floor() {
    let b = floored("at_least = 3\nvoid = true");
    let dir = fixture("void");
    let cell = &b.cells[0];
    let frames = |name: &str, values: &[f64]| BTreeMap::from([("frames".to_string(), vec![write(&dir, name, values)])]);
    let at = take_readings(cell, &frames("three.txt", &[1.0, 2.0, 3.0]), &b.hist_edges).expect("at its floor");
    assert_eq!((get(&at.readings, "frames"), at.past.len()), (&Value::Num(3.0), 0));
    let under = take_readings(cell, &frames("two.txt", &[1.0, 2.0]), &b.hist_edges).expect_err("a run of too few frames is discarded");
    assert_eq!(under, ["frames: 2 is under its floor of 3"]);
    let nothing = take_readings(cell, &BTreeMap::new(), &b.hist_edges).expect_err("read nothing");
    assert_eq!(nothing, ["frames: read nothing, and its floor is 3"]);
}

#[test]
fn a_reading_past_its_gate_is_said_in_its_own_digits_and_unit() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "sym" }, { run = ["true"], series = "asym" }]
[[cell.reading]]
name = "sym_p99_us"
of = "sym"
stat = "max"
unit = "us"
at_least = 200
[[cell.reading]]
name = "ratio"
of = "asym"
stat = "max"
per = "sym_p99_us"
at_most = 5
unit = "x"
digits = 2
"#,
    ));
    let dir = fixture("said");
    let s = BTreeMap::from([
        ("sym".to_string(), vec![write(&dir, "sym.txt", &[127.0])]),
        ("asym".to_string(), vec![write(&dir, "asym.txt", &[893.0])]),
    ]);
    let taken = take_readings(&b.cells[0], &s, &b.hist_edges).expect("what it read");
    assert_eq!(taken.past, ["sym_p99_us: 127us is under its floor of 200us", "ratio: 7.03x is over its ceiling of 5x"]);
    assert_eq!(get(&taken.readings, "ratio"), &Value::Num(893.0 / 127.0), "the reading keeps every digit it read");
    let nothing = take_readings(&b.cells[0], &BTreeMap::new(), &b.hist_edges).expect("what it read");
    assert_eq!(nothing.past, ["sym_p99_us: read nothing, and its floor is 200us", "ratio: read nothing, and its ceiling is 5x"]);
}

#[test]
fn a_fork_thread_run_reads_each_counter_montauk_kept_and_with_no_pmu_keeps_its_time_alone() {
    let b = bench(include_str!("../../../benches/fork_thread.toml"));
    let dir = fixture("pmu");
    let mut s = BTreeMap::from([("elapsed".to_string(), vec![write(&dir, "elapsed.txt", &[1_234_000.0])])]);
    for cell in &b.cells {
        let r = take_readings(cell, &s, &b.hist_edges).expect("a run montauk counted nothing of fails nothing").readings;
        assert!((get(&r, "seconds").num().expect("its time") - 1.234).abs() < 1e-12, "{:?}", get(&r, "seconds"));
        for name in ["cycles", "instructions", "ipc", "cache_misses", "cpu_migrations", "context_switches"] {
            assert_eq!(get(&r, name), &Value::Missing, "{}: no PMU, no {name}", cell.name);
        }
    }
    let rises = [("cycles", 9.0e10), ("instructions", 4.5e10), ("cache_misses", 3.0e9), ("migrations", 6.0e5), ("switches", 8.0e6)];
    for (series, rise) in rises {
        s.insert(series.to_string(), vec![write(&dir, &format!("{series}.txt"), &[rise])]);
    }
    let r = take_readings(&b.cells[0], &s, &b.hist_edges).expect("readings").readings;
    let read: Vec<f64> =
        ["cycles", "instructions", "ipc", "cache_misses", "cpu_migrations", "context_switches"].iter().map(|n| get(&r, n).num().unwrap()).collect();
    assert_eq!(read, [9.0e10, 4.5e10, 0.5, 3.0e9, 6.0e5, 8.0e6], "each counter's rise over the run, and instructions over cycles");
}

#[test]
fn a_power_run_reads_its_energy_over_the_wall_and_a_paced_one_per_frame_beside_its_late_share_and_1_percent_low() {
    let b = bench(include_str!("../../../benches/power.toml"));
    let dir = fixture("power");
    let cell = |name: &str| b.cells.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no {name}"));
    let run = |name: &str, wall: f64, joules: f64, frames: &[f64]| {
        let mut s = BTreeMap::from([
            ("wall_s".to_string(), vec![write(&dir, &format!("{name}-wall_s.txt"), &[wall])]),
            ("energy".to_string(), vec![write(&dir, &format!("{name}-energy.txt"), &[joules])]),
            ("temp".to_string(), vec![write(&dir, &format!("{name}-temp.txt"), &[71.25])]),
        ]);
        if !frames.is_empty() {
            s.insert("frames".to_string(), vec![write(&dir, &format!("{name}-frames.txt"), frames)]);
        }
        s
    };
    let near = |got: &Value, want: f64, what: &str| {
        let got = got.num().unwrap_or_else(|| panic!("{what}: {got:?}"));
        assert!((got - want).abs() <= want.abs() * 1e-12, "{what}: {got} against {want}");
    };
    let names = |r: &[(String, Value)]| r.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(" ");

    let recorded: Vec<&str> = b.cells.iter().filter(|c| c.trace.is_some()).map(|c| c.name.as_str()).collect();
    assert_eq!(recorded, ["idle_floor"], "what a recording costs is in the energy of a box that works");

    let idle = take_readings(cell("idle_floor"), &run("idle", 30.05, 300.5, &[]), &b.hist_edges).expect("readings").readings;
    assert_eq!(names(&idle), "wall_s j_pkg avg_w pkg_temp");
    near(get(&idle, "avg_w"), 10.0, "the package's energy over the run's wall time");
    near(get(&idle, "pkg_temp"), 71.25, "the hottest sensor's mean over the run");
    let storm = take_readings(cell("messaging"), &run("storm", 15.5, 930.0, &[]), &b.hist_edges).expect("readings").readings;
    assert_eq!(names(&storm), "wall_s j_pkg avg_w pkg_temp j_per_message", "the storm reads no frame");
    near(get(&storm, "j_pkg"), 930.0, "the energy counter's rise");
    near(get(&storm, "avg_w"), 60.0, "the storm's watts");
    near(get(&storm, "j_per_message"), 930.0 / 57.6, "930 J over its 57,600,000 messages, in microjoules");

    // A 144 Hz period is 6,944,444 ns; a frame past 110% of it is late.
    let late = |n: usize, ns: f64| {
        let mut frames = vec![6_944_444.0; 4320 - n];
        frames.resize(4320, ns);
        frames
    };
    let paced = cell("paced");
    let iteration = |name: &str, joules: f64, frames: &[f64]| {
        let s = run(name, 30.2, joules, frames);
        match take_readings(paced, &s, &b.hist_edges) {
            Ok(taken) => Iteration { readings: Some(taken.readings), failures: taken.past, series: s, ..Iteration::default() },
            Err(failures) => Iteration { readings: None, failures, series: s, ..Iteration::default() },
        }
    };
    let first = iteration("paced-1", 930.0, &late(100, 10_000_000.0));
    let r = first.readings.as_ref().expect("it held");
    assert_eq!(names(r), "wall_s j_pkg avg_w pkg_temp frames j_per_frame late_pct low1");
    near(get(r, "frames"), 4320.0, "every frame presented, the warm-up none");
    near(get(r, "j_per_frame"), 930.0 / 4320.0 * 1000.0, "the run's energy per frame, in millijoules");
    near(get(r, "late_pct"), 100.0 * 100.0 / 4320.0, "the hundred frames past 110% of the period");
    near(get(r, "low1"), 100.0, "the p99 frame time, 10 ms, as frames a second");
    let second = iteration("paced-2", 930.0, &late(200, 12_500_000.0));
    let short = iteration("paced-3", 837.0, &[6_944_444.0; 100]);
    assert_eq!(short.failures, ["frames: 100 is under its floor of 300"], "a run under ten frames a second fails");
    assert!(short.readings.is_none(), "and is discarded, as the Python discarded it");
    let (pooled, spread) = pool(paced, &[first, short, second], &b.hist_edges, &dir, None).expect("pooled");
    near(get(&pooled, "late_pct"), 100.0 * 150.0 / 4320.0, "the mean of the runs that held, the short one left out");
    near(get(&pooled, "low1"), 90.0, "the mean of 100 and 80");
    near(get(&pooled, "j_per_frame"), 930.0 / 4320.0 * 1000.0, "the short run's 837 J left out");
    let spread: BTreeMap<String, f64> = spread.into_iter().collect();
    let stdev = |name: &str, want: f64| {
        let got = spread.get(name).copied().unwrap_or_else(|| panic!("no spread of {name}: {spread:?}"));
        assert!((got - want).abs() <= want * 1e-9, "{name}'s spread: {got} against {want}");
    };
    stdev("late_pct", 100.0 * 100.0 / 4320.0 / 2.0_f64.sqrt());
    stdev("low1", 20.0 / 2.0_f64.sqrt());
}
