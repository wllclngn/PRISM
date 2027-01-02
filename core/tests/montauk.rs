//! montauk's words as PRISM writes them, each command line one way, and what
//! an answer and a refusal of montauk's read as: A stand-in montauk says
//! what it was asked.

mod common;

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::time::{Duration, Instant};

use common::{fixture, program};
use prism_core::child::Captured;
use prism_core::montauk::{self, Words};
use prism_core::tools;

fn said(words: &Words) -> Vec<String> {
    words.argv().iter().map(|word| word.to_string_lossy().into_owned()).collect()
}

/// What montauk answered, a program a sibling test's fork still holds open
/// to write waited out.
fn answered(words: &Words, env: &[(OsString, OsString)]) -> Result<Captured, String> {
    let start = Instant::now();
    loop {
        match words.answer(env) {
            Err(e) if e.contains("busy") && start.elapsed() < Duration::from_secs(2) => std::thread::sleep(Duration::from_millis(10)),
            other => return other,
        }
    }
}

#[test]
fn each_command_line_is_written_one_way() {
    let m = OsStr::new(tools::MONTAUK);
    assert_eq!(said(&Words::snapshot(m).json()), ["montauk", "--json"]);
    assert_eq!(said(&Words::anomalies(m, 4)), ["montauk", "--anomalies", "4"]);
    assert_eq!(said(&Words::processes(m)), ["montauk", "--processes"]);
    assert_eq!(said(&Words::version(m).json()), ["montauk", "--analyze", "--version", "--json"]);

    // A recording: Each part it is asked for in its place, and none of one
    // it is not.
    let whole = Words::trace(m, "pand-,sched", "/r")
        .interval_ms(250)
        .ring("256M")
        .bpf_stats()
        .events_to(Path::new("/r/events.bin"), false)
        .sched_detail(true)
        .classes(Some("io,sched"))
        .syscalls(Some("openat"))
        .path_bytes(Some(96))
        .bpf_lines(true);
    let want = "montauk --trace pand-,sched --log /r --log-interval-ms 250 --trace-ring-bytes 256M --bpf-stats --trace-out /r/events.bin --sched-detail \
                --trace-classes io,sched --trace-syscalls openat --trace-path-bytes 96 --bpf-lines";
    assert_eq!(said(&whole).join(" "), want);
    let bare = Words::trace(m, "x", "/r").events_to(Path::new("/dev/vport0p2"), true).sched_detail(false).classes(None).syscalls(None).path_bytes(None).bpf_lines(false);
    assert_eq!(said(&bare).join(" "), "montauk --trace x --log /r --stream-out /dev/vport0p2", "a stream leaves by an option of its own");
    let scrapes = Words::scrapes(m, Path::new("/s")).interval_ms(1000).thermal_ms(500);
    assert_eq!(said(&scrapes.clone().pmu(true)).join(" "), "montauk --headless --log /s --log-interval-ms 1000 --thermal-interval-ms 500 --pmu-system");
    assert_eq!(said(&scrapes.pmu(false)).join(" "), "montauk --headless --log /s --log-interval-ms 1000 --thermal-interval-ms 500");

    // The analyzer: Over each file it is given, its reports, its rows and a
    // query's words.
    let rows = Words::analyze(m, ["a.prom", "b.prom"]);
    assert_eq!(said(&rows.clone().rows(Some("ctx")).redact(true).json()).join(" "), "montauk --analyze a.prom b.prom --rows --metric ctx --redact --json");
    assert_eq!(said(&rows.rows(None).redact(false).json()).join(" "), "montauk --analyze a.prom b.prom --rows --json");
    let over = Words::analyze(m, ["x.events"]);
    assert_eq!(said(&over.clone().reports(&["sched", "locality"]).pid(7)).join(" "), "montauk --analyze x.events --report sched,locality --pid 7");
    assert_eq!(said(&over.clone().reports(&[]).comm("fb-").digest()).join(" "), "montauk --analyze x.events --comm fb- --digest", "no report named is every report");
    let held = over.clone().select("sched.switch_in").subtract("sched.wake2run").on("pid=pid").paired("switch_in,cpu_idle").by("cpu,open.pid").stats("n,max").json();
    let want = "montauk --analyze x.events --select sched.switch_in --subtract sched.wake2run --on pid=pid --pair switch_in,cpu_idle --by cpu,open.pid --stats n,max --json";
    assert_eq!(said(&held).join(" "), want);
    let narrowed = over.query(["--select", "exec"]).intersect("comm").on("pid=pid").on_where("comm~fb").holding("pid=7").count().last();
    assert_eq!(said(&narrowed).join(" "), "montauk --analyze x.events --select exec --intersect comm --on pid=pid --on-where comm~fb --where pid=7 --count --last");

    // The words a user's own are held against are the ones written.
    let named = [montauk::SELECT, montauk::STATS, montauk::JSON, montauk::INTERSECT, montauk::SUBTRACT, montauk::TRACE, montauk::TRACE_OUT];
    assert_eq!(named, ["--select", "--stats", "--json", "--intersect", "--subtract", "--trace", "--trace-out"]);
}

#[test]
fn a_guest_s_first_process_is_given_its_recording_a_word_a_line() {
    let want = "attached=eBPF trace attached\nword=/bin/montauk\nword=--headless\nword=--trace\nword={pattern}\nword=--sched-detail\nword=--trace-ring-bytes\nword=64M\n\
                word=--log\nword={log}\nword=--log-interval-ms\nword=1000\nstreamed=--stream-out\nstreamed={capture}\n";
    assert_eq!(Words::guest("/bin/montauk", "64M", 1000), want);
    assert_eq!((montauk::GUEST_PATTERN, montauk::GUEST_LOG, montauk::GUEST_CAPTURE, montauk::ATTACHED), ("{pattern}", "{log}", "{capture}", "eBPF trace attached"));
}

#[test]
fn an_answer_is_what_montauk_printed_and_a_refusal_its_last_line() {
    let dir = fixture("montauk-answer");
    let stub = dir.join("montauk");
    let body = "#!/bin/sh\ncase \"$2\" in\nrefused) echo 'montauk: reading it' >&2; echo 'montauk: no such capture' >&2; exit 3 ;;\nmute) exit 1 ;;\nesac\nprintf '%s|%s' \"$*\" \"$KEPT\"\n";
    program(&stub, body);
    let over = |what: &str| Words::analyze(stub.as_os_str(), [what]);

    // Its answer whole, run with what it is given beside PRISM's own.
    let out = answered(&over("x.events").json(), &[("KEPT".into(), "beside".into())]).unwrap();
    assert_eq!((String::from_utf8_lossy(&out.stdout).as_ref(), out.ended.code), ("--analyze x.events --json|beside", Some(0)));

    // A refusal names the mode asked, how it ended and the last line it said.
    assert_eq!(answered(&over("refused"), &[]).unwrap_err(), "montauk --analyze exited 3: montauk: no such capture");
    assert_eq!(answered(&over("mute"), &[]).unwrap_err(), "montauk --analyze exited 1: ");
    let absent = Words::analyze(dir.join("absent").as_os_str(), ["x"]);
    assert!(answered(&absent, &[]).unwrap_err().starts_with("montauk --analyze did not run: "));
}
