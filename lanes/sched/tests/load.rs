mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Ends, FAILS, SEEN, STUB, STUBBORN, fake_sched_ext, fixture, program, set_ops, signal, spec, stub_argv};
use prism_core::boxlock::BoxLock;
use prism_core::child;
use prism_core::{SIGINT, SIGKILL, SIGTERM};
use prism_sched::{LoadError, LoadSpec, Record, SchedExt, load, unload};

/// Have sched_ext name `ops` as `wait` runs: How long past the change the
/// wait went on.
fn seen_after(sx: &SchedExt, ops: &'static str, wait: impl FnOnce()) -> Duration {
    let writer = sx.clone();
    common::seen_after(move || set_ops(&writer, ops), wait)
}

#[test]
fn sched_ext_reads_as_the_kernel_lays_it_out() {
    let sx = fake_sched_ext(&fixture("sysfs"));
    assert_eq!(sx.ops(), None);
    assert_eq!(sx.arm(), "eevdf");
    assert_eq!(sx.state().as_deref(), Some("enabled"));
    set_ops(&sx, "scx_one\n");
    assert_eq!(sx.ops().as_deref(), Some("scx_one"));
    assert_eq!(sx.arm(), "scx_one");
    assert_eq!(
        sx.events(),
        vec![
            ("SELECT_CPU_FALLBACK".to_string(), 3),
            ("DISPATCH_LOCAL_DSQ_OFFLINE".to_string(), 0),
            ("BYPASS_DURATION".to_string(), 12345),
        ]
    );
    let absent = prism_sched::SchedExt::at("/nonexistent/prism/sched_ext");
    assert_eq!((absent.ops(), absent.state(), absent.arm()), (None, None, "eevdf".to_string()));
    assert!(absent.events().is_empty());
}

#[test]
fn a_wait_ends_as_sched_ext_lets_its_scheduler_go_or_gives_up_at_its_bound() {
    let sx = fake_sched_ext(&fixture("sysfs-wait"));
    set_ops(&sx, "scx_late");
    let late = seen_after(&sx, "", || assert!(sx.wait_unloaded(Duration::from_secs(5))));
    assert!(late < SEEN, "the wait ends as the scheduler goes: {late:?}");
    set_ops(&sx, "scx_stays");
    let start = Instant::now();
    assert!(!sx.wait_unloaded(Duration::from_millis(200)));
    assert!(start.elapsed() >= Duration::from_millis(200));
}

#[test]
fn a_wait_ends_as_sched_ext_names_a_scheduler_or_gives_up_at_its_bound() {
    let sx = fake_sched_ext(&fixture("sysfs-back"));
    let late = seen_after(&sx, "scx_back\n", || assert!(sx.wait_loaded("scx_back", Duration::from_secs(5))));
    assert!(late < SEEN, "the wait ends as the scheduler is named: {late:?}");
    set_ops(&sx, "scx_other");
    let start = Instant::now();
    assert!(!sx.wait_loaded("scx_back", Duration::from_millis(200)));
    assert!(start.elapsed() >= Duration::from_millis(200));

    // A scheduler gone for another is gone, as one gone for none is.
    let late = seen_after(&sx, "scx_back\n", || assert!(sx.wait_left("scx_other", Duration::from_secs(5))));
    assert!(late < SEEN, "the wait ends as the scheduler is let go: {late:?}");
    assert!(sx.wait_left("scx_other", Duration::ZERO), "what holds at the start needs no wait");
    let start = Instant::now();
    assert!(!sx.wait_left("scx_back", Duration::from_millis(200)));
    assert!(start.elapsed() >= Duration::from_millis(200));
}

#[test]
fn a_load_ends_as_sched_ext_names_its_scheduler() {
    let dir = fixture("load-seen");
    let sx = fake_sched_ext(&dir);
    let script = "trap 'printf \"\" > \"$1/root/ops\"; exit 0' INT TERM
sleep 0.13
printf '%s\\n' \"$2\" > \"$1/root/ops\"
while :; do sleep 0.05; done";
    let loaded = load(&sx, spec(stub_argv(script, &sx, "stub_seen"), &dir)).unwrap();
    let late = fs::metadata(sx.ops_file()).unwrap().modified().unwrap().elapsed().unwrap_or_default();
    assert_eq!(loaded.ops(), "stub_seen");
    assert!(late < SEEN, "the load ends as its scheduler registers: {late:?}");
    assert!(loaded.stop(&sx, Duration::from_secs(5)).unregistered);
}

#[test]
fn a_load_waits_for_sched_ext_to_name_it_and_a_stop_lets_it_go() {
    let dir = fixture("load");
    let sx = fake_sched_ext(&dir);
    let mut s = spec(stub_argv(STUB, &sx, "stub_sched"), &dir);
    s.mode = Some("bench".into());
    let mut loaded = load(&sx, s).unwrap();
    assert_eq!(loaded.ops(), "stub_sched");
    assert_eq!(loaded.mode(), Some("bench"));
    assert!(child::group_alive(loaded.pid()));
    assert_eq!(loaded.ejected(&sx), None);

    let moved = dir.join("filed/stub_sched/sched.stdout");
    loaded.move_stdout(&moved, None).unwrap();
    assert_eq!(loaded.stdout(), moved);

    let stderr = dir.join("sched.stderr");
    assert_eq!(fs::read_to_string(&stderr).unwrap(), "stub: starting\n");
    let pid = loaded.pid();
    let out = loaded.stop(&sx, Duration::from_secs(5));
    assert_eq!(out.ops, "stub_sched");
    assert_eq!(out.sent, Some(SIGINT));
    assert_eq!(out.exit.as_ref().and_then(|e| e.code), Some(0), "the stub unregisters and exits 0");
    assert!(out.unregistered);
    assert_eq!(out.events.len(), 3, "the counters are read before the stop");
    assert!(!child::group_alive(pid));
    assert_eq!(fs::read_to_string(&moved).unwrap(), "stub: out\n", "the stdout follows its move and stays");
    assert!(!stderr.exists(), "its stderr goes with it at the stop");
}

#[test]
fn a_stop_sends_the_spec_s_signal_and_one_file_takes_both_streams() {
    let dir = fixture("load-term");
    let sx = fake_sched_ext(&dir);
    let script = "trap 'echo \"stub: got TERM\"; printf \"\" > \"$1/root/ops\"; exit 0' TERM
trap 'printf \"\" > \"$1/root/ops\"; exit 7' INT
echo 'stub: starting' >&2
sleep 0.3
echo 'stub: out'
printf '%s\\n' \"$2\" > \"$1/root/ops\"
while :; do sleep 0.05; done";
    let both = dir.join("out/sched.log");
    let s = LoadSpec { stop_signal: SIGTERM, ..spec(stub_argv(script, &sx, "stub_term"), &dir) };
    let s = LoadSpec { stderr: both.clone(), stdout: both.clone(), ..s };
    let before = Instant::now();
    let loaded = load(&sx, s).unwrap();
    assert!(loaded.started() >= before && loaded.started() + Duration::from_millis(250) <= Instant::now(), "its start, ahead of its attach");
    let out = loaded.stop(&sx, Duration::from_secs(5));
    assert_eq!(out.sent, Some(SIGTERM));
    assert_eq!(out.exit.as_ref().and_then(|e| e.code), Some(0), "TERM, not INT, which would exit 7");
    assert_eq!(fs::read_to_string(&both).unwrap(), "stub: starting\nstub: out\nstub: got TERM\n", "both streams, in the order written");
}

#[test]
fn a_scheduler_that_exits_first_fails_with_its_stderr() {
    let dir = fixture("load-fails");
    let sx = fake_sched_ext(&dir);
    match load(&sx, spec(stub_argv(FAILS, &sx, "never"), &dir)) {
        Err(LoadError::Failed { why, tail }) => {
            assert_eq!(why, "exited 1 before it was ready");
            assert_eq!(tail, "probe: no BPF here\nprobe: giving up");
        }
        Err(e) => panic!("{e}"),
        Ok(l) => panic!("loaded {}", l.ops()),
    }
    assert!(!dir.join("sched.stderr").exists(), "the tail read, its stderr goes with the load that failed");
    let err = load(&sx, spec(stub_argv(FAILS, &sx, "never"), &dir)).err().unwrap();
    assert_eq!(err.to_string(), "the scheduler did not load: It exited 1 before it was ready");
}

#[test]
fn a_scheduler_that_never_registers_is_stopped_at_its_bound() {
    let dir = fixture("load-timeout");
    let sx = fake_sched_ext(&dir);
    let mut s = spec(vec!["sleep".into(), "30".into()], &dir);
    s.activate = Duration::from_millis(300);
    let start = Instant::now();
    let err = load(&sx, s).err().unwrap();
    assert!(matches!(&err, LoadError::Failed { why, .. } if why == "not ready within its bound"), "{err}");
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_scheduler_already_loaded_must_unregister_first() {
    let dir = fixture("load-busy");
    let sx = fake_sched_ext(&dir);
    set_ops(&sx, "scx_other\n");
    let marker = dir.join("started");
    let argv = vec!["touch".into(), marker.clone().into_os_string()];
    let err = load(&sx, spec(argv, &dir)).err().unwrap();
    assert!(matches!(&err, LoadError::Busy(ops) if ops == "scx_other"), "{err}");
    assert!(!marker.exists(), "nothing is started while another holds sched_ext");

    let writer = sx.clone();
    let leaves = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        set_ops(&writer, "");
    });
    let mut s = spec(stub_argv(STUB, &sx, "stub_sched"), &dir);
    s.stale = Duration::from_secs(5);
    let loaded = load(&sx, s).unwrap();
    leaves.join().unwrap();
    assert_eq!(loaded.ops(), "stub_sched");
    assert!(loaded.stop(&sx, Duration::from_secs(5)).unregistered);
}

/// sched_ext runs one scheduler, so a run that has one loaded holds a lock
/// for as long as it is: A second load is refused at once and starts nothing,
/// where it would wait out a stale scheduler's bound and then read the first
/// run's scheduler as its own.
#[test]
fn a_load_is_refused_while_another_holds_sched_exts_one_scheduler() {
    let dir = fixture("load-one");
    let sx = fake_sched_ext(&dir);
    let one = dir.join("run/scheduler.lock");
    let first = LoadSpec { one: Some(one.clone()), ..spec(stub_argv(STUB, &sx, "stub_first"), &dir) };
    let mut loaded = load(&sx, first).unwrap();

    let marker = dir.join("started");
    let second = LoadSpec {
        one: Some(one.clone()),
        stale: Duration::from_secs(30),
        stderr: dir.join("second.stderr"),
        ..spec(vec!["touch".into(), marker.clone().into_os_string()], &dir)
    };
    let before = Instant::now();
    let err = load(&sx, second).err().unwrap();
    assert!(before.elapsed() < Duration::from_secs(5), "refused, and not waited for");
    assert!(matches!(&err, LoadError::Taken(Some(by)) if by.pid == std::process::id()), "{err}");
    assert_eq!(
        err.to_string(),
        format!(
            "another PRISM run (pid {}) holds sched_ext for its own arm, a scheduler it loaded or EEVDF: Two runs cannot each choose what sched_ext runs",
            std::process::id()
        )
    );
    assert!(!marker.exists(), "nothing is started");
    assert_eq!(loaded.ejected(&sx), None, "the first holds on");

    // Its stop lets the lock go with the scheduler, and the next load takes
    // both. A child that a test beside this one starts holds every
    // descriptor of this process until its exec, the lock's among them, so
    // here a lock is free a moment after it is let go.
    assert!(loaded.stop(&sx, Duration::from_secs(5)).unregistered);
    let mut third = None;
    common::wait_for(Duration::from_secs(5), Duration::from_millis(5), || {
        let next = LoadSpec { one: Some(one.clone()), ..spec(stub_argv(STUB, &sx, "stub_third"), &dir) };
        match load(&sx, next) {
            Ok(loaded) => third = Some(loaded),
            Err(LoadError::Taken(_)) => {}
            Err(e) => panic!("{e}"),
        }
        third.is_some()
    });
    let loaded = third.expect("the next load takes the lock");
    assert_eq!(loaded.ops(), "stub_third");
    // A scheduler left for a later process holds no lock: Its record names
    // it from there.
    let record = loaded.detach();
    let _ends = Ends::with(record.pid);
    let free = common::wait_for(Duration::from_secs(5), Duration::from_millis(5), || BoxLock::try_take(&one, None).unwrap().is_some());
    assert!(free, "a detached scheduler's lock is free");
    assert!(unload(&sx, &record, Duration::from_millis(500), Duration::from_secs(5)).unregistered);
}

#[test]
fn a_spawn_that_cannot_start_is_a_spawn_error() {
    let dir = fixture("load-spawn");
    let sx = fake_sched_ext(&dir);
    let err = load(&sx, spec(vec!["/nonexistent/prism-scheduler".into()], &dir)).err().unwrap();
    assert!(matches!(err, LoadError::Spawn(_)), "{err}");
}

/// A scheduler runs as root, so its program is one no other user could
/// have changed: Where the file, or a folder on the way to it, can be
/// written by its group or by others, nothing is started and nothing is
/// made for it. The same program loads once it is closed to them.
#[test]
fn a_scheduler_whose_program_others_could_have_changed_is_not_loaded() {
    let dir = fixture("load-loose");
    let sx = fake_sched_ext(&dir);
    let sched = dir.join("held/sched");
    program(&sched, &format!("#!/bin/sh\n{STUB}\n"));
    let argv = || vec![sched.clone().into_os_string(), sx.root().as_os_str().to_owned(), "stub_file".into()];
    let only = "PRISM loads a scheduler only from a file that no one but root or you could have changed";
    for (loose, mode) in [(sched.clone(), 0o775), (sched.clone(), 0o757), (dir.join("held"), 0o777)] {
        let before = fs::metadata(&loose).unwrap().permissions();
        fs::set_permissions(&loose, fs::Permissions::from_mode(mode)).unwrap();
        let refused = dir.join(format!("refused-{mode:o}"));
        let err = load(&sx, spec(argv(), &refused)).err();
        fs::set_permissions(&loose, before).unwrap();
        let err = err.expect("a program others can write is no scheduler's");
        assert!(matches!(err, LoadError::Spawn(_)), "{err}");
        assert_eq!(err.to_string(), format!("the scheduler did not start: {} can be written by its group or by others: {only}", loose.display()));
        assert_eq!(sx.ops(), None, "nothing registered");
        assert!(!refused.exists(), "nothing is made for a load that is refused");
    }
    let loaded = load(&sx, spec(argv(), &dir)).unwrap();
    assert_eq!(loaded.ops(), "stub_file");
    assert!(loaded.stop(&sx, Duration::from_secs(5)).unregistered);
}

#[test]
fn an_ejection_is_read_from_the_kernel_not_only_the_process() {
    let dir = fixture("eject");
    let sx = fake_sched_ext(&dir);
    let mut loaded = load(&sx, spec(stub_argv(STUB, &sx, "stub_sched"), &dir)).unwrap();
    set_ops(&sx, "");
    assert_eq!(loaded.ejected(&sx).as_deref(), Some("fell through to EEVDF"));
    set_ops(&sx, "scx_intruder\n");
    assert_eq!(loaded.ejected(&sx).as_deref(), Some("fell through to 'scx_intruder' (expected 'stub_sched')"));
    set_ops(&sx, "stub_sched\n");
    assert_eq!(loaded.ejected(&sx), None);

    signal(loaded.pid(), "TERM");
    let mut why = None;
    common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || {
        why = loaded.ejected(&sx);
        why.as_deref().is_some_and(|w| w.starts_with("its process"))
    });
    assert_eq!(why.as_deref(), Some("its process exited 0"));
    let out = loaded.stop(&sx, Duration::from_millis(500));
    assert!(out.events.is_empty(), "an ejected scheduler's counters are not its own");
    assert_eq!(out.sent, None, "nothing is signalled once it ended");
}

#[test]
fn a_scheduler_that_ignores_sigint_is_killed_and_the_unregister_is_reported() {
    let dir = fixture("stubborn");
    let sx = fake_sched_ext(&dir);
    let loaded = load(&sx, spec(stub_argv(STUBBORN, &sx, "stub_stubborn"), &dir)).unwrap();
    let pid = loaded.pid();
    let out = loaded.stop(&sx, Duration::from_millis(300));
    assert_eq!(out.sent, Some(SIGKILL));
    assert!(!out.unregistered, "no kernel clears the fake ops file after a kill");
    assert!(!child::group_alive(pid));
}

fn record(dir: &std::path::Path) -> Record {
    Record {
        pid: 4242,
        start: 987654,
        ops: "scx_one".into(),
        mode: Some("bench".into()),
        argv: vec!["/usr/bin/scx_one".into(), "--weird\\arg".into(), "two\nlines".into()],
        stdout: dir.join("out.stdout"),
        stderr: dir.join("err.stderr"),
        unit: None,
    }
}

#[test]
fn a_record_survives_its_round_trip() {
    let dir = fixture("record");
    let rec = Record { unit: Some("scx_box.service".into()), ..record(&dir) };
    assert_eq!(Record::parse(&rec.render()), Some(rec.clone()));
    let plain = Record { mode: None, argv: vec![], unit: None, ..rec.clone() };
    assert_eq!(Record::parse(&plain.render()), Some(plain));

    let path = dir.join("run/loaded");
    assert_eq!(Record::read(&path).unwrap(), None);
    rec.write(&path).unwrap();
    assert_eq!(Record::read(&path).unwrap(), Some(rec));
    assert!(!path.with_extension("tmp").exists());

    fs::write(&path, "pid=1\nops=x\n").unwrap();
    assert_eq!(Record::read(&path).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    for text in ["pid=4242\n", "pid=4242\nops=x\nflavor=y\n", "ops=x\n", "pid=abc\nops=x\n", "garbage\n"] {
        assert_eq!(Record::parse(text), None, "{text:?}");
    }
}

#[test]
fn a_record_is_alive_only_while_its_pid_is_the_same_process() {
    let dir = fixture("record-alive");
    let me = std::process::id();
    let start = child::start_time(me).unwrap();
    let rec = Record { pid: me, start, ..record(&dir) };
    assert!(rec.alive());
    assert!(!Record { start: start + 1, ..rec.clone() }.alive(), "a recycled pid starts at another time");
    assert!(!Record { pid: u32::MAX - 1, ..rec }.alive());
}

#[test]
fn a_detached_scheduler_is_unloaded_by_its_record() {
    let dir = fixture("detach");
    let sx = fake_sched_ext(&dir);
    let loaded = load(&sx, spec(stub_argv(STUB, &sx, "stub_sched"), &dir)).unwrap();
    let rec = loaded.detach();
    let _ends = Ends::with(rec.pid);
    assert!(rec.alive());
    assert_eq!(rec.ops, "stub_sched");
    assert_eq!(rec.argv.first().map(String::as_str), Some("sh"));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(sx.ops().as_deref(), Some("stub_sched"), "it runs on past its Loaded");
    assert!(rec.stderr.exists(), "and keeps its stderr, which its record names for the unload");

    let path = dir.join("loaded");
    rec.write(&path).unwrap();
    let back = Record::read(&path).unwrap().unwrap();
    let out = unload(&sx, &back, Duration::from_millis(500), Duration::from_secs(5));
    assert_eq!(out.sent, Some(SIGINT));
    assert!(out.unregistered);
    assert_eq!(out.events.len(), 3);
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || !back.alive()));

    let again = unload(&sx, &back, Duration::from_millis(500), Duration::from_millis(200));
    assert_eq!(again.sent, None, "a record whose process is gone signals nothing");
    assert!(again.unregistered);
}

#[test]
fn an_unload_never_signals_a_pid_that_is_another_process_now() {
    let dir = fixture("recycled");
    let sx = fake_sched_ext(&dir);
    set_ops(&sx, "stub_sched\n");
    let mut bystander = Command::new("sleep").arg("30").spawn().unwrap();
    let rec = Record { pid: bystander.id(), start: 1, ..record(&dir) };
    let out = unload(&sx, &rec, Duration::from_millis(200), Duration::from_millis(200));
    assert_eq!(out.sent, None);
    assert!(out.events.is_empty());
    assert_eq!(bystander.try_wait().unwrap(), None, "the bystander still runs");
    bystander.kill().unwrap();
    bystander.wait().unwrap();
}

/// prism load's lock: The scheduler a load leaves holds what its spec keeps
/// open past the loader's own descriptor, until an unload ends it.
#[test]
fn a_detached_scheduler_holds_what_its_spec_keeps_open_until_its_unload() {
    let dir = fixture("load-keep");
    let sx = fake_sched_ext(&dir);
    let path = dir.join("box.lock");
    let lock = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    let mut s = spec(stub_argv(STUB, &sx, "stub_sched"), &dir);
    s.keep = Some(lock.share().unwrap());
    let rec = load(&sx, s).unwrap().detach();
    let _ends = Ends::with(rec.pid);
    drop(lock);
    assert!(BoxLock::try_take(&path, None).unwrap().is_none(), "the scheduler holds the lock");
    assert!(unload(&sx, &rec, Duration::from_millis(500), Duration::from_secs(5)).unregistered);
    let free = common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || {
        BoxLock::try_take(&path, None).unwrap().is_some()
    });
    assert!(free, "free once the scheduler and what it started ended");
}

