//! What a bench file reads of a draw, montauk publishes: Each gauge, header
//! number and report a bench's draw names is one montauk's own envelope of a
//! real draw carries, found through the capture lane's reader as a run finds
//! it. A gauge named wrong reads as no value and a report named wrong fails
//! the draw, so without these a misspelling shows only in a traced run.
use std::fs;
use std::path::Path;

use prism_bench::{ArmResult, Bench, Cell, CellResult, Draw, Meta, parse, text};
use prism_capture::{Envelope, LIKE_COMPLETENESS, PROBES, like_completeness};

/// montauk 9.1.0's envelope of one draw of media's paced cell under a
/// sched_ext scheduler, every comm hashed: montauk --analyze DRAW --report
/// sched,dispatch-stall,locality,kick-latency,storm,thread-ledger --redact
/// --json. It carries every gauge a sched_ext draw publishes in those
/// reports, the cold wakes, kicks and storm intervals included.
const ENVELOPE: &[u8] = include_bytes!("fixtures/envelope-media-paced.json");

/// montauk 9.1.0's storm report over its own synthetic capture, which
/// attached no storm probe: montauk --analyze build/captures/synthetic.mtk
/// --report storm --redact --json, in montauk's tree.
const UNPROBED: &[u8] = include_bytes!("fixtures/envelope-synthetic-storm.json");

fn envelope() -> Envelope {
    Envelope::parse(ENVELOPE).expect("montauk's envelope")
}

fn benches() -> Vec<Bench> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../benches");
    let mut benches = Vec::new();
    for entry in fs::read_dir(&dir).expect("the bench files") {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "toml") {
            benches.push(parse(&fs::read_to_string(&path).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
        }
    }
    benches
}

#[test]
fn every_gauge_a_bench_s_draw_reads_is_one_montauk_publishes() {
    let envelope = envelope();
    let p99 = "quantile=\"0.99\"";
    assert!(envelope.gauge("sched", "montauk_analysis_wake2run_us", p99).is_some());
    assert!(envelope.gauge("sched", "montauk_analysis_wake2run_p99_us", "").is_none(), "a name montauk does not publish reads as none");
    assert!(envelope.gauge("dispatch-stall", "montauk_analysis_wake2run_us", p99).is_none(), "and so does a gauge asked of a report that does not publish it");
    let mut read = 0;
    for bench in benches() {
        for r in &bench.draw_readings {
            let (Some(report), Some(gauge)) = (&r.report, &r.gauge) else { continue };
            let labels = if r.labels.is_empty() { String::new() } else { format!("{{{}}}", r.labels) };
            assert!(
                envelope.gauge(report, gauge, &r.labels).is_some(),
                "{}: {} reads {gauge}{labels} from montauk's {report} report, which publishes no such gauge",
                bench.name,
                r.name
            );
            read += 1;
        }
    }
    assert!(read >= 25, "the bench files read {read} gauges");
}

#[test]
fn a_surface_montauk_did_not_measure_reads_as_absence_and_one_it_measured_still_as_its_zero() {
    let storm = benches().into_iter().flat_map(|b| b.draw_readings).find(|r| r.gauge.as_deref() == Some("montauk_analysis_storm_pct"));
    let storm = storm.expect("a bench reads the storm's share");
    let (report, gauge) = (storm.report.as_deref().unwrap(), storm.gauge.as_deref().unwrap());
    assert_eq!(envelope().gauge(report, gauge, &storm.labels), Some(0.0), "the storm probes attached and saw no storm: a zero");
    let unprobed = Envelope::parse(UNPROBED).expect("montauk's envelope");
    assert_eq!(unprobed.gauge(report, "montauk_analysis_storm_captured", ""), Some(0.0));
    assert_eq!(unprobed.gauge(report, gauge, &storm.labels), None, "no storm probe, no share: absence, not a zero");
    assert_eq!(unprobed.report(report).map(|r| r.class.as_str()), Some("NONE"));
    assert_eq!(Envelope::default().gauge(report, gauge, &storm.labels), None, "and an analyzer that gave no envelope reads none");
}

#[test]
fn every_number_a_bench_s_draw_reads_of_its_capture_s_header_is_one_montauk_writes() {
    let envelope = envelope();
    assert!(envelope.trace("capture_completness").is_none(), "a field montauk does not write reads as none");
    let mut read = 0;
    for bench in benches() {
        for r in &bench.draw_readings {
            let Some(field) = &r.capture else { continue };
            assert!(envelope.trace(field).is_some(), "{}: {} reads {field} of the capture's header, which montauk does not write", bench.name, r.name);
            read += 1;
        }
    }
    assert!(read >= 6, "the bench files read {read} numbers of a capture's header");
}

#[test]
fn every_report_a_bench_s_draw_prints_or_concludes_with_is_one_montauk_gives() {
    let envelope = envelope();
    let (mut verdicts, mut printed) = (0, 0);
    for bench in benches() {
        for v in &bench.draw_verdicts {
            assert!(envelope.report(&v.report).is_some_and(|r| !r.verdict.is_empty()), "{}: {} concludes with montauk's {} report, which gives no verdict", bench.name, v.label, v.report);
            if v.offenders > 0 {
                let ranked = envelope.report(&v.report).map_or(0, |r| r.offenders.len());
                assert!(ranked > 0, "{}: {} prints the causes montauk's {} report ranks, and it ranks none", bench.name, v.label, v.report);
            }
            verdicts += 1;
        }
        for r in &bench.draw_reports {
            let Some(report) = &r.report else { continue };
            assert!(envelope.report(report).is_some(), "{}: {} prints montauk's {report} report, which montauk does not give", bench.name, r.label);
            printed += 1;
        }
    }
    assert!(verdicts >= 8 && printed >= 2, "the bench files conclude with {verdicts} verdicts and print {printed} reports");
}

/// montauk answers a report whose probes a capture never armed with a
/// verdict of its own, NONE: Nothing found, where nothing was measured. A
/// verdict of a report that reads the storm probes names them, so it stands
/// under the draws that armed them and under no other.
#[test]
fn a_verdict_stands_only_under_a_draw_that_armed_the_probes_its_report_reads() {
    let unprobed = Envelope::parse(UNPROBED).expect("montauk's envelope");
    assert_eq!(unprobed.report("storm").map(|r| r.class.as_str()), Some("NONE"), "what an unarmed capture would print");
    let mut reads_storm = 0;
    for bench in benches() {
        let traces = || bench.cells.iter().filter_map(|c| c.trace.as_ref());
        for v in &bench.draw_verdicts {
            assert!(v.probes.iter().all(|p| PROBES.contains(&p.as_str())), "{}: {} reads {:?}, and montauk arms {PROBES:?}", bench.name, v.label, v.probes);
            if ["storm", "kick-latency"].contains(&v.report.as_str()) {
                assert_eq!(v.probes, ["storm"], "{}: {} is montauk's {} report, which reads the storm probes", bench.name, v.label, v.report);
                reads_storm += 1;
            }
            for t in traces() {
                assert_eq!(v.stands_under(t), v.probes.iter().all(|p| t.probes.contains(p)), "{}: {}", bench.name, v.label);
            }
            assert!(traces().any(|t| v.stands_under(t)), "{}: {} stands under no draw", bench.name, v.label);
        }
    }
    assert!(reads_storm >= 3, "the bench files hold {reads_storm} verdicts of the storm probes' reports");
    let profile = benches().into_iter().find(|b| b.name == "profile").expect("the profile's file");
    let unarmed = profile.cells.iter().filter_map(|c| c.trace.as_ref()).filter(|t| !t.probes.iter().any(|p| p == "storm")).count();
    let kicks = profile.draw_verdicts.iter().find(|v| v.report == "kick-latency").expect("its kick-latency verdict");
    assert_eq!((profile.cells.len(), unarmed), (7, 5), "five of the profile's seven draws arm no storm probe");
    assert_eq!(profile.cells.iter().filter_map(|c| c.trace.as_ref()).filter(|t| kicks.stands_under(t)).count(), 2);
}

/// The end-user profile's COMPARISON holds two arms' draws to the one check
/// a rounds pass holds two captures to, the capture lane's: A draw's p99
/// wake to run under EEVDF stands beside an arm's with nothing between them
/// at 8.6% against 15.4%, and with how many times better at 99.5% against
/// 95.0%.
#[test]
fn the_profile_s_comparison_holds_two_arms_to_the_capture_lane_s_like_completeness() {
    let profile = benches().into_iter().find(|b| b.name == "profile").expect("the profile's file");
    let cells: Vec<&Cell> = profile.cells.iter().collect();
    let arm = |scheduler: &str, draws: [(f64, f64); 2]| ArmResult {
        scheduler: scheduler.into(),
        cores: 12,
        cells: cells
            .iter()
            .zip(draws)
            .map(|(cell, (wake, kept))| CellResult {
                cell: cell.name.clone(),
                draw_only: true,
                draws: vec![Draw { load: 11, traced: vec![("wake2run_p99_us".into(), Some(wake)), ("completeness".into(), Some(kept))], ..Draw::default() }],
                ..CellResult::default()
            })
            .collect(),
        ..ArmResult::default()
    };
    let arms = [arm("eevdf", [(1730.0, 0.086), (800.0, 0.995)]), arm("scx_panda", [(1515.0, 0.154), (400.0, 0.950)])];
    let meta = Meta {
        version: "0.1.0",
        head: &[],
        kernel: "",
        iterations: 1,
        max_cpus: 12,
        cells: &cells,
        subset: false,
        vars: &[],
        notes: &[],
        info: &[],
        rows: &[],
        not_run: &[],
        like: &like_completeness,
        like_within: LIKE_COMPLETENESS,
    };
    let report = text(&profile, &meta, &arms);
    let lines: Vec<String> = report.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
    let at = lines
        .iter()
        .position(|l| l == "COMPARISON (WAKE2RUN P99 of each recorded draw, lower the better: each arm against eevdf)")
        .unwrap_or_else(|| panic!("{report}"));
    assert_eq!(
        lines[at + 1..at + 6],
        [
            "what an arm stands at against eevdf is said only at like completeness, both captures' known and within 1.25x; past it that is WITHHELD and both readings stay",
            "DRAW eevdf scx_panda",
            "FORK-THREAD THREADS G24 1730us 1515us WITHHELD at 8.6% against 15.4%",
            "FORK-THREAD PROCESSES G24 800us 400us 2.0x better",
            "",
        ],
        "{report}"
    );
}
