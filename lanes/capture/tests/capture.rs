#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use common::{SEEN, as_helper, fixture, program, role};
use prism_capture::{
    Began, COMPLETENESS, Ends, Envelope, Hold, Holds, Logged, Logger, Means, Narrow, PairKey, QUIET, Recorder, Recording, Served, analyze, anomalies,
    began, collapsed, digest_text, ends, gauge, holds_outside, like_completeness, paired, pipewire_nodes, probe_env, probe_sets, query, report_text,
    served, series, thread_names,
};
use prism_core::guard::{self, Stage};

/// An executable at `dir`/montauk running `body` under sh.
fn stub(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("montauk");
    program(&path, &format!("#!/bin/sh\n{body}\n"));
    path
}

/// montauk --trace as it runs: Writes down what it was given, attaches a
/// beat later and ends on SIGINT.
const TRACER: &str = r#"prev= log= out=
for a in "$@"; do
  case "$prev" in --log) log=$a ;; --trace-out) out=$a ;; esac
  prev=$a
done
dir=$log
for a in "$@"; do printf '%s\n' "$a"; done > "$dir/argv"
printf 'dsq=%s storm=%s remote=%s\n' "${MONTAUK_SCX_DSQ-}" "${MONTAUK_SCX_STORM-}" "${MONTAUK_PIPEWIRE_REMOTE-}" > "$dir/env"
while read -r k v; do [ "$k" = Cpus_allowed_list: ] && printf '%s\n' "$v" > "$dir/cpus"; done < /proc/self/status
trap 'printf stopped > "$dir/stopped"; exit 0' INT
sleep 0.3
: > "$out"
: > "$log/montauk_2026-12-18_05.prom"
while :; do sleep 0.05; done"#;

#[test]
fn a_list_of_probe_sets_is_read_by_name_and_armed_by_montauks_own_variables() {
    let sets = probe_sets(" dsq, storm,,placed ").unwrap();
    assert_eq!(sets, ["dsq", "storm", "placed"]);
    let armed = probe_env(&sets);
    let pairs: Vec<(&str, &str)> = armed.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    assert_eq!(pairs, [("MONTAUK_SCX_DSQ", "1"), ("MONTAUK_SCX_STORM", "1"), ("MONTAUK_SCX_PLACED", "1")]);
    assert_eq!(probe_sets("dsq,kicks").unwrap_err(), "no probe set kicks: storm, resched, dsq, placed");
    assert_eq!(probe_sets(" , ").unwrap_err(), "it names no probe set: storm, resched, dsq, placed");
}

#[test]
fn a_recording_waits_for_montauk_to_attach_and_stops_it_as_ctrl_c_does() {
    let dir = fixture("record");
    let mut spec = Recorder::new(stub(&dir, TRACER), "prism-,scx_x");
    spec.classes = Some("sched,comm".into());
    spec.sched_detail = true;
    spec.probes = vec!["dsq".into()];
    spec.syscalls = Some("futex".into());
    spec.bpf_lines = true;
    spec.cpus = Some(vec![0]);
    spec.env = vec![("MONTAUK_PIPEWIRE_REMOTE".into(), "/run/user/1000/pipewire-0".into())];
    let at = dir.join("draw");
    let start = Instant::now();
    let rec = Recording::start(&spec, &at, None).expect("montauk attaches");
    assert!(start.elapsed() >= Duration::from_millis(250), "the start waits for the first snapshot");
    assert_eq!(rec.events, at.join("events.bin"), "the name montauk --analyze DIR --digest reads");
    let argv = fs::read_to_string(at.join("argv")).unwrap();
    let words: Vec<&str> = argv.lines().collect();
    let after = |flag: &str| words.iter().position(|w| *w == flag).map(|i| words[i + 1]);
    assert_eq!(after("--trace"), Some("prism-,scx_x"));
    assert_eq!(after("--log"), at.to_str(), "its scrapes beside its events, so montauk's digest of the directory reads both");
    assert_eq!(after("--trace-classes"), Some("sched,comm"));
    assert_eq!(after("--trace-syscalls"), Some("futex"));
    assert_eq!(after("--trace-out"), rec.events.to_str());
    assert!(words.contains(&"--sched-detail") && words.contains(&"--bpf-stats") && words.contains(&"--bpf-lines"), "{argv}");
    let env = fs::read_to_string(at.join("env")).unwrap();
    assert_eq!(env, "dsq=1 storm= remote=/run/user/1000/pipewire-0\n", "only the probe set asked for is armed, and the env given rides along");
    assert_eq!(fs::read_to_string(at.join("cpus")).unwrap().trim(), "0", "montauk runs on its CPU alone");
    let ended = rec.stop(Duration::from_millis(100));
    assert_eq!(ended.code, Some(0));
    assert_eq!(fs::read_to_string(at.join("stopped")).unwrap(), "stopped", "SIGINT stops it");
}

/// A montauk that attaches 130 ms after it starts: A wait that asked every
/// 100 ms would see its snapshot 70 ms later.
#[test]
fn a_recording_is_ready_as_montauks_first_snapshot_appears() {
    let dir = fixture("seen");
    let spec = Recorder::new(stub(&dir, &TRACER.replace("sleep 0.3", "sleep 0.13")), "prism-");
    let at = dir.join("draw");
    let rec = Recording::start(&spec, &at, None).expect("montauk attaches");
    let late = fs::metadata(at.join("montauk_2026-12-18_05.prom")).unwrap().modified().unwrap().elapsed().unwrap_or_default();
    assert!(late < SEEN, "the start ends as the snapshot appears: {late:?}");
    assert_eq!(rec.stop(Duration::ZERO).code, Some(0));
    // Asked for nothing past its pattern, montauk is given none of what
    // makes a capture heavier.
    let argv = fs::read_to_string(at.join("argv")).unwrap();
    for flag in ["--sched-detail", "--bpf-lines", "--trace-classes", "--trace-syscalls"] {
        assert!(!argv.lines().any(|word| word == flag), "{flag}: {argv}");
    }
}

/// A guest's capture leaves by a device as montauk writes it: montauk is
/// handed the device as its stream, and no file of the recording's folder.
#[test]
fn a_recording_whose_events_leave_by_a_device_hands_montauk_that_as_its_stream() {
    let dir = fixture("stream");
    let port = dir.join("port");
    let tracer = TRACER.replace("--trace-out) out=$a ;;", "--stream-out) out=$a ;;");
    let mut spec = Recorder::new(stub(&dir, &tracer), "prism-");
    spec.stream = Some(port.clone());
    let at = dir.join("draw");
    let rec = Recording::start(&spec, &at, None).expect("montauk attaches");
    assert_eq!(rec.events, port, "the events are where they leave by");
    let argv = fs::read_to_string(at.join("argv")).unwrap();
    let words: Vec<&str> = argv.lines().collect();
    let after = |flag: &str| words.iter().position(|w| *w == flag).map(|i| words[i + 1]);
    assert_eq!(after("--stream-out"), port.to_str());
    assert_eq!(after("--trace-out"), None, "{argv}");
    assert_eq!(after("--log"), at.to_str(), "its scrapes stay in the recording's folder");
    assert!(port.is_file() && !at.join("events.bin").exists(), "nothing of the events is kept in the folder");
    assert_eq!(rec.stop(Duration::ZERO).code, Some(0));
}

/// A helper process's part, when this test binary runs as one: Stop a
/// recording from an undo, as a run does when PRISM exits, and write how
/// long the stop took.
#[test]
fn helper() {
    prism_core::journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    match role.as_str() {
        "exiting" => {
            let _guard = guard::install();
            let rec = Recording::start(&Recorder::new(stub(&dir, TRACER), "prism-"), &dir.join("draw"), None).expect("montauk attaches");
            let took = dir.join("took");
            guard::register(Stage::Children, "the recording", move || {
                let start = Instant::now();
                rec.stop(Duration::from_secs(30));
                fs::write(took, start.elapsed().as_millis().to_string()).unwrap();
            })
            .unwrap();
            guard::exit(0);
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_recording_runs_on_through_its_quiet_and_only_then_is_montauk_stopped() {
    assert!(QUIET > Duration::ZERO, "every draw records a quiet");
    let dir = fixture("quiet");
    let spec = Recorder::new(stub(&dir, TRACER), "prism-");
    let at = dir.join("tail");
    let rec = Recording::start(&spec, &at, None).expect("montauk attaches");
    let quiet = Duration::from_millis(600);
    let start = Instant::now();
    let stopping = thread::spawn(move || rec.stop(quiet));
    thread::sleep(quiet / 3);
    assert!(!at.join("stopped").exists(), "montauk still records through the quiet, so the quiet is in the capture");
    let ended = stopping.join().unwrap();
    assert!(start.elapsed() >= quiet, "the quiet runs out first");
    assert_eq!((ended.code, fs::read_to_string(at.join("stopped")).unwrap().as_str()), (Some(0), "stopped"), "then SIGINT stops it");

    let rec = Recording::start(&spec, &dir.join("none"), None).expect("montauk attaches");
    let start = Instant::now();
    rec.stop(Duration::ZERO);
    assert!(start.elapsed() < quiet, "no quiet, no wait");
}

#[test]
fn a_recording_stopped_while_prism_exits_skips_its_quiet() {
    let dir = fixture("quiet-exiting");
    let out = as_helper("exiting").env("PRISM_TEST_DIR", &dir).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let took: u128 = fs::read_to_string(dir.join("took")).unwrap().parse().unwrap();
    assert!(took < 5000, "a 30s quiet is skipped on the way out: {took}ms");
    assert_eq!(fs::read_to_string(dir.join("draw/stopped")).unwrap(), "stopped", "and SIGINT still stops montauk");
}

/// montauk --headless --log as it runs: Writes down what it was given,
/// scrapes a beat later, and on SIGINT scrapes once more and ends. With
/// `$ONCE` set it ends after its first scrape.
const LOGGER: &str = r#"prev= log=
for a in "$@"; do
  case "$prev" in --log) log=$a ;; esac
  prev=$a
done
dir=${log%/*}
for a in "$@"; do printf '%s\n' "$a"; done > "$dir/argv"
printf 'remote=%s\n' "${MONTAUK_PIPEWIRE_REMOTE-}" > "$dir/env"
trap 'echo last >> "$log/montauk_2026-12-18_05.prom"; exit 0' INT
sleep 0.2
echo first > "$log/montauk_2026-12-18_05.prom"
[ -n "${ONCE-}" ] && exit 0
while :; do sleep 0.05; done"#;

#[test]
fn a_metrics_recording_waits_for_its_first_scrape_and_its_stop_writes_the_last() {
    let dir = fixture("logged");
    let mut spec = Logger::new(stub(&dir, LOGGER));
    spec.env = vec![("MONTAUK_PIPEWIRE_REMOTE".into(), "/run/user/1000/pipewire-0".into())];
    let at = dir.join("run");
    let start = Instant::now();
    let rec = Logged::start(&spec, &at, None).expect("montauk scrapes");
    assert!(start.elapsed() >= Duration::from_millis(150), "the start waits for the first scrape");
    assert_eq!(rec.scrapes, at.join("scrapes"));
    let words: Vec<String> = fs::read_to_string(at.join("argv")).unwrap().lines().map(String::from).collect();
    let want = ["--headless", "--log", &rec.scrapes.to_string_lossy(), "--log-interval-ms", "250", "--thermal-interval-ms", "250"];
    assert_eq!(words, want, "no trace");
    assert_eq!(fs::read_to_string(at.join("env")).unwrap(), "remote=/run/user/1000/pipewire-0\n");
    let scrapes = rec.scrapes.clone();
    rec.stop().expect("a stop on SIGINT");
    assert_eq!(fs::read_to_string(scrapes.join("montauk_2026-12-18_05.prom")).unwrap(), "first\nlast\n", "the stop writes the last scrape");

    let mut ended = Logger::new(stub(&dir, &format!("ONCE=1\n{LOGGER}")));
    ended.attach = Duration::from_secs(5);
    let gone = Logged::start(&ended, &dir.join("gone"), None).expect("montauk scrapes once");
    std::thread::sleep(Duration::from_millis(300));
    let err = gone.stop().expect_err("it ended before its stop");
    assert!(err.contains("no last scrape"), "{err}");
}

#[test]
fn a_metrics_recording_opens_the_system_wide_pmu_when_asked() {
    let dir = fixture("pmu");
    let mut spec = Logger::new(stub(&dir, LOGGER));
    spec.pmu = true;
    let at = dir.join("run");
    let rec = Logged::start(&spec, &at, None).expect("montauk scrapes");
    let words: Vec<String> = fs::read_to_string(at.join("argv")).unwrap().lines().map(String::from).collect();
    assert_eq!(words.last().map(String::as_str), Some("--pmu-system"), "{words:?}");
    assert!("montauk_pmu_cycles_total".starts_with(prism_capture::PMU_FAMILY));
    rec.stop().expect("a stop on SIGINT");
}

#[test]
fn a_metrics_recording_refuses_an_earlier_one_s_scrapes_and_says_why_montauk_ended_before_its_first() {
    let dir = fixture("reused");
    let at = dir.join("run");
    fs::create_dir_all(at.join("scrapes")).unwrap();
    fs::write(at.join("scrapes").join("montauk_2026-12-18_04.prom"), "earlier\n").unwrap();
    let err = Logged::start(&Logger::new(stub(&dir, LOGGER)), &at, None).err().expect("refused");
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists, "a counter's rise would read the earlier run's");
    assert!(err.to_string().contains("holds an earlier recording's scrapes"), "{err}");
    assert!(!at.join("argv").exists(), "montauk never started");

    let ended = Logger::new(stub(&dir, "echo 'montauk: no thermal sensor answered' >&2; exit 1"));
    let err = Logged::start(&ended, &dir.join("ended"), None).err().expect("no recording");
    assert!(err.to_string().contains("no thermal sensor answered"), "{err}");
}

/// montauk's rows over a recording of a stream and its driver, as `--analyze
/// DIR --rows --metric F --json` writes them: One row a capture and series,
/// the stream's series over two captures, a node one scrape alone saw and a
/// family whose name only holds the one asked for.
const ROWS: &str = r#"{"schema_version":1,"rows":[{"metric":"montauk_pipewire_node_xruns_total","labels":{"driver":"alsa_output.pci-0000_0b_00.4.analog-stereo","id":"45","node":"alsa_output.pci-0000_0b_00.4.analog-stereo"},"capture":"a","version":"9.1.0","commit":"unknown","kind":"counter","value":1,"scrapes":5,"file":"scrapes/a-1.prom"},{"metric":"montauk_pipewire_node_xruns_total","labels":{"driver":"alsa_output.pci-0000_0b_00.4.analog-stereo","id":"57","node":"prism-stream"},"capture":"a","version":"9.1.0","commit":"unknown","kind":"counter","value":2,"scrapes":5,"file":"scrapes/a-1.prom"},{"metric":"montauk_pipewire_node_xruns_total","labels":{"driver":"alsa_output.pci-0000_0b_00.4.analog-stereo","id":"57","node":"prism-stream"},"capture":"b","version":"9.1.0","commit":"unknown","kind":"counter","value":4,"scrapes":3,"file":"scrapes/b-1.prom"},{"metric":"montauk_pipewire_node_xruns_total","labels":{"driver":"alsa_output.pci-0000_0b_00.4.analog-stereo","id":"61","node":"late"},"capture":"b","version":"9.1.0","commit":"unknown","kind":"counter","value":900,"scrapes":1,"file":"scrapes/b-1.prom"},{"metric":"montauk_pipewire_node_xruns_total_other","labels":{"node":"x"},"capture":"a","version":"9.1.0","commit":"unknown","kind":"gauge","value":1,"scrapes":5,"file":"scrapes/a-1.prom"}]}"#;

/// montauk's rows over a draw's recording, as `--analyze DIR --rows --json`
/// writes them: A family of montauk's own beside those a provider served,
/// one of its counters over two captures, a counter one scrape alone saw, a
/// gauge over two captures and one montauk gave no value.
const SERVED_ROWS: &str = r#"{"schema_version":1,"rows":[
{"metric":"montauk_cpu_busy_ratio","labels":{"core":"0"},"capture":"a","version":"9.1.0","commit":"x","kind":"gauge","value":0.5,"scrapes":5,"file":"a.prom"},
{"metric":"sched_kicks_total","labels":{"strength":"soft"},"capture":"a","version":"1.2.0","commit":"y","kind":"counter","value":7,"scrapes":5,"file":"a.prom"},
{"metric":"sched_kicks_total","labels":{"strength":"hard"},"capture":"a","version":"1.2.0","commit":"y","kind":"counter","value":40,"scrapes":5,"file":"a.prom"},
{"metric":"sched_kicks_total","labels":{"strength":"hard"},"capture":"b","version":"1.2.0","commit":"y","kind":"counter","value":2,"scrapes":3,"file":"b.prom"},
{"metric":"sched_late_total","labels":{},"capture":"b","version":"1.2.0","commit":"y","kind":"counter","value":900,"scrapes":1,"file":"b.prom"},
{"metric":"sched_knob_ns","labels":{"knob":"slice","cpus":"0-5"},"capture":"a","version":"1.2.0","commit":"y","kind":"gauge","value":1000000,"scrapes":5,"file":"a.prom"},
{"metric":"sched_knob_ns","labels":{"cpus":"0-5","knob":"slice"},"capture":"b","version":"1.2.0","commit":"y","kind":"gauge","value":3000000,"scrapes":1,"file":"b.prom"},
{"metric":"sched_dispatches_total","labels":{},"capture":"a","version":"1.2.0","commit":"y","kind":"counter","value":337866,"scrapes":5,"file":"a.prom"},
{"metric":"sched_idle_ratio","labels":{},"capture":"a","version":"1.2.0","commit":"y","kind":"gauge","value":null,"scrapes":5,"file":"a.prom"}
]}"#;

#[test]
fn what_a_provider_served_is_each_series_of_a_family_not_montauk_s_own_in_the_order_of_family_and_labels() {
    let dir = fixture("served");
    let body = format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}/argv'\nprintf '%s' '{SERVED_ROWS}'", dir.display());
    let montauk = stub(&dir, &body);
    let at = dir.join("draw");
    let found = served(montauk.as_os_str(), &at, false).unwrap();
    assert_eq!(fs::read_to_string(dir.join("argv")).unwrap(), format!("--analyze\n{}\n--rows\n--json\n", at.display()), "every family, so no --metric");
    let one = |family: &str, labels: &[(&str, &str)], value: f64| Served {
        family: family.into(),
        labels: labels.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        value,
    };
    assert_eq!(
        found,
        [
            one("sched_dispatches_total", &[], 337866.0),
            // A counter's growth, summed over the captures.
            one("sched_kicks_total", &[("strength", "hard")], 42.0),
            one("sched_kicks_total", &[("strength", "soft")], 7.0),
            // A gauge's mean over the captures, one scrape enough for it, its labels in the order of their names.
            one("sched_knob_ns", &[("cpus", "0-5"), ("knob", "slice")], 2000000.0),
        ],
        "none of montauk's own, no counter one scrape alone saw and no series montauk gave no value"
    );

    served(montauk.as_os_str(), &at, true).unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("argv")).unwrap(),
        format!("--analyze\n{}\n--rows\n--redact\n--json\n", at.display()),
        "a bench that redacts has montauk hash each label that names a process"
    );

    let own = stub(&dir, r#"printf '%s' '{"schema_version":1,"rows":[{"metric":"montauk_cpu_busy_ratio","labels":{},"value":0.5,"scrapes":5}]}'"#);
    assert!(served(own.as_os_str(), &at, false).unwrap().is_empty(), "a recording no provider served into");
    let refused = stub(&dir, "echo 'montauk: no .prom under the path' >&2; exit 2");
    assert!(served(refused.as_os_str(), &at, false).expect_err("montauk refused").contains("no .prom under the path"));
}

#[test]
fn a_counter_s_series_are_montauk_s_rows_of_two_scrapes_or_more_summed_over_its_captures() {
    let dir = fixture("series");
    let body = format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}/argv'\nprintf '%s' '{ROWS}'", dir.display());
    let montauk = stub(&dir, &body);
    let scrapes = dir.join("scrapes");
    let found = series(montauk.as_os_str(), &scrapes, "montauk_pipewire_node_xruns_total").unwrap();
    let argv = fs::read_to_string(dir.join("argv")).unwrap();
    let want = format!("--analyze\n{}\n--rows\n--metric\nmontauk_pipewire_node_xruns_total\n--json\n", scrapes.display());
    assert_eq!(argv, want);
    assert_eq!(found.len(), 2, "only the family asked for, and no series one scrape alone saw: {found:?}");
    let stream = found.iter().find(|s| s.label("node") == Some("prism-stream")).expect("the stream's series");
    assert_eq!(stream.value, 6.0, "each capture's growth, summed");
    assert_eq!(stream.label("driver"), Some("alsa_output.pci-0000_0b_00.4.analog-stereo"));
    assert_eq!(stream.label("id"), Some("57"));
    let driver = found.iter().find(|s| s.label("id") == Some("45")).expect("the driver's series");
    assert_eq!(driver.value, 1.0);
    assert_eq!(found[0].label("id"), Some("45"), "the series come in the order of their labels");
    let none = stub(&dir, r#"printf '%s' '{"schema_version":1,"rows":[]}'"#);
    assert!(series(none.as_os_str(), &scrapes, "montauk_pmu_cycles_total").unwrap().is_empty(), "a family the recording lacks");
}

#[test]
fn the_paired_rows_hold_each_round_against_itself() {
    let means = |cell: &str, groups: &[(&str, f64)]| Means {
        metric: "m".into(),
        cell: cell.into(),
        groups: groups.iter().map(|(g, v)| (g.to_string(), *v)).collect(),
    };
    let reads = vec![
        vec![means("c1", &[("a", 1.0), ("B (X)", 2.0)])],
        vec![means("c1", &[("a", 3.0)])],
        vec![means("c2", &[("a", 5.0), ("b (x)", 4.0)]), means("c1", &[("z", 1.0)])],
    ];
    let arms = ["a".to_string(), "b (x)".to_string()];
    let got = paired(&reads, &arms, None, &[]);
    let key = |cell: &str| PairKey { metric: "m".into(), cell: cell.into(), a: "a".into(), b: "b (x)".into() };
    assert_eq!(got.keys, [key("c1"), key("c2")], "each key once, in the order the rounds give them, a group matched to its arm case aside");
    assert_eq!(got.pairs, ["0 1 2", "1 5 4"], "a round holding both arms, a then b");
    assert_eq!(got.lone, ["0"], "the round that held one of the two; a cell holding neither is no row");
    assert!(got.withheld.is_empty(), "no reading of a capture, nothing withheld");
}

#[test]
fn two_captures_compare_only_at_like_completeness() {
    assert!(!like_completeness(Some(0.086), Some(0.154)), "8.6% against 15.4%, 1.79x apart, is withheld");
    assert!(like_completeness(Some(0.995), Some(0.950)), "99.5% against 95.0% compares");
    assert!(like_completeness(Some(0.5), Some(0.625)) && like_completeness(Some(0.625), Some(0.5)), "1.25x apart is like, either way");
    assert!(!like_completeness(Some(0.5), Some(0.6251)), "past 1.25x is not");
    assert!(!like_completeness(None, Some(1.0)) && !like_completeness(Some(1.0), None) && !like_completeness(None, None), "an unknown completeness is never like");
    assert!(!like_completeness(Some(0.0), Some(0.0)) && !like_completeness(Some(f64::NAN), Some(1.0)), "a capture that kept nothing is like none");
    assert_eq!(COMPLETENESS, "capture_completeness", "the header field montauk writes");
}

#[test]
fn a_round_at_unlike_completeness_withholds_its_captures_readings_and_pairs_its_timings() {
    let means = |metric: &str, cell: &str, groups: &[(&str, f64)]| Means {
        metric: metric.into(),
        cell: cell.into(),
        groups: groups.iter().map(|(g, v)| (g.to_string(), *v)).collect(),
    };
    let (timed, wake, kept) = ("prism_t_p99_us", "prism_t_recorded_w99_us", "prism_t_recorded_completeness");
    let reads = vec![
        vec![
            means(timed, "c", &[("a", 10.0), ("b", 12.0)]),
            means(wake, "c", &[("a", 100.0), ("b", 90.0)]),
            means(kept, "c", &[("a", 0.995), ("b", 0.950)]),
        ],
        vec![
            means(timed, "c", &[("a", 11.0), ("b", 13.0)]),
            means(wake, "c", &[("a", 300.0), ("b", 80.0)]),
            means(kept, "c", &[("a", 0.086), ("b", 0.154)]),
        ],
        vec![means(timed, "c", &[("a", 12.0), ("b", 12.0)]), means(wake, "c", &[("a", 100.0), ("b", 100.0)]), means(kept, "c", &[("a", 0.99)])],
        vec![
            means(wake, "c", &[("a", 50.0), ("b", 60.0)]),
            means(kept, "c", &[("a", 1.0), ("b", 0.9)]),
            means(wake, "d", &[("a", 1.0), ("b", 2.0)]),
        ],
    ];
    let arms = ["a".to_string(), "b".to_string()];
    let captured = [wake.to_string()];
    let got = paired(&reads, &arms, Some(kept), &captured);
    let key = |metric: &str, cell: &str| PairKey { metric: metric.into(), cell: cell.into(), a: "a".into(), b: "b".into() };
    assert_eq!(got.keys, [key(timed, "c"), key(wake, "c"), key(kept, "c"), key(wake, "d")]);
    assert_eq!(
        got.pairs,
        ["0 10 12", "1 100 90", "2 0.995 0.95", "0 11 13", "2 0.086 0.154", "0 12 12", "1 50 60", "2 1 0.9"],
        "the timings pair every round, the completeness pairs as a timing does and the wake pairs at like completeness"
    );
    assert_eq!(
        got.withheld,
        ["1", "1", "3"],
        "the wake at 8.6% against 15.4%, the wake beside a completeness b's draw did not read, and a cell whose draws read none"
    );
    assert_eq!(got.lone, ["2"], "the completeness a round held of one arm alone");
    assert_eq!(paired(&reads[..1], &arms, None, &captured).withheld, ["1"], "a bench that reads no completeness compares no reading of a capture");
}

#[test]
fn a_counter_s_rise_spans_every_series_its_labels_hold() {
    let dir = fixture("rise");
    let montauk = stub(&dir, &format!("printf '%s' '{ROWS}'"));
    let scrapes = dir.join("scrapes");
    let of = |key: &str, value: &str| {
        let labels = [(key.to_string(), value.to_string())];
        collapsed(montauk.as_os_str(), &scrapes, "montauk_pipewire_node_xruns_total", &labels).unwrap()
    };
    let (up, first) = of("node", "prism-stream").expect("the stream's");
    assert_eq!(up, 6.0, "its two captures' rises, 2 and 4");
    assert_eq!(first.label("driver"), Some("alsa_output.pci-0000_0b_00.4.analog-stereo"));
    let (up, _) = of("driver", "alsa_output.pci-0000_0b_00.4.analog-stereo").expect("the driver's nodes");
    assert_eq!(up, 7.0, "both nodes the driver clocks, each its own rise: 6 and 1");
    assert!(of("node", "nothing").is_none());
}

/// montauk's rows for two gauges: Each capture's scrapes read to their mean,
/// the temperature over two captures, and a family of two sensors.
const GAUGES: &str = r#"{"schema_version":1,"rows":[{"metric":"montauk_thermal_cpu_temperature_celsius","labels":{},"capture":"a","version":"9.1.0","commit":"unknown","kind":"gauge","value":62,"scrapes":5,"file":"scrapes/a-1.prom"},{"metric":"montauk_thermal_cpu_temperature_celsius","labels":{},"capture":"b","version":"9.1.0","commit":"unknown","kind":"gauge","value":64,"scrapes":1,"file":"scrapes/b-1.prom"},{"metric":"montauk_x_celsius","labels":{"sensor":"a"},"capture":"a","version":"9.1.0","commit":"unknown","kind":"gauge","value":50,"scrapes":5,"file":"scrapes/a-1.prom"},{"metric":"montauk_x_celsius","labels":{"sensor":"b"},"capture":"a","version":"9.1.0","commit":"unknown","kind":"gauge","value":70,"scrapes":5,"file":"scrapes/a-1.prom"}]}"#;

#[test]
fn a_gauge_reads_its_mean_and_one_series_alone() {
    let dir = fixture("gauge");
    let montauk = stub(&dir, &format!("printf '%s' '{GAUGES}'"));
    let scrapes = dir.join("scrapes");
    assert!(gauge("montauk_thermal_cpu_temperature_celsius") && !gauge("montauk_package_energy_joules_total"));
    let temp = |family: &str, labels: &[(String, String)]| collapsed(montauk.as_os_str(), &scrapes, family, labels);
    let (mean, first) = temp("montauk_thermal_cpu_temperature_celsius", &[]).unwrap().expect("the temperature's");
    assert_eq!(mean, 63.0, "the mean of its two captures' means, 62 and 64, where a counter sums them");
    assert!(first.labels.is_empty(), "a series with no label holds none");
    let err = temp("montauk_x_celsius", &[]).expect_err("two sensors' means summed read nothing");
    assert!(err.contains("montauk_x_celsius is a gauge, and 2 of its series hold the labels given"), "{err}");
    let (one, _) = temp("montauk_x_celsius", &[("sensor".into(), "b".into())]).unwrap().expect("sensor b's");
    assert_eq!(one, 70.0);
}

#[test]
fn the_pipewire_nodes_are_montauk_s_snapshot_s_or_none_without_a_daemon() {
    let dir = fixture("nodes");
    let snapshot = r#"{"cpu":{},"pipewire":{"nodes":[{"id":45,"name":"alsa_output.x","driver":"alsa_output.x","is_driver":true,"xruns":0},{"id":57,"name":"prism-stream","driver":"alsa_output.x","is_driver":false,"xruns":2}]}}"#;
    let body = format!("[ \"$1\" = --json ] && [ \"${{MONTAUK_PIPEWIRE_REMOTE-}}\" = /run/user/1000/pipewire-0 ] || exit 2\nprintf '%s' '{snapshot}'");
    let montauk = stub(&dir, &body);
    let env = [("MONTAUK_PIPEWIRE_REMOTE".into(), "/run/user/1000/pipewire-0".into())];
    let nodes = pipewire_nodes(montauk.as_os_str(), &env).unwrap().expect("a daemon answered");
    let named: Vec<(&str, &str)> = nodes.iter().map(|n| (n.name.as_str(), n.driver.as_str())).collect();
    assert_eq!(named, [("alsa_output.x", "alsa_output.x"), ("prism-stream", "alsa_output.x")]);
    assert!(pipewire_nodes(montauk.as_os_str(), &[]).is_err(), "the remote rides in the env given");
    let bare = stub(&dir, r#"printf '%s' '{"cpu":{}}'"#);
    assert!(pipewire_nodes(bare.as_os_str(), &[]).unwrap().is_none(), "no pipewire section, no daemon");
}

#[test]
fn a_montauk_that_ends_before_it_attaches_says_why() {
    let dir = fixture("refused");
    let spec = Recorder::new(stub(&dir, "echo 'montauk: --trace needs root' >&2; exit 1"), "prism-");
    let err = Recording::start(&spec, &dir.join("draw"), None).err().expect("no recording");
    assert!(err.to_string().contains("--trace needs root"), "{err}");
}

#[test]
fn a_montauk_that_never_attaches_is_stopped_at_its_bound() {
    let dir = fixture("silent");
    // A snapshot still under another name is none, and neither is another's.
    let near = "prev= log=\nfor a in \"$@\"; do case \"$prev\" in --log) log=$a ;; esac; prev=$a; done\n: > \"$log/montauk_1.prom.part\"\n: > \"$log/other.prom\"\n";
    let mut spec = Recorder::new(stub(&dir, &format!("{near}trap 'exit 0' INT\nwhile :; do sleep 0.05; done")), "prism-");
    spec.attach = Duration::from_millis(300);
    let start = Instant::now();
    let err = Recording::start(&spec, &dir.join("draw"), None).err().expect("no recording");
    assert!(err.to_string().contains("not ready within its bound"), "{err}");
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn an_unknown_probe_set_is_refused_before_montauk_starts() {
    let dir = fixture("probe");
    let mut spec = Recorder::new(stub(&dir, "exit 0"), "prism-");
    spec.probes = vec!["kicks".into()];
    let err = Recording::start(&spec, &dir.join("draw"), None).err().expect("refused");
    assert!(err.to_string().contains("no probe set kicks"), "{err}");
    assert!(!dir.join("draw").exists(), "nothing is made for a refused recording");
}

const ENVELOPE: &str = r#"{
  "schema_version": 1,
  "trace": {"path": "x.events", "events": 3959, "dropped_events": 0, "capture_completeness": 0.975},
  "reports": [
    {"name": "sched", "class": "FAST", "verdict": "126k wake2run; p50 9us",
     "wake2run": {"p99_us": 282.794},
     "gauges": [
       {"name": "montauk_analysis_wake2run_us", "value": 9.438, "labels": "quantile=\"0.5\"", "help": "h"},
       {"name": "montauk_analysis_wake2run_us", "value": 282.794, "labels": "quantile=\"0.99\"", "help": "h"},
       {"name": "montauk_analysis_wake2run_tickfloor_pct", "value": 0.02, "help": "h"}
     ]},
    {"name": "locality", "class": "NONE", "verdict": "no cross-CPU migrations captured"},
    {"name": "dispatch-stall", "class": "ORDER-STARVED", "verdict": "1 saturated wakes over the 900us floor; ORDER-STARVED 100%",
     "ceiling": {"p99_passovers": 4},
     "offenders": [
       {"kind": "order-starved", "id": "fb-hub", "metric": "passover_picks", "value": 2, "sev": 2},
       {"kind": "held", "id": "prism-stress", "obj": "cpu3", "metric": "held_ms", "value": 0.5, "sev": 1}
     ]}
  ]
}"#;

#[test]
fn an_envelope_reads_as_montauk_writes_it() {
    let env = Envelope::parse(ENVELOPE.as_bytes()).unwrap();
    assert_eq!(env.trace("capture_completeness"), Some(0.975));
    assert_eq!(env.trace("events"), Some(3959.0));
    assert_eq!(env.trace("path"), None, "a header field that is no number reads as none");
    assert_eq!(env.gauge("sched", "montauk_analysis_wake2run_us", "quantile=\"0.99\""), Some(282.794));
    assert_eq!(env.gauge("sched", "montauk_analysis_wake2run_us", ""), None, "labels match exactly");
    assert_eq!(env.gauge("sched", "montauk_analysis_wake2run_tickfloor_pct", ""), Some(0.02));
    assert_eq!(env.gauge("locality", "montauk_analysis_locality_local_pct", ""), None);
    assert_eq!(env.report("locality").expect("locality").verdict, "no cross-CPU migrations captured");
    assert!(env.report("fractal").is_none());
    let stall = env.report("dispatch-stall").expect("dispatch-stall");
    assert_eq!(stall.class, "ORDER-STARVED");
    let first = &stall.offenders[0];
    assert_eq!(
        (first.id.as_str(), first.kind.as_str(), first.metric.as_str(), first.value),
        ("fb-hub", "order-starved", "passover_picks", Some(2.0)),
        "montauk's ranked causes, most first"
    );
    assert_eq!((first.obj.as_str(), stall.offenders[1].obj.as_str()), ("", "cpu3"), "an object only where montauk names one");
    assert_eq!((first.sev, stall.offenders[1].sev), (2, 1), "each at the severity montauk calls it");
    let bare = Envelope::parse(br#"{"reports": [{"name": "a", "offenders": [{"id": "x"}]}]}"#).unwrap();
    assert_eq!((bare.reports[0].offenders[0].sev, bare.trace("events")), (0, None), "a severity montauk does not give is its lowest, and a header it does not write holds nothing");
    assert!(env.report("locality").expect("locality").offenders.is_empty());
    assert!(Envelope::parse(b"not json").is_err());
}

#[test]
fn analyze_asks_montauk_for_the_reports_narrowed_and_reads_its_envelope() {
    let dir = fixture("analyze");
    let body = format!(
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}/argv'\ncase \"$*\" in *bogus*) echo 'montauk: no report bogus' >&2; exit 2 ;; esac\nprintf '%s' '{ENVELOPE}'",
        dir.display()
    );
    let montauk = stub(&dir, &body);
    let events = dir.join("x.events");
    let env = analyze(montauk.as_os_str(), &events, &["sched", "dispatch-stall"], Some(Narrow::Pid(4242)), false).unwrap();
    assert_eq!(env.gauge("sched", "montauk_analysis_wake2run_us", "quantile=\"0.5\""), Some(9.438));
    let argv = fs::read_to_string(dir.join("argv")).unwrap();
    let expect = format!("--analyze\n{}\n--report\nsched,dispatch-stall\n--pid\n4242\n--json\n", events.display());
    assert_eq!(argv, expect);
    analyze(montauk.as_os_str(), &events, &["sched"], Some(Narrow::Comm("prism-ipc")), false).unwrap();
    let argv = fs::read_to_string(dir.join("argv")).unwrap();
    assert_eq!(argv, format!("--analyze\n{}\n--report\nsched\n--comm\nprism-ipc\n--json\n", events.display()), "a name narrows by --comm");
    analyze(montauk.as_os_str(), &events, &["sched"], None, true).unwrap();
    let argv = fs::read_to_string(dir.join("argv")).unwrap();
    assert_eq!(argv, format!("--analyze\n{}\n--report\nsched\n--redact\n--json\n", events.display()), "montauk hashes the names it reads");
    let err = analyze(montauk.as_os_str(), &events, &["bogus"], None, false).expect_err("montauk refused");
    assert!(err.contains("no report bogus"), "{err}");
}

#[test]
fn a_report_and_the_digest_are_montauk_s_text_its_analysis_kept_beside_the_capture() {
    let dir = fixture("text");
    let body = format!(
        "for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{0}/argv'\nprintf '%s\\n' \"$XDG_CACHE_HOME\" > '{0}/cache'\nprintf 'SYSTEM\\n  cpu x\\n\\n'",
        dir.display()
    );
    let montauk = stub(&dir, &body);
    let (events, draw) = (dir.join("draw").join("events.bin"), dir.join("draw"));
    let argv = || fs::read_to_string(dir.join("argv")).unwrap();
    let text = report_text(montauk.as_os_str(), &events, "thread-ledger", &draw, false).unwrap();
    assert_eq!(text, "SYSTEM\n  cpu x", "montauk's text, its trailing blank lines dropped");
    assert_eq!(argv(), format!("--analyze\n{}\n--report\nthread-ledger\n", events.display()));
    assert_eq!(fs::read_to_string(dir.join("cache")).unwrap().trim(), draw.to_str().unwrap(), "its analysis goes beside the capture");
    report_text(montauk.as_os_str(), &events, "thread-ledger", &draw, true).unwrap();
    assert_eq!(argv(), format!("--analyze\n{}\n--report\nthread-ledger\n--redact\n", events.display()));
    digest_text(montauk.as_os_str(), &draw, &draw, true).unwrap();
    assert_eq!(argv(), format!("--analyze\n{}\n--digest\n--redact\n", draw.display()), "the digest reads the recording's directory");
    digest_text(montauk.as_os_str(), &draw, &draw, false).unwrap();
    assert_eq!(argv(), format!("--analyze\n{}\n--digest\n", draw.display()));
}

/// montauk's answer to a pair query under --stats and --by, as it writes it.
const STATS: &str = r#"{"columns":["pid","latency_ns"],"stats":{"of":"latency_ns","n":90093,"p50":2434,"p99":114396},"per_key":[{"key":[90896],"n":19465,"p50":2254,"p99":60915}],"unanswered":12}"#;

#[test]
fn a_query_s_pooled_stats_are_read_by_name_under_each_narrowing() {
    let dir = fixture("query");
    let body = format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}/argv'\nprintf '%s' '{STATS}'", dir.display());
    let montauk = stub(&dir, &body);
    let events = dir.join("x.events");
    let words: Vec<String> = ["--select", "sched.wakeup", "--by", "pid", "--pair", "wake2run"].map(String::from).to_vec();
    let argv = || fs::read_to_string(dir.join("argv")).unwrap();
    let head = format!("--analyze\n{}\n--select\nsched.wakeup\n--by\npid\n--pair\nwake2run\n", events.display());

    let got = query(montauk.as_os_str(), &events, &words, None, &["n", "p50", "p999"]).unwrap();
    assert_eq!((got["n"], got["p50"]), (Some(90093.0), Some(2434.0)), "the pooled stats, not a key's");
    assert_eq!(got["p999"], None, "a stat montauk gives no number for reads as none");
    assert_eq!(argv(), format!("{head}--stats\nn,p50,p999\n--json\n"));

    query(montauk.as_os_str(), &events, &words, Some(Narrow::Pid(90896)), &["p99"]).unwrap();
    assert_eq!(argv(), format!("{head}--where\npid=90896\n--stats\np99,n\n--json\n"), "a process narrows to the events its own task opens, the count asked for beside any statistic");

    query(montauk.as_os_str(), &events, &words, Some(Narrow::Comm("prism-ipc")), &["p99"]).unwrap();
    let joined = "--intersect\ncomm\n--on\npid=pid\n--on-where\ncomm~prism-ipc\n";
    assert_eq!(argv(), format!("{head}{joined}--stats\np99,n\n--json\n"), "a text narrows to every task that renamed itself to a name holding it");

    // montauk's answer where the query selects no event: A zero for each.
    let empty = stub(&dir, r#"printf '%s' '{"stats":{"of":"runtime_ns","n":0,"sum":0,"min":0,"max":0,"mean":0,"age":0,"p50":0,"p99":0}}'"#);
    let got = query(empty.as_os_str(), &events, &words, None, &["n", "sum", "age", "min", "max", "mean", "p50", "p99"]).unwrap();
    assert_eq!((got["n"], got["sum"], got["age"]), (Some(0.0), Some(0.0), Some(0.0)), "no event is a count, a sum and an age of 0");
    for stat in ["min", "max", "mean", "p50", "p99"] {
        assert_eq!(got[stat], None, "{stat} of no event is no measure of zero");
    }
    let got = query(empty.as_os_str(), &events, &words, None, &["p99"]).unwrap();
    assert_eq!(got.get("p99"), Some(&None), "told from a zero by the count, asked for or not");
    assert!(!got.contains_key("n"), "and the count stays out of an answer that did not ask for it");
    let zero = stub(&dir, r#"printf '%s' '{"stats":{"of":"runtime_ns","n":3,"p50":0,"max":0}}'"#);
    let got = query(zero.as_os_str(), &events, &words, None, &["p50", "max"]).unwrap();
    assert_eq!((got["p50"], got["max"]), (Some(0.0), Some(0.0)), "a zero three events measured stays a zero");

    let refused = stub(&dir, "echo 'montauk: --by: class sched has no field comm' >&2; exit 2");
    let err = query(refused.as_os_str(), &events, &words, None, &["n"]).expect_err("montauk refused");
    assert!(err.contains("has no field comm"), "{err}");
    let garbled = stub(&dir, "printf 'not json'");
    let err = query(garbled.as_os_str(), &events, &words, None, &["n"]).expect_err("no answer");
    assert!(err.contains("montauk's query answer"), "{err}");
}

/// A montauk that writes each question down and answers by what it holds.
fn answering(dir: &Path, cases: &str) -> PathBuf {
    let asked = format!("printf '%s\\n' \"$*\" >> '{}/asked'", dir.display());
    stub(dir, &format!("{asked}\ncase \"$*\" in\n{cases}\nesac"))
}

#[test]
fn a_capture_s_ends_are_montauk_s_two_counts_and_no_row_is_none() {
    let dir = fixture("ends");
    let cases = r#"*"--select exit --count"*) printf '%s' '{"columns":["n"],"rows":[[434]]}' ;;
*) printf '%s' '{"columns":["n"],"rows":[]}' ;;"#;
    let montauk = answering(&dir, cases);
    let events = dir.join("x.events");
    assert_eq!(ends(montauk.as_os_str(), &events).unwrap(), Ends { ended: 434, running: 0 });
    let head = format!("--analyze {}", events.display());
    assert_eq!(
        fs::read_to_string(dir.join("asked")).unwrap(),
        format!("{head} --select exit --count --json\n{head} --select exec --subtract exit --on pid=pid --count --json\n")
    );

    let other = fixture("ends-running");
    let montauk = answering(&other, r#"*) printf '%s' '{"columns":["n"],"rows":[[2]]}' ;;"#);
    assert_eq!(ends(montauk.as_os_str(), &events).unwrap(), Ends { ended: 2, running: 2 });
    let refused = stub(&other, "echo 'montauk: x.events: not a capture' >&2; exit 2");
    assert!(ends(refused.as_os_str(), &events).expect_err("montauk refused").contains("not a capture"));
}

#[test]
fn a_process_began_at_the_image_it_ran_or_else_at_its_fork() {
    let dir = fixture("began");
    let cases = r#"*"--select exec --where pid=48730"*) printf '%s' '{"columns":["pid","ppid","child_pid","comm","filename","exit_code","path","argv","t_ns"],"rows":[[48730,48273,0,"sh","/bin/sh",0,"/bin/sh","/bin/sh -c x",1500000000],[48730,48273,0,"true","/bin/true",0,"/bin/true","/bin/true --now",9786164887]]}' ;;
*"--select fork --where child_pid=48731"*) printf '%s' '{"columns":["pid","ppid","child_pid","comm","filename","exit_code","path","argv","t_ns"],"rows":[[48273,48206,48731,"fb-spawn","",0,"","",9785990398]]}' ;;
*) printf '%s' '{"columns":["pid","ppid","child_pid","comm","filename","exit_code","path","argv","t_ns"],"rows":[]}' ;;"#;
    let montauk = answering(&dir, cases);
    let events = dir.join("x.events");
    let ran = began(montauk.as_os_str(), &events, 48730).unwrap();
    assert_eq!(
        ran,
        Some(Began { parent: 48273, what: "/bin/true --now".into(), ran: true, at: Duration::from_nanos(9_786_164_887) }),
        "the image it ran last"
    );
    let forked = began(montauk.as_os_str(), &events, 48731).unwrap();
    assert_eq!(forked, Some(Began { parent: 48273, what: "fb-spawn".into(), ran: false, at: Duration::from_nanos(9_785_990_398) }));
    assert_eq!(began(montauk.as_os_str(), &events, 7).unwrap(), None, "the capture holds neither");
    let head = format!("--analyze {}", events.display());
    let asked = fs::read_to_string(dir.join("asked")).unwrap();
    assert!(asked.ends_with(&format!("{head} --select exec --where pid=7 --json\n{head} --select fork --where child_pid=7 --json\n")), "{asked}");
}

/// montauk 9.1.0's answers over a capture of a game beside a spawner, cut to
/// five keys and to the threads they name: Its header, the runs of the
/// threads it records no wake of, a child of the tree's that never slept
/// among them, and each thread's names with when it last went by each.
const WHOLE: &str = r#"{"schema_version":1,"trace":{"pattern":"framebench","events":1793142,"dropped_events":0,"capture_completeness":1},"reports":[]}"#;
const HELD: &str = r#"{"columns":["cpu","open.pid","t_ns","latency_ns"],"stats":{"of":"latency_ns","n":34051,"max":61000000},"per_key":[{"key":[0,2165],"n":269,"max":40556372},{"key":[6,1178],"n":58,"max":32752478},{"key":[2,1178],"n":117,"max":35293044},{"key":[4,48901],"n":1,"max":61000000},{"key":[1,311],"n":12,"max":9100000}],"unanswered":5197}"#;
const NAMED: &str = r#"{"columns":["pid","comm","t_ns"],"rows":[[1178,"montauk",167636937],[2165,"chromium",173734331],[22131,"cc1",9503702323],[22131,"x86_64-w64-ming",8844928673],[22134,"collect2",9507067588],[22134,"ld",9517556907]]}"#;

#[test]
fn the_threads_a_capture_woke_none_of_are_read_by_the_longest_each_held_a_cpu() {
    let dir = fixture("holds");
    let cases = format!(
        "*\"--report signals\"*) printf '%s' '{WHOLE}' ;;\n*\"--select sched.switch_in\"*) printf '%s' '{HELD}' ;;\n\
         *\"--select thread_name\"*) printf '%s' '{NAMED}' ;;"
    );
    let montauk = answering(&dir, &cases);
    let events = dir.join("x.events");
    let hold = |cpu: u32, tid: u32, runs: u64, ns: u64| Hold { cpu, tid, runs, longest: Duration::from_nanos(ns) };
    let held = holds_outside(montauk.as_os_str(), &events).unwrap();
    assert_eq!(
        held,
        Holds {
            holds: vec![
                hold(0, 2165, 269, 40_556_372),
                hold(6, 1178, 58, 32_752_478),
                hold(2, 1178, 117, 35_293_044),
                hold(4, 48901, 1, 61_000_000),
                hold(1, 311, 12, 9_100_000)
            ],
            read: 34051,
            unread: 5197,
            dropped: 0
        },
        "a thread and a CPU a row, and montauk's two counts as it gave them"
    );
    let names = thread_names(montauk.as_os_str(), &events).unwrap();
    let named = |tid: u32| names.get(&tid).map(String::as_str);
    assert_eq!((named(1178), named(2165)), (Some("montauk"), Some("chromium")));
    assert_eq!((named(22131), named(22134)), (Some("cc1"), Some("ld")), "a thread that ran an image goes by the name montauk saw latest");
    assert_eq!(names.len(), 4, "one name a thread");
    // The header first, by a report that reads none of the scheduler's
    // events. Then a thread of the tree has a wake and every thread a
    // switch-in, so the switch-ins no wake answers are the threads outside
    // it and those of the tree that never slept, each closed at the next
    // switch-in or idle on its CPU.
    let head = format!("--analyze {}", events.display());
    assert_eq!(
        fs::read_to_string(dir.join("asked")).unwrap(),
        format!(
            "{head} --report signals --json\n\
             {head} --select sched.switch_in --subtract sched.wake2run --on pid=pid --pair switch_in,cpu_idle --by cpu,open.pid --stats n,max --json\n\
             {head} --select thread_name --by pid,comm --last --json\n"
        )
    );

    // The longest first among the threads the caller names, a thread once
    // by its longest run on any CPU: One that began after the caller looked,
    // a child of the tree's or of the load's, is none of them.
    let before = BTreeSet::from([311, 1178, 2165, 9000]);
    assert_eq!(held.longest(&before, 3).unwrap(), [&held.holds[0], &held.holds[2], &held.holds[4]]);
    assert_eq!(held.longest(&before, 1).unwrap(), [&held.holds[0]]);
    assert_eq!(held.longest(&BTreeSet::from([1178]), 3).unwrap(), [&held.holds[2]]);
    assert!(held.longest(&BTreeSet::from([48902]), 3).unwrap().is_empty() && held.longest(&before, 0).unwrap().is_empty());

    // A capture that dropped events reads no run and asks for none: A
    // dropped switch would lengthen the run before it.
    let lossy = fixture("holds-lossy");
    let cases = r#"*"--report signals"*) printf '%s' '{"trace":{"events":900,"dropped_events":8123,"capture_completeness":0.0998},"reports":[]}' ;;"#;
    let montauk = answering(&lossy, cases);
    assert_eq!(holds_outside(montauk.as_os_str(), &events).unwrap(), Holds { dropped: 8123, ..Holds::default() });
    assert_eq!(fs::read_to_string(lossy.join("asked")).unwrap().lines().count(), 1, "the header alone");

    // A capture with no switch-in reads no run, and no name is no error.
    let other = fixture("holds-none");
    let unread = format!(
        "*\"--report signals\"*) printf '%s' '{WHOLE}' ;;\n\
         *\"--select sched.switch_in\"*) printf '%s' '{{\"stats\":{{\"of\":\"latency_ns\",\"n\":0,\"max\":0}},\"per_key\":[],\"unanswered\":0}}' ;;\n\
         *) printf '%s' '{{\"columns\":[\"pid\",\"comm\",\"t_ns\"],\"rows\":[]}}' ;;"
    );
    let montauk = answering(&other, &unread);
    assert_eq!(holds_outside(montauk.as_os_str(), &events).unwrap(), Holds::default());
    assert!(thread_names(montauk.as_os_str(), &events).unwrap().is_empty());
    let refused = stub(&other, "echo 'montauk: x.events: not a capture' >&2; exit 2");
    assert!(holds_outside(refused.as_os_str(), &events).expect_err("montauk refused").contains("not a capture"));
    assert!(thread_names(refused.as_os_str(), &events).expect_err("montauk refused").contains("not a capture"));
}

#[test]
fn anomalies_are_montauk_s_ranking_in_its_order_but_for_the_montauk_that_ranks() {
    let dir = fixture("anomalies");
    // montauk ranks its own process among the rest: The stand-in writes its
    // own pid there, beside a montauk that is another process.
    let rows = concat!(
        r#"{"anomalies":[{"pid":1375,"comm":"chromium","anomaly_score":0.9,"axis":"faults","cpu_pct":34.51,"rss_mb":1057},"#,
        r#"{"pid":%s,"comm":"montauk","anomaly_score":0.85,"axis":"faults","cpu_pct":5.03,"rss_mb":40},"#,
        r#"{"pid":424998,"comm":"montauk","anomaly_score":0.82,"axis":"cpu","cpu_pct":7.31,"rss_mb":61},"#,
        r#"{"pid":1032,"comm":"demiurge","anomaly_score":0.8,"axis":"ctxsw","cpu_pct":2.44,"rss_mb":192},"#,
        r#"{"pid":77,"comm":"last","anomaly_score":0.1,"axis":"cpu","cpu_pct":1.5,"rss_mb":2}],"population":340}"#
    );
    let body = format!("[ \"$1 $2\" = '--anomalies 4' ] || exit 2\nprintf '{rows}' \"$$\"");
    let montauk = stub(&dir, &body);
    let found = anomalies(montauk.as_os_str(), 3).unwrap();
    let seen: Vec<(&str, f64)> = found.iter().map(|a| (a.comm.as_str(), a.cpu_pct)).collect();
    assert_eq!(seen, [("chromium", 34.51), ("montauk", 7.31), ("demiurge", 2.44)], "one more is asked for, and three are left without the one that ranked");
    assert_eq!(found[1].pid, 424998, "a montauk that is another process ran beside the caller's work");
    let refused = stub(&dir, "printf 'montauk: starting\\nmontauk: no snapshot\\n\\n' >&2; exit 1");
    let err = anomalies(refused.as_os_str(), 5).expect_err("montauk refused");
    assert!(err.ends_with(": montauk: no snapshot"), "its last line that says something: {err}");
}

