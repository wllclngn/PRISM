mod common;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{SEEN, fixture, seen_after};
use prism_core::child;
use prism_core::kmsg::{Event, Summary, classify, redact_task};
use prism_sched::{KernelLog, Watch, ejected_marker};

/// A runnable task stall as the kernel logs it, its disable first and the
/// stalled task after.
const STALL_DISABLED: &str = "sched_ext: BPF scheduler \"scx_one\" disabled (runnable task stall)";
const STALL_TASK: &str = "sched_ext: scx_one: kworker/1:4[707673] failed to run for 10.323s";

fn append(path: &Path, text: &str) {
    OpenOptions::new().append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
}

fn record(seq: u64, msg: &str) -> String {
    format!("6,{seq},{},-;{msg}\n", seq * 1000)
}

/// Whether a wait on the watch's word runs 150 ms with nothing told.
fn quiet(watch: &Watch) -> bool {
    let start = Instant::now();
    child::wait_any([], &[watch.event()], Duration::from_millis(150));
    start.elapsed() >= Duration::from_millis(150)
}

#[test]
fn a_wait_on_the_watch_ends_as_the_kernel_logs_its_next_line() {
    let path = fixture("kmsg-event").join("kmsg");
    fs::write(&path, record(1, "before the run")).unwrap();
    let mut watch = Watch::open(&path).unwrap();
    assert!(quiet(&watch), "nothing is told of a log the kernel wrote nothing to");

    let logged = path.clone();
    let seen = seen_after(move || append(&logged, &record(2, STALL_TASK)), || child::wait_any([], &[watch.event()], Duration::from_secs(5)));
    assert!(seen < SEEN, "the wait ends as the line is logged: {seen:?}");
    assert_eq!(watch.check().unwrap(), Some(STALL_TASK));
    assert!(quiet(&watch), "and a line read is told no more");
}

#[test]
fn the_log_reads_from_where_it_stood_when_opened() {
    let path = fixture("kmsg-open").join("kmsg");
    fs::write(&path, record(1, "before the run")).unwrap();
    let mut log = KernelLog::open(&path).unwrap();
    assert!(log.read().unwrap().is_empty());
    append(&path, &record(2, "first; with a semicolon"));
    append(&path, " SUBSYSTEM=cpu\n DEVICE=+cpu:1\n");
    append(&path, &record(3, "second"));
    assert_eq!(log.read().unwrap(), vec!["first; with a semicolon", "second"]);
    assert!(log.read().unwrap().is_empty());
}

#[test]
fn a_partial_record_waits_for_its_newline() {
    let path = fixture("kmsg-partial").join("kmsg");
    fs::write(&path, "").unwrap();
    let mut log = KernelLog::open(&path).unwrap();
    append(&path, "6,1,1000,-;half");
    assert!(log.read().unwrap().is_empty());
    append(&path, " a line\n");
    assert_eq!(log.read().unwrap(), vec!["half a line"]);
}

#[test]
fn stalls_and_faulted_disables_are_crashes_and_a_clean_disable_is_not() {
    for stall in [STALL_DISABLED, STALL_TASK] {
        assert_eq!(classify(stall), Some(Event::Crash(stall.into())));
    }
    for marker in ["(runtime error)", "(timeout)", "errored"] {
        let msg = format!("sched_ext: BPF scheduler \"scx_one\" disabled {marker}");
        assert_eq!(classify(&msg), Some(Event::Disabled { msg: msg.clone(), fault: true }), "{marker}");
    }
    let clean = "sched_ext: BPF scheduler \"scx_one\" disabled (unregistered from user space)";
    assert_eq!(classify(clean), Some(Event::Disabled { msg: clean.into(), fault: false }));
    assert_eq!(classify("usb 1-2: new high-speed USB device"), None);
    assert_eq!(classify("eth0: link disabled"), None, "a disable names sched_ext");
}

#[test]
fn a_watch_keeps_the_first_crash_and_every_message() {
    let path = fixture("kmsg-watch").join("kmsg");
    fs::write(&path, "").unwrap();
    let mut watch = Watch::open(&path).unwrap();
    assert_eq!(watch.check().unwrap(), None);

    let clean = "sched_ext: BPF scheduler \"scx_one\" disabled (unregistered from user space)";
    append(&path, &record(1, clean));
    assert_eq!(watch.check().unwrap(), None, "a clean disable is no crash");

    let fault = "sched_ext: BPF scheduler \"scx_one\" disabled (runtime error)";
    append(&path, &record(2, fault));
    append(&path, &record(3, STALL_DISABLED));
    assert_eq!(watch.check().unwrap(), Some(fault), "the first crash is kept");
    assert_eq!(watch.crash(), Some(fault));
    let saved = path.with_file_name("dmesg.log");
    assert_eq!(watch.save(&saved, "scx_one", None).unwrap().messages, 3);

    let stalled = fixture("kmsg-stall").join("kmsg");
    fs::write(&stalled, "").unwrap();
    let mut watch = Watch::open(&stalled).unwrap();
    append(&stalled, &(record(1, STALL_DISABLED) + &record(2, STALL_TASK)));
    assert_eq!(watch.check().unwrap(), Some(STALL_DISABLED), "a stall's crash is its disable, which names no task");
    let saved = stalled.with_file_name("dmesg.log");
    watch.save(&saved, "scx_one", None).unwrap();
    assert_eq!(fs::read_to_string(&saved).unwrap(), format!("{STALL_DISABLED}\n{STALL_TASK}\n"));
}

#[test]
fn a_redacting_watch_hashes_the_task_a_stall_names_as_montauk_hashes_a_comm() {
    // FNV-1a 64 of "a" is 0xaf63dc4c8601ec8c, FNV's own vector.
    assert_eq!(redact_task("sched_ext: scx_one: a[7] failed to run for 10.323s"), "sched_ext: scx_one: comm#8601ec8c[7] failed to run for 10.323s");
    let hashed = redact_task(STALL_TASK);
    let name = hashed.strip_prefix("sched_ext: scx_one: comm#").and_then(|r| r.strip_suffix("[707673] failed to run for 10.323s"));
    assert!(name.is_some_and(|h| h.len() == 8 && h.chars().all(|c| c.is_ascii_hexdigit())), "{hashed}");
    let spaced = redact_task("sched_ext: scx_one: Web: Content[9] failed to run for 31.000s");
    assert!(spaced.starts_with("sched_ext: scx_one: comm#") && !spaced.contains("Web"), "a name with a space and a colon goes whole: {spaced}");
    assert_ne!(redact_task("sched_ext: scx_one: b[7] failed to run for 1s"), redact_task("sched_ext: scx_one: a[7] failed to run for 1s"));
    for plain in [STALL_DISABLED, "sched_ext: scx_one: dispatch to non-existent DSQ 0x42"] {
        assert_eq!(redact_task(plain), plain, "names no stalled task");
    }

    let dir = fixture("kmsg-redact");
    let path = dir.join("kmsg");
    fs::write(&path, "").unwrap();
    let mut watch = Watch::open(&path).unwrap().redacting(true);
    append(&path, &record(1, STALL_TASK));
    assert_eq!(watch.check().unwrap(), Some(hashed.as_str()), "a stall seen without its disable names no task");
    assert_eq!(watch.crash(), Some(hashed.as_str()));
    let saved = dir.join("out/dmesg.log");
    watch.save(&saved, "scx_one", None).unwrap();
    assert_eq!(fs::read_to_string(&saved).unwrap(), format!("{STALL_TASK}\n"), "the saved log is the kernel's own");
}

#[test]
fn a_summary_counts_what_names_the_scheduler_or_a_fault() {
    let dir = fixture("kmsg-summary");
    let path = dir.join("kmsg");
    fs::write(&path, "").unwrap();
    let mut watch = Watch::open(&path).unwrap();
    for (n, msg) in [
        "usb 1-2: new high-speed USB device",
        "scx_one: attached to 12 CPUs",
        "sched_ext: scx_one: dispatch to non-existent DSQ 0x42",
        "sched_ext: scx_one: task 123 has zero slice",
        "BUG: kernel NULL pointer dereference",
        "RIP: 0010:do_thing+0x12/0x40",
        "Call Trace:",
    ]
    .iter()
    .enumerate()
    {
        append(&path, &record(n as u64, msg));
    }
    let saved = dir.join("out/dmesg.log");
    let summary = watch.save(&saved, "scx_one", None).unwrap();
    assert_eq!(summary, Summary { messages: 7, relevant: 6, crashes: 1, zero_slices: 1, panics: 2 });
    let kept = fs::read_to_string(&saved).unwrap();
    assert_eq!(kept.lines().count(), 7);
    assert!(kept.starts_with("usb 1-2: new high-speed USB device\n"));
}

#[test]
fn a_quiet_kernel_writes_no_file() {
    let dir = fixture("kmsg-quiet");
    let path = dir.join("kmsg");
    fs::write(&path, record(1, "before")).unwrap();
    let mut watch = Watch::open(&path).unwrap();
    let saved = dir.join("dmesg.log");
    assert_eq!(watch.save(&saved, "scx_one", None).unwrap(), Summary::default());
    assert!(!saved.exists());
}

#[test]
fn the_ejection_marker_is_a_safe_prometheus_sample() {
    assert_eq!(
        ejected_marker("scx_one", "its process exited 1", "ipc", 12),
        "montauk_scx_ejected{scheduler=\"scx_one\",reason=\"its process exited 1\",phase=\"ipc\",cores=\"12\"} 1"
    );
    assert_eq!(
        ejected_marker("scx\\one", "fell through to \"x\"\nnext", "a\"b", 2),
        "montauk_scx_ejected{scheduler=\"scx one\",reason=\"fell through to 'x' next\",phase=\"a'b\",cores=\"2\"} 1"
    );
    let long = "r".repeat(400);
    let marker = ejected_marker("scx_one", &long, "storm", 12);
    assert!(marker.contains(&format!("reason=\"{}\"", "r".repeat(160))));
    assert!(!marker.contains(&"r".repeat(161)));
}
