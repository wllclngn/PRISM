mod common;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prism_bench::engine::{expand, fill};
use prism_bench::{Context, Holds, Proc, Value, rest, run_cell, take_readings};
use prism_core::child::Left;

use common::{bench, ctx, fixture, gone, one_cell, values};

/// An arm that holds, and tells of nothing.
struct Stays;

impl Holds for Stays {
    fn left(&mut self) -> Option<String> {
        None
    }

    fn events(&self) -> Vec<BorrowedFd<'_>> {
        Vec::new()
    }

    fn ask(&self, wait: Duration) -> Duration {
        wait
    }
}

/// An arm that has left, and how many times it was asked.
struct Gone(&'static str, usize);

impl Holds for Gone {
    fn left(&mut self) -> Option<String> {
        self.1 += 1;
        Some(self.0.to_string())
    }

    fn events(&self) -> Vec<BorrowedFd<'_>> {
        Vec::new()
    }

    fn ask(&self, wait: Duration) -> Duration {
        wait
    }
}

/// An arm that leaves as a byte is written to its other end, and tells of it
/// through the descriptor it lends: The instant it was first asked and found
/// gone, and how many times it was asked.
struct Told {
    told: UnixStream,
    seen: Option<Instant>,
    asked: usize,
}

impl Told {
    /// The arm and its other end.
    fn pair() -> (Told, UnixStream) {
        let (told, tells) = UnixStream::pair().unwrap();
        told.set_nonblocking(true).unwrap();
        (Told { told, seen: None, asked: 0 }, tells)
    }
}

impl Holds for Told {
    fn left(&mut self) -> Option<String> {
        self.asked += 1;
        let mut byte = [0u8; 1];
        if self.seen.is_none() && matches!(self.told.read(&mut byte), Ok(1)) {
            self.seen = Some(Instant::now());
        }
        self.seen.map(|_| "the arm is gone".to_string())
    }

    fn events(&self) -> Vec<BorrowedFd<'_>> {
        vec![self.told.as_fd()]
    }

    fn ask(&self, wait: Duration) -> Duration {
        wait
    }
}

/// An arm no word of the kernel's tells of, which leaves `after` it was
/// made: Asked every `step` of a wait, and how many times it was.
struct Clocked {
    made: Instant,
    after: Duration,
    step: Duration,
    asked: usize,
}

impl Holds for Clocked {
    fn left(&mut self) -> Option<String> {
        self.asked += 1;
        (self.made.elapsed() >= self.after).then(|| "the arm is gone".to_string())
    }

    fn events(&self) -> Vec<BorrowedFd<'_>> {
        Vec::new()
    }

    fn ask(&self, wait: Duration) -> Duration {
        wait.min(self.step)
    }
}

/// A byte written to `tells` `after` from now, and the instant it was.
fn tell(mut tells: UnixStream, after: Duration) -> thread::JoinHandle<Instant> {
    thread::spawn(move || {
        thread::sleep(after);
        tells.write_all(b"1").unwrap();
        Instant::now()
    })
}

fn argv(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn a_placeholder_fills_once_and_its_value_is_never_read_again() {
    let v = vars(&[("cmd", "echo {cpus} {cpu}")]);
    assert_eq!(fill("--cpu={cpu}", Some(3), 8, &v).unwrap(), "--cpu=3");
    assert_eq!(fill("{cpus}x{cpus}", None, 8, &v).unwrap(), "8x8");
    assert_eq!(fill("{cmd}", None, 8, &v).unwrap(), "echo {cpus} {cpu}");
    assert_eq!(fill("plain", None, 8, &v).unwrap(), "plain");
    assert!(fill("{cpu}", None, 8, &v).unwrap_err().contains("outside each_cpu"));
    assert!(fill("{clean_cmd}", None, 8, &v).unwrap_err().contains("was not given"));
    assert!(fill("{cpus", None, 8, &v).unwrap_err().contains("does not close"));
    assert!(fill("--out={series:x}", None, 8, &v).unwrap_err().contains("only a phase gives a process a file"));
}

#[test]
fn a_process_writes_its_own_series_files_and_its_summary_splits_a_series_a_key() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "printf '4\n5\n' > \"$1\"; printf '6\n' > \"$2\"; echo frames=2; echo noise; echo 'measured_s = 0.5'; echo measured_s=0.25", "sh", "{series:a}", "{series:b}"], copies = 2, summary = ["measured_s", "frames", "absent"] }]
"#,
    ));
    let dir = fixture("files");
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert_eq!((run.series["a"].len(), run.series["b"].len()), (2, 2), "a file a copy");
    for file in &run.series["a"] {
        assert_eq!(values(file), [4.0, 5.0]);
    }
    assert_eq!(values(&run.series["b"][1]), [6.0]);
    for file in &run.series["measured_s"] {
        assert_eq!(values(file), [0.5, 0.25], "every line of the key, in its order");
    }
    assert_eq!(values(&run.series["frames"][0]), [2.0]);
    assert!(run.series["absent"].iter().all(|f| values(f).is_empty()), "a key never printed is an empty series");
    for name in ["a", "b", "measured_s", "frames"] {
        assert_eq!(run.pids[name].len(), 2, "{name}");
    }
    assert_eq!(run.pids["a"], run.pids["measured_s"], "each series a process writes knows its pid");
}

#[test]
fn each_cpu_runs_a_copy_a_cpu_and_a_workload_resolves_to_its_binary() {
    let b = bench(&one_cell(
        "",
        r#"background = [{ run = ["probe", "stress-worker", "--cpu", "{cpu}"], each_cpu = true }]
[[cell.phase]]
name = "p"
proc = [{ run = ["work", "burn", "--width", "{cpus}"], copies = { per_cpu = 4, at_least = 8 } }]
"#,
    ));
    let workload = |name: &str| ["probe", "work"].contains(&name).then(|| PathBuf::from(format!("/staged/{name}")));
    let ctx = Context { cpus: &[0, 2, 5], workload: &workload, vars: &[], user: None, mask: None };
    let cell = &b.cells[0];
    let stress = expand(&cell.background[0], &ctx).unwrap();
    assert_eq!(stress.len(), 3);
    assert_eq!(stress[2], argv(&["/staged/probe", "stress-worker", "--cpu", "5"]));
    let burn = expand(&cell.phases[0].procs[0], &ctx).unwrap();
    assert_eq!(burn.len(), 12);
    assert_eq!(burn[11], argv(&["/staged/work", "burn", "--width", "3"]));
}

#[test]
fn a_phase_gathers_each_copy_into_its_series_and_the_readings_read_it() {
    let b = bench(&one_cell(
        "hist_edges = [1, 2, 5]",
        r#"[[cell.phase]]
name = "count"
proc = [{ run = ["sh", "-c", "echo 1; echo 2; echo 3"], copies = 2, series = "vals" }]
[[cell.reading]]
name = "n"
of = "vals"
stat = "count"
[[cell.reading]]
name = "median"
of = "vals"
stat = "quantile"
q = 0.5
[[cell.reading]]
name = "most"
of = "vals"
stat = "max"
[[cell.reading]]
name = "least"
of = "vals"
stat = "min"
[[cell.reading]]
name = "total"
of = "vals"
stat = "sum"
[[cell.reading]]
name = "avg"
of = "vals"
stat = "mean"
[[cell.reading]]
name = "over_one"
of = "vals"
stat = "above"
over = 1
[[cell.reading]]
name = "share"
of = "vals"
stat = "share_above"
over = 2
[[cell.reading]]
name = "hist"
of = "vals"
stat = "hist"
"#,
    ));
    let dir = fixture("series").join("1");
    let run = run_cell(&b.cells[0], &ctx(&[0, 1], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert_eq!(run.series["vals"].len(), 2);
    for file in &run.series["vals"] {
        assert_eq!(values(file), [1.0, 2.0, 3.0]);
    }
    assert!(!dir.join("count.stderr").exists(), "a phase that held keeps no stderr file");
    let readings = take_readings(&b.cells[0], &run.series, &b.hist_edges).expect("readings").readings;
    let got: Vec<(&str, &Value)> = readings.iter().map(|(n, v)| (n.as_str(), v)).collect();
    let num = |x: f64| Value::Num(x);
    assert_eq!(got[..8], [
        ("n", &num(6.0)),
        ("median", &num(2.0)),
        ("most", &num(3.0)),
        ("least", &num(1.0)),
        ("total", &num(12.0)),
        ("avg", &num(2.0)),
        ("over_one", &num(4.0)),
        ("share", &num(2.0 / 6.0)),
    ]);
    let Value::Hist(h) = got[8].1 else { panic!("{:?}", got[8]) };
    assert_eq!((h.cumulative.as_slice(), h.count, h.sum), (&[2, 4, 6][..], 6, 12.0));
}

#[test]
fn a_stopped_process_ends_on_sigint_and_prints_what_it_has() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "hold"
seconds = 0.3
proc = [{ run = ["sh", "-c", "trap 'echo 7; exit 0' INT; while :; do sleep 0.05; done"], stop = true, series = "s" }]
"#,
    ));
    let dir = fixture("stopped");
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert!(t0.elapsed() >= Duration::from_millis(300));
    assert_eq!(values(&run.series["s"][0]), [7.0]);
}

#[test]
fn a_process_that_fails_fails_the_cell_with_its_stderr() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sh\", \"-c\", \"echo boom >&2; exit 3\"] }]\n"));
    let dir = fixture("fails");
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.iter().any(|f| f.contains("exited 3")), "{:?}", run.failures);
    assert!(run.failures.iter().any(|f| f.contains("boom")), "{:?}", run.failures);
    assert!(dir.join("p.stderr").exists(), "a phase that failed keeps its stderr");
}

#[test]
fn a_process_past_its_timeout_is_stopped_and_fails_the_cell() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sleep\", \"5\"], timeout = 0.2 }]\n"));
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("timeout"), &mut Stays);
    assert!(t0.elapsed() < Duration::from_secs(3));
    assert!(run.failures.iter().any(|f| f.contains("ran past its timeout of 0.2s")), "{:?}", run.failures);
}

#[test]
fn a_stopped_process_that_ends_early_fails_the_cell() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nseconds = 0.3\nproc = [{ run = [\"true\"], stop = true }]\n"));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("early"), &mut Stays);
    assert!(run.failures.iter().any(|f| f.contains("before the phase ended")), "{:?}", run.failures);
}

/// A process that prints the clock, in seconds, when SIGINT stops it.
const CLOCKED: &str = r#"["sh", "-c", "trap 'date +%s.%N; exit 0' INT; while :; do sleep 0.02; done"]"#;

#[test]
fn a_process_stopped_at_its_until_ends_there_while_its_phase_runs_on() {
    let b = bench(&one_cell(
        "",
        &format!(
            "[[cell.phase]]\nname = \"p\"\nseconds = 0.6\nproc = [\n  {{ run = {CLOCKED}, stop = true, until = 0.2, series = \"warmup\" }},\n  {{ run = {CLOCKED}, at = 0.2, stop = true, series = \"measured\" }},\n]\n"
        ),
    ));
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("until"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert!(t0.elapsed() >= Duration::from_millis(600), "the phase lasts its seconds");
    let (warmup, measured) = (values(&run.series["warmup"][0]), values(&run.series["measured"][0]));
    assert!(measured[0] - warmup[0] >= 0.3, "stopped at 0.2s, and the other at the phase's end at 0.6s: {warmup:?} {measured:?}");
}

#[test]
fn a_process_that_ends_before_its_until_fails_the_cell() {
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nseconds = 0.5\nproc = [{ run = [\"true\"], stop = true, until = 0.2 }]\n"));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("until-early"), &mut Stays);
    assert!(run.failures.iter().any(|f| f.contains("true exited 0 before its stop at 0.2s")), "{:?}", run.failures);
}

#[test]
fn a_phase_stops_the_process_started_last_first() {
    let b = bench(&one_cell(
        "",
        &format!(
            "[[cell.phase]]\nname = \"p\"\nseconds = 0.3\nproc = [\n  {{ run = {CLOCKED}, stop = true, series = \"load\" }},\n  {{ run = {CLOCKED}, at = 0.1, stop = true, series = \"probe\" }},\n]\n"
        ),
    ));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("last-first"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let (load, probe) = (values(&run.series["load"][0]), values(&run.series["probe"][0]));
    assert!(probe[0] < load[0], "the probe stops before the load it measures: {probe:?} {load:?}");
}

/// A process that takes 0.3 s to end once SIGINT stops it.
const SLOW_TO_STOP: &str = r#"["sh", "-c", "trap 'sleep 0.3; exit 0' INT; while :; do sleep 0.02; done"]"#;

#[test]
fn an_end_is_read_as_it_happens() {
    // Looked for every 20 ms, an end 125 ms on was read at 140 ms.
    let b = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sleep\", \"0.125\"], span = \"s\" }]\n"));
    let quickest = (0..3)
        .map(|_| {
            let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("stamp"), &mut Stays);
            assert!(run.failures.is_empty(), "{:?}", run.failures);
            values(&run.series["s"][0])[0]
        })
        .fold(f64::INFINITY, f64::min);
    assert!((0.12..0.135).contains(&quickest), "a sleep of 0.125s spans {quickest}s");
}

#[test]
fn a_stop_under_way_does_not_hold_up_another_process_s_end() {
    let b = bench(&one_cell(
        "",
        &format!(
            "[[cell.phase]]\nname = \"p\"\nproc = [\n  {{ run = {SLOW_TO_STOP}, stop = true, until = 0.1 }},\n  {{ run = [\"sleep\", \"0.2\"], span = \"s\" }},\n]\n"
        ),
    ));
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("stop-under-way"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert!(t0.elapsed() >= Duration::from_millis(400), "the phase ends once the stop begun at 0.1s has");
    let span = values(&run.series["s"][0])[0];
    assert!((0.2..0.3).contains(&span), "the sleep ends at 0.2s, the other 0.1s into its stop of 0.3s: {span}");
}

#[test]
fn a_process_waits_for_a_stop_under_way_before_it_starts() {
    // It prints the clock, in seconds, as it starts.
    let started = r#"["sh", "-c", "date +%s.%N; trap 'exit 0' INT; while :; do sleep 0.02; done"]"#;
    let b = bench(&one_cell(
        "",
        &format!(
            "[[cell.phase]]\nname = \"p\"\nseconds = 0.5\nproc = [\n  {{ run = {SLOW_TO_STOP}, stop = true, until = 0.1 }},\n  {{ run = {started}, at = 0.1, stop = true, series = \"after\" }},\n]\n"
        ),
    ));
    let began = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("after-stop"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let after = values(&run.series["after"][0])[0] - began;
    assert!(after >= 0.399, "due at 0.1s, it starts once the stop of 0.3s begun there has ended: {after}");
}

#[test]
fn the_copies_of_a_process_stop_together_and_so_do_a_cell_s_workers() {
    let body = format!(
        "background = [{{ run = {SLOW_TO_STOP}, copies = 3 }}]\n[[cell.phase]]\nname = \"p\"\nseconds = 0.2\nproc = [{{ run = {SLOW_TO_STOP}, copies = 3, stop = true }}]\n"
    );
    let b = bench(&one_cell("", &body));
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("together"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let took = t0.elapsed();
    assert!(took >= Duration::from_millis(800), "0.2s of phase, the copies' 0.3s and the workers' 0.3s: {took:?}");
    assert!(took < Duration::from_millis(1400), "stopped one after another, the six take 1.8s to end: {took:?}");
}

#[test]
fn first_cpus_runs_each_cpu_s_copies_on_the_width_s_first_cpus() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "p"
seconds = 1
proc = [
  { run = ["x", "{cpu}"], each_cpu = true, first_cpus = 2 },
  { run = ["x", "{cpu}"], each_cpu = true, first_cpus = { per_cpu = 0.5 } },
  { run = ["x", "{cpu}"], each_cpu = true, first_cpus = 9 },
]
"#,
    ));
    let ctx = ctx(&[0, 2, 5, 7], &[]);
    let procs = &b.cells[0].phases[0].procs;
    assert_eq!(expand(&procs[0], &ctx).unwrap(), [argv(&["x", "0"]), argv(&["x", "2"])]);
    assert_eq!(expand(&procs[1], &ctx).unwrap(), [argv(&["x", "0"]), argv(&["x", "2"])], "half the width");
    assert_eq!(expand(&procs[2], &ctx).unwrap().len(), 4, "no more than the width holds");
}

#[test]
fn a_cell_s_rest_is_its_own_step_ahead_of_its_run_and_its_arm_s_leaving_ends_it() {
    let dir = fixture("rest");
    let marker = dir.join("started");
    let body = r#"rest = 1
background = [{ run = ["sh", "-c", "touch \"$1\"; exec sleep 30", "sh", "MARKER"] }]
[[cell.phase]]
name = "p"
seconds = 0.1
"#
    .replace("MARKER", &marker.to_string_lossy());
    let b = bench(&one_cell("", &body));
    let t0 = Instant::now();
    assert_eq!(rest(&b.cells[0], &mut Stays), Ok(()));
    assert!(t0.elapsed() >= Duration::from_secs(1), "the whole rest");
    assert!(!marker.exists(), "nothing of the cell runs in its rest");
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert!(marker.exists());
    assert!(t0.elapsed() < Duration::from_secs(1), "the run takes no rest of its own, so a recording around it holds none");
    let t0 = Instant::now();
    assert_eq!(rest(&b.cells[0], &mut Gone("the arm is gone", 0)), Err("the arm is gone".into()));
    assert!(t0.elapsed() < Duration::from_millis(250), "an arm that has left ends the rest");
    let quiet = bench(&one_cell("", "[[cell.phase]]\nname = \"p\"\nseconds = 0.1\n"));
    let mut never = Gone("never asked", 0);
    assert_eq!(rest(&quiet.cells[0], &mut never), Ok(()), "a cell with no rest takes none");
    assert_eq!(never.1, 0, "and asks nothing of its arm");
}

/// An arm that leaves 130 ms into a wait: One that asked every 100 ms would
/// see it 70 ms later, and one that sleeps on the arm's word sees it as it
/// is told, having asked no more than the wait's start and that word took.
#[test]
fn a_rest_and_a_run_ask_their_arm_as_it_tells_and_on_no_clock() {
    const LATE: Duration = Duration::from_millis(130);
    const SEEN: Duration = Duration::from_millis(45);
    let b = bench(&one_cell("", "rest = 5\n[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sleep\", \"5\"] }]\n"));
    let (mut arm, tells) = Told::pair();
    let told = tell(tells, LATE);
    assert_eq!(rest(&b.cells[0], &mut arm), Err("the arm is gone".into()));
    let late = arm.seen.unwrap().saturating_duration_since(told.join().unwrap());
    assert!(late < SEEN, "the rest ends as its arm tells: {late:?}");
    assert!(arm.asked <= 2, "asked at its start and as its arm told: {}", arm.asked);

    let (mut arm, tells) = Told::pair();
    let told = tell(tells, LATE);
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("told"), &mut arm);
    assert_eq!(run.failures, ["p: the arm is gone"]);
    let late = arm.seen.unwrap().saturating_duration_since(told.join().unwrap());
    assert!(late < SEEN, "the run ends as its arm tells: {late:?}");
    assert!(arm.asked <= 3, "asked as its phase began and as its arm told: {}", arm.asked);

    // Where no word can be had the arm names the step it is asked at, and
    // the wait keeps to it.
    let mut arm = Clocked { made: Instant::now(), after: LATE, step: Duration::from_millis(20), asked: 0 };
    assert_eq!(rest(&b.cells[0], &mut arm), Err("the arm is gone".into()));
    let took = arm.made.elapsed();
    assert!(took >= LATE && took < LATE + SEEN, "seen within a step of its leaving: {took:?}");
    assert!((6..=9).contains(&arm.asked), "asked a step apart: {}", arm.asked);
}

#[test]
fn a_reading_over_its_ceiling_or_that_reads_nothing_fails_its_iteration() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "echo 3; echo 7"], series = "s" }]
[[cell.reading]]
name = "most"
of = "s"
stat = "max"
at_most = 5
[[cell.reading]]
name = "least"
of = "s"
stat = "min"
at_most = 5
"#,
    ));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("ceiling"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let over = take_readings(&b.cells[0], &run.series, &[]).expect("what it read");
    assert_eq!(over.past, ["most: 7 is over its ceiling of 5"]);
    assert_eq!(over.readings, [("most".to_string(), Value::Num(7.0)), ("least".to_string(), Value::Num(3.0))], "it keeps what it read");
    assert_eq!(
        take_readings(&b.cells[0], &BTreeMap::new(), &[]).expect("what it read").past,
        ["most: read nothing, and its ceiling is 5", "least: read nothing, and its ceiling is 5"]
    );
}

#[test]
fn a_background_worker_that_ends_fails_the_cell() {
    let b = bench(&one_cell("", "background = [{ run = [\"true\"] }]\n[[cell.phase]]\nname = \"p\"\nseconds = 0.3\n"));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("background"), &mut Stays);
    assert!(run.failures.iter().any(|f| f.contains("ended during the cell")), "{:?}", run.failures);
}

/// What an arm that records runs with a load beside its command: The load a
/// worker in the background of the cell the command is in.
#[test]
fn a_worker_beside_a_recorded_arm_s_command_is_up_until_it_ends() {
    let dir = fixture("worker");
    let up = dir.join("up");
    let mut b = bench(include_str!("../../../benches/arm.toml"));
    let load = ["sh", "-c", "echo $$ > \"$1.new\"; mv \"$1.new\" \"$1\"; exec sleep 60", "sh", up.to_str().unwrap()].map(String::from);
    b.cells[0].background.push(Proc::worker(load.to_vec()));
    // The command ends well only once it has seen the load's process.
    let cmd = format!("until [ -e '{0}' ]; do sleep 0.01; done; kill -0 \"$(cat '{0}')\"", up.display());
    let vars = [("cmd".to_string(), cmd), ("duration".to_string(), "20".to_string())];
    let run = run_cell(&b.cells[0], &ctx(&[0], &vars), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert_eq!(run.statuses["exit_status"], [0]);
    let pid = fs::read_to_string(&up).unwrap();
    assert!(!Path::new("/proc").join(pid.trim()).exists(), "the load ended with its cell");
}

#[test]
fn a_status_series_reads_each_end_and_fails_no_cell() {
    let b = bench(&one_cell(
        "",
        "[[cell.phase]]\nname = \"p\"\nproc = [\n  { run = [\"sh\", \"-c\", \"exit 3\"], status = \"st\" },\n  { run = [\"sh\", \"-c\", \"kill -TERM $$\"], status = \"st\" },\n]\n",
    ));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("status"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let ends = &run.statuses["st"];
    assert!(ends.len() == 2 && ends.contains(&3) && ends.contains(&-15), "{ends:?}");
    let mut read: Vec<f64> = run.series["st"].iter().flat_map(|f| values(f)).collect();
    read.sort_by(f64::total_cmp);
    assert_eq!(read, [-15.0, 3.0], "a file of the series a process");
}

#[test]
fn a_status_read_at_the_cap_its_duration_gives_is_the_stop_s_signal() {
    let body = "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sleep\", \"5\"], status = \"st\", timeout = \"{duration}\", signal = \"SIGTERM\" }]\n";
    let b = bench(&one_cell("", body));
    let given = vars(&[("duration", "0.2")]);
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &given), &fixture("cap"), &mut Stays);
    assert!(t0.elapsed() < Duration::from_secs(3));
    assert!(run.failures.is_empty(), "a read status fails no cell at its cap: {:?}", run.failures);
    assert_eq!(run.statuses["st"], [-15]);
    let t0 = Instant::now();
    let b = bench(&one_cell("", &body.replace("sleep\", \"5", "sleep\", \"0.3")));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("uncapped"), &mut Stays);
    assert!(t0.elapsed() >= Duration::from_millis(300), "no cap without a duration");
    assert_eq!(run.statuses["st"], [0]);
}

#[test]
fn an_output_holds_its_stdout_and_stderr_in_the_order_written() {
    let b = bench(&one_cell(
        "",
        "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sh\", \"-c\", \"echo one; echo two >&2; echo three\"], output = true }]\n",
    ));
    let dir = fixture("output");
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert_eq!(run.outputs, [dir.join("p-0.out")]);
    assert_eq!(std::fs::read_to_string(&run.outputs[0]).unwrap(), "one\ntwo\nthree\n");
}

#[test]
fn what_a_process_left_running_in_its_group_ends_with_it() {
    let dir = fixture("group");
    let pidfile = dir.join("left.pid");
    let body = format!(
        "[[cell.phase]]\nname = \"p\"\nproc = [{{ run = [\"sh\", \"-c\", \"sleep 30 & echo $! > {}; exit 0\"], status = \"st\" }}]\n",
        pidfile.display()
    );
    let b = bench(&one_cell("", &body));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let pid: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    assert!(gone(pid), "the sleep the command left behind runs on: {pid}");
}

#[test]
fn what_a_process_left_running_outside_its_group_is_ended_and_named_by_the_run() {
    let dir = fixture("left");
    let pidfile = dir.join("left.pid");
    let script = r#"setsid sleep 30 & echo $! > "$0"; until read -r x x x x x sid x < /proc/$!/stat && [ "$sid" = "$!" ]; do :; done"#;
    let body = format!(
        "[[cell.phase]]\nname = \"p\"\nproc = [{{ run = [\"sh\", \"-c\", '{script}', \"{}\"] }}, {{ run = [\"true\"] }}]\n",
        pidfile.display()
    );
    let b = bench(&one_cell("", &body));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let pid: u32 = std::fs::read_to_string(&pidfile).unwrap().trim().parse().unwrap();
    assert_eq!(run.left, [Left { pid, name: "sleep".into() }], "the process that left it names it, the other nothing");
    assert!(gone(pid), "the sleep that left the group runs on: {pid}");
}

#[test]
fn a_phase_holds_for_the_duration_its_run_gives() {
    let b = bench(&one_cell("", "needs = \"duration\"\n[[cell.phase]]\nname = \"p\"\nseconds = \"{duration}\"\n"));
    let vars = [("duration".to_string(), "0.3".to_string())];
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &vars), &fixture("duration"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let took = t0.elapsed();
    assert!(took >= Duration::from_millis(300) && took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn an_arm_s_leaving_ends_the_cell_with_its_reason_in_the_phase_it_ended() {
    let b = bench(&one_cell(
        "",
        "background = [{ run = [\"sleep\", \"30\"] }]\n[[cell.phase]]\nname = \"first\"\nseconds = 0.2\n[[cell.phase]]\nname = \"second\"\nproc = [{ run = [\"sleep\", \"5\"] }]\n",
    ));
    let t0 = Instant::now();
    let (mut arm, tells) = Told::pair();
    let told = tell(tells, Duration::from_millis(500));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("poll"), &mut arm);
    assert!(t0.elapsed() < Duration::from_secs(3));
    assert_eq!(run.failures, ["second: the arm is gone"], "the phase it ended, as the cycle of a sweep it died in");
    told.join().unwrap();
}

#[test]
fn a_span_is_first_start_to_last_end_and_a_phase_lasts_its_seconds() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "wall"
proc = [{ run = ["sleep", "0.2"], copies = 2, span = "w" }, { run = ["sleep", "0.4"], span = "w" }]
[[cell.phase]]
name = "late"
seconds = 0.3
proc = [{ run = ["true"], at = 0.1 }]
"#,
    ));
    let t0 = Instant::now();
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("span"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert!(t0.elapsed() >= Duration::from_millis(500));
    let spans: Vec<Vec<f64>> = run.series["w"].iter().map(|file| values(file)).collect();
    assert!(matches!(&spans[..], [two, one] if two.len() == 1 && one.len() == 1 && two[0] >= 0.2 && one[0] >= 0.4 && two[0] < one[0]), "each group's own, though one name takes both: {spans:?}");
}

/// What a process takes of the CPUs is read from outside it, whatever it
/// starts counted with it, and a worker's over the phases something is read
/// of: Its time in a warmup is in none of them.
#[test]
fn cpu_time_is_each_process_s_own_and_a_worker_s_over_the_phases_that_are_read() {
    let spins = "while :; do :; done";
    let body = format!(
        r#"background = [{{ run = ["sh", "-c", "{spins}"], copies = 2, cpu_time = "pinned" }}, {{ run = ["sleep", "60"], cpu_time = "idle" }}]
[[cell.phase]]
name = "warmup"
seconds = 0.5
proc = [{{ run = ["true"] }}]
[[cell.phase]]
name = "run"
proc = [
  {{ run = ["sh", "-c", "timeout 0.4 sh -c '{spins}'; exit 0"], copies = 2, cpu_time = "free", span = "wall" }},
  {{ run = ["sleep", "0.2"], cpu_time = "slept" }},
]
"#
    );
    let b = bench(&one_cell("", &body));
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("cpu-time"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    let read = |name: &str| -> Vec<f64> { run.series[name].iter().flat_map(|file| values(file)).collect() };
    let wall = read("wall")[0];
    for (name, least, most) in [("free", 0.1, wall), ("pinned", 0.1, wall + 0.1), ("idle", 0.0, 0.05), ("slept", 0.0, 0.05)] {
        let took = read(name);
        assert_eq!(took.len(), if ["free", "pinned"].contains(&name) { 2 } else { 1 }, "{name}: a value a process: {took:?}");
        assert!(took.iter().all(|cpu| (least..=most).contains(cpu)), "{name}: {took:?} of the run's {wall}s");
    }
}

#[test]
fn a_phase_runs_only_with_what_it_needs() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "given"
needs = "cmd"
proc = [{ run = ["sh", "-c", "{cmd}"], series = "s" }]
"#,
    ));
    let given = vars(&[("cmd", "echo 5")]);
    let run = run_cell(&b.cells[0], &ctx(&[0], &given), &fixture("needs"), &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert_eq!(values(&run.series["s"][0]), [5.0]);
    let run = run_cell(&b.cells[0], &ctx(&[0], &[]), &fixture("needs"), &mut Stays);
    assert!(run.failures.is_empty() && run.series.is_empty(), "{run:?}");
    assert!(ctx(&[0], &given).has(&Some("cmd".into())));
    assert!(!ctx(&[0], &[]).has(&Some("cmd".into())));
    assert!(ctx(&[0], &[]).has(&None));
}

#[test]
fn a_masked_cell_runs_on_its_cpus_and_each_series_knows_its_processes() {
    let b = bench(&one_cell(
        "",
        r#"[[cell.phase]]
name = "p"
proc = [
  { run = ["sh", "-c", "while read -r k v; do case $k in Cpus_allowed_list:) echo \"$v\" ;; esac; done < /proc/self/status"], series = "cpus" },
  { run = ["sh", "-c", "echo $$"], copies = 2, series = "pid" },
]
"#,
    ));
    let dir = fixture("masked");
    let masked = Context { mask: Some(&[0]), ..ctx(&[0], &[]) };
    let run = run_cell(&b.cells[0], &masked, &dir, &mut Stays);
    assert!(run.failures.is_empty(), "{:?}", run.failures);
    assert_eq!(values(&run.series["cpus"][0]), [0.0], "the mask holds each process");
    assert_eq!(run.pids["pid"].len(), 2);
    for (file, pid) in run.series["pid"].iter().zip(&run.pids["pid"]) {
        assert_eq!(values(file), [f64::from(*pid)], "a series' pids are its processes', in its files' order");
    }
    assert_eq!(run.pids["cpus"].len(), 1);
}
