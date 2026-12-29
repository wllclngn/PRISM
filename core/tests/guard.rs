mod common;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{as_helper, fixture, logged, message, role, signal, through, until_ready};
use prism_core::child::{self, Spawn};
use prism_core::guard::{self, Stage};
use prism_core::{SIGHUP, SIGINT, SIGQUIT, SIGTERM};

fn mark(file: &str, label: &'static str) -> impl FnOnce() + Send + 'static {
    let file = file.to_string();
    move || {
        let mut f = fs::OpenOptions::new().append(true).create(true).open(&file).unwrap();
        writeln!(f, "{label}").unwrap();
    }
}

#[test]
fn helper() {
    prism_core::journal::stand_watch();
    let Some(role) = role() else { return };
    let file = std::env::var("PRISM_TEST_FILE").unwrap_or_default();
    match role.as_str() {
        "order" => {
            let _guard = guard::install();
            guard::register(Stage::Final, "service", mark(&file, "service")).unwrap();
            guard::register(Stage::Host, "width", mark(&file, "width")).unwrap();
            guard::register(Stage::Scheduler, "scheduler", mark(&file, "scheduler")).unwrap();
            guard::register(Stage::Children, "worker", mark(&file, "worker")).unwrap();
            guard::register(Stage::Host, "governor", mark(&file, "governor")).unwrap();
            guard::register(Stage::Children, "probe", mark(&file, "probe")).unwrap();
            let pending: Vec<String> = guard::pending().into_iter().map(|(_, label)| label).collect();
            println!("PENDING {}", pending.join(","));
            guard::exit(0);
        }
        "signal" => {
            let _guard = guard::install();
            guard::register(Stage::Final, "last", mark(&file, "last")).unwrap();
            guard::register(Stage::Children, "first", mark(&file, "first")).unwrap();
            println!("READY");
            std::thread::sleep(Duration::from_secs(30));
            println!("NOT INTERRUPTED");
        }
        "take" => {
            let _guard = guard::install();
            let _kept = guard::register(Stage::Host, "kept", mark(&file, "kept")).unwrap();
            let taken = guard::register(Stage::Host, "taken", mark(&file, "taken")).unwrap();
            let now = guard::register(Stage::Host, "now", mark(&file, "now")).unwrap();
            assert!(guard::take(taken).is_some());
            guard::run(now);
            guard::exit(0);
        }
        "exiting" => {
            let _guard = guard::install();
            let inner = file.clone();
            guard::register(Stage::Final, "an undo that runs a command", move || {
                let refused = guard::register(Stage::Final, "late", || {}).is_err();
                mark(&inner, if refused { "refused" } else { "accepted" })();
                let strict = Spawn::new(["sh", "-c", "echo strict >> \"$0\"", inner.as_str()]).run();
                let interrupted = strict.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::Interrupted);
                mark(&inner, if interrupted { "run refused" } else { "run ran" })();
                let ran = Spawn::new(["sh", "-c", "echo ran >> \"$0\"", inner.as_str()]).run_in_undo();
                assert_eq!(ran.unwrap().code, Some(0));
            })
            .unwrap();
            guard::exit(0);
        }
        "panic" => {
            let _guard = guard::install();
            guard::register(Stage::Host, "after", mark(&file, "after")).unwrap();
            guard::register(Stage::Host, "panics", || panic!("an undo panics")).unwrap();
            guard::register(Stage::Host, "before", mark(&file, "before")).unwrap();
            guard::exit(3);
        }
        "drop" => {
            {
                let _guard = guard::install();
                guard::register(Stage::Host, "scoped", mark(&file, "scoped")).unwrap();
            }
            mark(&file, "after scope")();
        }
        "together" => {
            let _guard = guard::install();
            let dir = std::path::PathBuf::from(&file);
            // Each takes 300 ms to end once it is told to.
            let children: Vec<_> = (0..4)
                .map(|i| {
                    let up = dir.join(format!("up-{i}"));
                    let slow = format!("trap 'sleep 0.3; exit 0' TERM; touch '{}'; while :; do sleep 0.05; done", up.display());
                    let mut child = Spawn::new(["sh", "-c", slow.as_str()]).start().unwrap();
                    child.ready(Duration::from_secs(5), Duration::from_millis(20), || up.exists()).unwrap();
                    child
                })
                .collect();
            println!("READY");
            std::thread::sleep(Duration::from_secs(30));
            drop(children);
        }
        "pause" => {
            let _guard = guard::install();
            guard::register(Stage::Final, "undo", mark(&file, "undo")).unwrap();
            println!("READY");
            let whole = guard::pause(Duration::from_secs(30));
            println!("PAUSED whole={whole} exiting={}", guard::exiting());
            guard::halt();
        }
        "waits" => {
            let _guard = guard::install();
            // An undo that waits, as one does for what it started again.
            guard::register(Stage::Final, "undo", || {
                let start = Instant::now();
                child::wait_any([], &[], Duration::from_millis(300));
                println!("UNDO whole={}", start.elapsed() >= Duration::from_millis(300));
            })
            .unwrap();
            println!("READY");
            let start = Instant::now();
            child::wait_any([], &[], Duration::from_secs(30));
            println!("WAITED early={} exiting={}", start.elapsed() < Duration::from_secs(5), guard::exiting());
            guard::halt();
        }
        "floor" => {
            let _guard = guard::install();
            println!("INSTALLED");
            guard::exit(0);
        }
        "halt" => {
            let _guard = guard::install();
            // The undo takes its time, so a thread that is not halted gets
            // past its answer before the guard ends the process.
            let undo = mark(&file, "undo");
            guard::register(Stage::Final, "undo", move || {
                std::thread::sleep(Duration::from_millis(300));
                undo();
            })
            .unwrap();
            // An answer is read whole while PRISM runs, and once it exits
            // the thread that asks for one goes no further.
            let asked = || prism_core::child::Spawn::new(["echo", "whole"]).answer().map(|out| out.stdout);
            guard::halt_if_exiting();
            assert_eq!(asked().unwrap(), b"whole\n");
            println!("READY");
            while !guard::exiting() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = asked();
            mark(&file, "past the halt")();
            guard::halt();
        }
        "orphan" => {
            let _guard = guard::install();
            guard::register(Stage::Host, "parent gone", mark(&file, "parent gone")).unwrap();
            guard::stop_with_parent().unwrap();
            println!("READY");
            std::thread::sleep(Duration::from_secs(30));
        }
        other => panic!("unknown role {other}"),
    }
}

fn ran(file: &std::path::Path) -> String {
    fs::read_to_string(file).unwrap_or_default()
}

#[test]
fn an_exit_runs_children_then_the_scheduler_then_host_then_final_each_newest_first() {
    let file = fixture("guard-order").join("ran");
    let out = as_helper("order").env("PRISM_TEST_FILE", &file).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(ran(&file), "probe\nworker\nscheduler\ngovernor\nwidth\nservice\n");
    assert!(String::from_utf8_lossy(&out.stdout).contains("PENDING probe,worker,scheduler,governor,width,service"));
}

fn interrupted_by(sig: i32, name: &str) {
    let file = fixture("guard-signal").join("ran");
    let mut child = as_helper("signal").env("PRISM_TEST_FILE", &file).stdout(Stdio::piped()).spawn().unwrap();
    let (_, mut reader) = until_ready(child.stdout.take().unwrap());
    signal(child.id(), name);
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(sig), "it dies by the signal it caught");
    assert_eq!(ran(&file), "first\nlast\n");
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).unwrap();
    assert!(logged(&rest).iter().any(|l| l.contains("[WARN]   interrupted: Cleaning up")));
    assert!(!String::from_utf8_lossy(&rest).contains("NOT INTERRUPTED"));
}

#[test]
fn sigterm_runs_every_undo_and_the_process_dies_by_it() {
    interrupted_by(SIGTERM, "TERM");
}

#[test]
fn sigint_runs_every_undo_and_the_process_dies_by_it() {
    interrupted_by(SIGINT, "INT");
}

#[test]
fn sighup_runs_every_undo_and_the_process_dies_by_it() {
    interrupted_by(SIGHUP, "HUP");
}

#[test]
fn sigquit_runs_every_undo_and_the_process_dies_by_it() {
    interrupted_by(SIGQUIT, "QUIT");
}

#[test]
fn an_exit_stops_the_children_of_a_stage_together() {
    let dir = fixture("guard-together");
    let mut child = as_helper("together").env("PRISM_TEST_FILE", &dir).stdout(Stdio::piped()).spawn().unwrap();
    let (_, mut reader) = until_ready(child.stdout.take().unwrap());
    let start = Instant::now();
    signal(child.id(), "TERM");
    let status = child.wait().unwrap();
    let took = start.elapsed();
    assert_eq!(status.signal(), Some(SIGTERM));
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).unwrap();
    assert!(took >= Duration::from_millis(300), "each takes 300 ms to end: {took:?}");
    assert!(took < Duration::from_millis(600), "four stops of 300 ms each, one after another, take 1.2 s: {took:?}");
}

#[test]
fn a_pause_lasts_its_length_and_an_exit_ends_it_at_once() {
    let start = Instant::now();
    assert!(guard::pause(Duration::from_millis(50)), "the whole of it passes where no exit begins");
    assert!(start.elapsed() >= Duration::from_millis(50));

    let file = fixture("guard-pause").join("ran");
    let mut child = as_helper("pause").env("PRISM_TEST_FILE", &file).stdout(Stdio::piped()).spawn().unwrap();
    let (_, mut reader) = until_ready(child.stdout.take().unwrap());
    std::thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    signal(child.id(), "TERM");
    let status = child.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5), "the exit ends a pause of 30 s");
    assert_eq!(status.signal(), Some(SIGTERM));
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).unwrap();
    assert!(String::from_utf8_lossy(&rest).contains("PAUSED whole=false exiting=true"));
    assert_eq!(ran(&file), "undo\n");
}

#[test]
fn an_exit_ends_a_wait_as_it_begins_and_no_wait_an_undo_makes() {
    let mut child = as_helper("waits").stdout(Stdio::piped()).spawn().unwrap();
    let (_, mut reader) = until_ready(child.stdout.take().unwrap());
    std::thread::sleep(Duration::from_millis(50));
    signal(child.id(), "TERM");
    assert_eq!(child.wait().unwrap().signal(), Some(SIGTERM));
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(rest.contains("WAITED early=true exiting=true"), "the exit ends a wait of 30 s: {rest}");
    assert!(rest.contains("UNDO whole=true"), "and the undo's wait runs its 300 ms: {rest}");
}

#[test]
fn a_taken_undo_never_runs_and_one_run_early_runs_once() {
    let file = fixture("guard-take").join("ran");
    let out = as_helper("take").env("PRISM_TEST_FILE", &file).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(ran(&file), "now\nkept\n");
}

#[test]
fn an_undo_can_run_a_command_while_new_changes_are_refused() {
    let file = fixture("guard-exiting").join("ran");
    let out = as_helper("exiting").env("PRISM_TEST_FILE", &file).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(ran(&file), "refused\nrun refused\nran\n");
}

#[test]
fn a_panicking_undo_leaves_the_rest_to_run() {
    let file = fixture("guard-panic").join("ran");
    let out = as_helper("panic").env("PRISM_TEST_FILE", &file).output().unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(ran(&file), "before\nafter\n");
    assert!(logged(&out.stdout).iter().any(|l| l.contains("[ERROR]  cleanup 'panics' panicked")));
}

#[test]
fn dropping_the_guard_runs_every_undo() {
    let file = fixture("guard-drop").join("ran");
    let out = as_helper("drop").env("PRISM_TEST_FILE", &file).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(ran(&file), "scoped\nafter scope\n");
}

#[test]
fn a_thread_that_finds_prism_exiting_halts_while_the_guard_ends_it() {
    let file = fixture("guard-halt").join("ran");
    let mut child = as_helper("halt").env("PRISM_TEST_FILE", &file).stdout(Stdio::piped()).spawn().unwrap();
    let _reader = until_ready(child.stdout.take().unwrap());
    signal(child.id(), "TERM");
    assert_eq!(child.wait().unwrap().signal(), Some(SIGTERM));
    assert_eq!(ran(&file), "undo\n");
}

#[test]
fn prism_stops_when_its_launcher_does() {
    let file = fixture("guard-orphan").join("ran");
    let exe = std::env::current_exe().unwrap();
    let mut launcher = Command::new("sh")
        .arg("-c")
        .arg("\"$0\" --exact helper --nocapture --test-threads=1 --quiet & wait")
        .arg(&exe)
        .env("PRISM_TEST_ROLE", "orphan")
        .env("PRISM_TEST_FILE", &file)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let _reader = until_ready(launcher.stdout.take().unwrap());
    launcher.kill().unwrap();
    launcher.wait().unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if ran(&file) == "parent gone\n" {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the helper did not stop with its launcher: {:?}", ran(&file));
}

#[test]
fn a_kernel_at_the_floor_or_later_is_supported_and_an_older_or_unnamed_one_is_not() {
    assert_eq!(guard::KERNEL_FLOOR, (6, 9));
    for release in ["6.9", "6.9.0", "6.9.0-rc1", "6.10.3", "6.12.0-rc3-00123-gabcdef", "7.3.9-arch1-1", "10.0.1"] {
        assert_eq!(guard::kernel_supported(release), Ok(()), "{release}");
    }
    for release in ["6.8.12-arch1-1", "6.1.0", "5.15.0-91-generic", "2.6.63-arch1-1"] {
        let said = guard::kernel_supported(release).unwrap_err();
        assert!(said.starts_with(&format!("PRISM supports Linux 6.9 and later, and this kernel is {release}: ")), "{said}");
    }
    for release in ["", "6", "arch", "6.x", "v7.3.9"] {
        let said = guard::kernel_supported(release).unwrap_err();
        assert!(said.ends_with("names no version"), "{release}: {said}");
    }
}

/// A session that names no runtime directory keeps PRISM's own in the folder
/// for temporary files, where anyone may make names. One that stands there
/// open to others is theirs to put another folder of journals in, so PRISM
/// runs nothing over it and makes nothing under it. One PRISM makes there
/// is closed to everyone else.
#[test]
fn a_runtime_folder_others_can_write_is_refused_and_nothing_runs() {
    let open = fixture("guard-runtime").join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let uid = fs::metadata("/proc/self").unwrap().uid();
    let own = open.join(format!("prism-{uid}"));
    fs::create_dir(&own).unwrap();
    fs::set_permissions(&own, fs::Permissions::from_mode(0o777)).unwrap();
    let run = || as_helper("floor").env_remove("XDG_RUNTIME_DIR").env("TMPDIR", &open).output().unwrap();
    let out = run();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert!(!stdout.contains("INSTALLED"), "{stdout}");
    let said = format!(
        "PRISM runs nothing without its journal and watcher: {} can be written by its group or by others: PRISM takes a folder in {}, where anyone may make one, only as a real folder of root's or your own that no one else can write to",
        own.display(),
        open.display()
    );
    assert!(logged(&out.stdout).iter().any(|l| l.contains("[ERROR]") && message(l) == said), "{stdout}");
    assert_eq!(fs::read_dir(&own).unwrap().count(), 0, "nothing is made under it");

    fs::remove_dir(&own).unwrap();
    let out = run();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    assert!(stdout.contains("INSTALLED"), "{stdout}");
    assert_eq!(fs::metadata(&own).unwrap().mode() & 0o7777, 0o755, "the one PRISM made");
    assert_eq!(fs::metadata(own.join("runs")).unwrap().mode() & 0o7777, 0o700);
}

/// A watcher does what its journal still holds open, and the environment
/// names that journal. A file from anywhere but the folder PRISM keeps its
/// journals in is none, and neither is a link there to one: Nothing either
/// holds is done, and both are left as they were. A file of the user's own
/// in that folder is done and removed.
#[test]
fn a_watcher_does_only_what_a_journal_of_prisms_own_holds() {
    let dir = fixture("guard-watch");
    let runs = dir.join("prism/runs");
    fs::create_dir_all(&runs).unwrap();
    let proof = dir.join("proof");
    let held = format!("hold 1 final planted write {} done\n", proof.display());
    let watch = |journal: &std::path::Path| {
        let out = as_helper("floor").env("PRISM_WATCH", journal).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
        assert!(!String::from_utf8_lossy(&out.stdout).contains("INSTALLED"), "a watcher runs nothing of the program's own");
    };
    let (planted, link) = (dir.join("planted.journal"), runs.join("1-1.journal"));
    fs::write(&planted, &held).unwrap();
    symlink(&planted, &link).unwrap();
    for journal in [&planted, &link] {
        watch(journal);
        assert!(!proof.exists(), "{}: what it held was done", journal.display());
        assert_eq!(fs::read_to_string(&planted).unwrap(), held, "{}", journal.display());
    }
    assert!(link.is_symlink());

    let own = runs.join("2-2.journal");
    fs::write(&own, &held).unwrap();
    watch(&own);
    assert_eq!(fs::read_to_string(&proof).unwrap(), "done");
    assert!(!own.exists(), "a journal that is done is removed");
}

/// setarch's --uname-2.6 has the kernel name itself 2.6.N to the process it
/// starts, so the helper runs as it would on a kernel below the floor.
#[test]
fn a_run_on_a_kernel_below_the_floor_starts_nothing_and_exits_2() {
    let here = as_helper("floor").output().unwrap();
    assert_eq!(here.status.code(), Some(0), "{}", String::from_utf8_lossy(&here.stdout));
    assert!(String::from_utf8_lossy(&here.stdout).contains("INSTALLED"));

    let mut old = Command::new("setarch");
    old.arg("--uname-2.6");
    let out = through(old, &as_helper("floor")).output().expect("setarch, of util-linux, runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{stdout}");
    assert!(!stdout.contains("INSTALLED"), "{stdout}");
    let lines = logged(&out.stdout);
    let refused = |l: &String| l.contains("[ERROR]") && l.contains("PRISM supports Linux 6.9 and later, and this kernel is 2.6.");
    assert!(lines.iter().any(refused), "{lines:?}");
}
