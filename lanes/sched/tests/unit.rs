mod common;

use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Ends, FAILS, STUB, as_helper, fake_sched_ext, fixture, program, role, set_ops, spec, stub_argv, until_ready};
use prism_core::guard;
use prism_core::journal;
use prism_sched::unit::{self, For};
use prism_sched::{LoadError, LoadSpec, Record, SchedExt, eevdf, load, unload};

/// systemctl over files of the test's own. A unit is a file under units/
/// that holds its ActiveState: Started, it names itself to the stand-in
/// sched_ext, and stopped, it lets sched_ext go. Every call is written down.
/// Where the test's directory holds `slow`, the next start is done before
/// the unit's scheduler has loaded, as systemctl is on the box: It only
/// asks, and what the test runs beside PRISM names the scheduler after.
const SYSTEMCTL: &str = "#!/bin/sh
units=\"$PRISM_TEST_DIR/units\"
echo \"$*\" >> \"$PRISM_TEST_DIR/systemctl.calls\"
case \"$1\" in
show)
    if [ ! -e \"$units/$5\" ]; then
        if [ \"$3\" = LoadState ]; then echo not-found; else echo inactive; fi
    elif [ \"$3\" = LoadState ]; then
        echo loaded
    else
        read -r state < \"$units/$5\"
        echo \"$state\"
    fi ;;
stop)
    echo inactive > \"$units/$2\"
    printf '' > \"$PRISM_TEST_DIR/sched_ext/root/ops\" ;;
start)
    echo active > \"$units/$2\"
    if [ -e \"$PRISM_TEST_DIR/slow\" ]; then
        rm \"$PRISM_TEST_DIR/slow\"
        : > \"$PRISM_TEST_DIR/asked\"
    else
        printf '%s\\n' \"${2%.service}\" > \"$PRISM_TEST_DIR/sched_ext/root/ops\"
    fi ;;
esac
";

const UNIT: &str = "scx_box.service";

/// A box whose own scheduler, scx_box, a unit named after it runs.
fn boxed(name: &str) -> (PathBuf, SchedExt) {
    let dir = fixture(name);
    let sx = fake_sched_ext(&dir);
    fs::create_dir_all(dir.join("units")).unwrap();
    program(&dir.join("bin/systemctl"), SYSTEMCTL);
    fs::write(dir.join("units").join(UNIT), "active\n").unwrap();
    set_ops(&sx, "scx_box\n");
    (dir, sx)
}

/// A helper on that box, the stand-in systemctl ahead of the real one and
/// its journal in the test's own directory.
fn helper_in(dir: &Path, role: &str) -> Command {
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = as_helper(role);
    cmd.env("PATH", path).env("PRISM_TEST_DIR", dir).env("XDG_RUNTIME_DIR", dir);
    cmd
}

fn ran(dir: &Path, role: &str) -> String {
    let out = helper_in(dir, role).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{role}: {text}{}", String::from_utf8_lossy(&out.stderr));
    text
}

fn says(text: &str, line: &str) -> bool {
    text.lines().any(|l| l == line)
}

/// The unit's ActiveState, as the stand-in keeps it.
fn state(dir: &Path) -> String {
    fs::read_to_string(dir.join("units").join(UNIT)).unwrap_or_default().trim().to_string()
}

/// What systemctl was asked to stop and start, in order.
fn changes(dir: &Path) -> Vec<String> {
    fs::read_to_string(dir.join("systemctl.calls"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with("show "))
        .map(String::from)
        .collect()
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let sx = SchedExt::at(dir.join("sched_ext"));
    let one = dir.join("run/scheduler.lock");
    let touch = || vec!["touch".into(), dir.join("started").into_os_string()];
    let _guard = guard::install();
    match role.as_str() {
        // EEVDF as an arm: Nothing is loaded, and another run's load finds
        // sched_ext held.
        "eevdf" => {
            let held = eevdf(&sx, Some(&one)).unwrap();
            println!("HELD {} {} {}", held.unit().unwrap_or("none"), sx.arm(), state(&dir));
            let under = LoadSpec { one: Some(one.clone()), ..spec(touch(), &dir) };
            println!("UNDER {}", load(&sx, under).err().map(|e| e.to_string()).unwrap_or_default());
            println!("PID {}", std::process::id());
            held.end();
            println!("ENDED {} {}", sx.arm(), state(&dir));
            let again = eevdf(&sx, Some(&one)).unwrap();
            println!("AGAIN {}", again.unit().unwrap_or("none"));
        }
        "arm" => {
            let s = LoadSpec { aside: Some(For::Arm), one: Some(one), ..spec(stub_argv(STUB, &sx, "stub_sched"), &dir) };
            let loaded = load(&sx, s).unwrap();
            println!("LOADED {} {} {}", loaded.ops(), loaded.unit().unwrap_or("none"), state(&dir));
            let out = loaded.stop(&sx, Duration::from_secs(5));
            println!("STOPPED {} {} {}", out.unregistered, sx.arm(), state(&dir));
        }
        // A load leaves its scheduler for a later process, and the unit
        // with it: This one ends with the unit still stopped.
        "load" => {
            let s = LoadSpec { aside: Some(For::Load), ..spec(stub_argv(STUB, &sx, "stub_sched"), &dir) };
            let loaded = load(&sx, s).unwrap();
            loaded.record().write(&dir.join("loaded")).unwrap();
            let rec = loaded.detach();
            println!("LEFT {} {} {}", rec.unit.as_deref().unwrap_or("none"), sx.arm(), state(&dir));
        }
        "unload" => {
            let rec = Record::read(&dir.join("loaded")).unwrap().unwrap();
            let out = unload(&sx, &rec, Duration::from_millis(500), Duration::from_secs(5));
            println!("UNLOADED {} {:?} {} {}", out.unregistered, out.sent, sx.arm(), state(&dir));
        }
        "refused" => {
            // A scheduler started by hand, which no unit runs.
            set_ops(&sx, "scx_hand\n");
            println!("HAND {}", unit::set_aside(&sx, For::Bench).err().unwrap_or_default());
            // The box's own, its unit stopped and something else running it.
            fs::write(dir.join("units").join(UNIT), "inactive\n").unwrap();
            set_ops(&sx, "scx_box\n");
            println!("OTHER {}", unit::set_aside(&sx, For::Arm).err().unwrap_or_default());
            let s = LoadSpec { aside: Some(For::Load), stale: Duration::from_secs(30), ..spec(touch(), &dir) };
            let before = Instant::now();
            let err = load(&sx, s).err().unwrap();
            println!("LOAD {} {} {err}", matches!(err, LoadError::Unit(_)), before.elapsed() < Duration::from_secs(5));
            // No scheduler at all: Nothing to set aside.
            set_ops(&sx, "");
            println!("NONE {}", unit::set_aside(&sx, For::Arm).unwrap().is_none());
        }
        // A scheduler that does not load: The unit is back before the
        // failure is told.
        "fails" => {
            let s = LoadSpec { aside: Some(For::Arm), ..spec(stub_argv(FAILS, &sx, "never"), &dir) };
            let err = load(&sx, s).err().unwrap();
            println!("FAILED {} {} {}", matches!(err, LoadError::Failed { .. }), sx.arm(), state(&dir));
        }
        // A unit set aside is back when what holds it goes, and by the
        // guard where the run ends still holding it.
        "ends" => {
            let aside = unit::set_aside(&sx, For::Bench).unwrap().expect("a unit set aside");
            println!("ASIDE {} {}", sx.arm(), state(&dir));
            drop(aside);
            println!("DROPPED {} {}", sx.arm(), state(&dir));
            std::mem::forget(unit::set_aside(&sx, For::Bench).unwrap().expect("a unit set aside"));
            println!("KEPT {} {}", sx.arm(), state(&dir));
        }
        "killed" => {
            let _aside = unit::set_aside(&sx, For::Bench).unwrap().expect("a unit set aside");
            println!("READY");
            std::thread::sleep(Duration::from_secs(300));
        }
        // A scheduler loaded and never stopped: The run ends still holding
        // it, or is killed while it does.
        "exits" | "held" => {
            let s = LoadSpec { aside: Some(For::Arm), ..spec(stub_argv(STUB, &sx, "stub_sched"), &dir) };
            let loaded = load(&sx, s).unwrap();
            println!("LOADED {} {}", loaded.ops(), dir.join("sched.stderr").exists());
            std::mem::forget(loaded);
            if role == "held" {
                println!("READY");
                std::thread::sleep(Duration::from_secs(300));
            }
        }
        other => panic!("no helper role {other}"),
    }
}

/// A scheduler's stderr file goes with its load however the run ends, where
/// its stdout stays: By the guard at an exit that still holds the scheduler,
/// and after a kill by whichever cleans up.
#[test]
fn a_schedulers_stderr_goes_with_a_run_that_exits_or_is_killed_holding_it() {
    let (dir, sx) = boxed("unit-stderr");
    let (stdout, stderr) = (dir.join("out/sched.stdout"), dir.join("sched.stderr"));
    let text = ran(&dir, "exits");
    assert!(says(&text, "LOADED stub_sched true"), "{text}");
    assert!(!stderr.exists(), "the exit removes it: {text}");
    assert!(stdout.exists(), "and leaves its stdout");
    assert_eq!(sx.arm(), "scx_box", "the scheduler stopped and the unit back");

    let mut helper = helper_in(&dir, "held").stdout(Stdio::piped()).spawn().unwrap();
    let (_, reader) = until_ready(helper.stdout.take().unwrap());
    assert!(stderr.exists(), "its stderr is there while it is loaded");
    helper.kill().unwrap();
    helper.wait().unwrap();
    let by_watcher: Vec<String> = reader.lines().map_while(Result::ok).collect();
    let removed = format!("scheduler stderr: {} is removed", stderr.display());
    assert_eq!(by_watcher.iter().filter(|l| l.ends_with(&removed)).count(), 1, "the cleanup removes it, once: {by_watcher:?}");
    assert!(!stderr.exists() && stdout.exists(), "its stderr gone and its stdout left");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || sx.arm() == "scx_box"), "the unit back: {by_watcher:?}");
}

#[test]
fn eevdf_as_an_arm_sets_the_boxs_unit_aside_and_holds_sched_ext() {
    let (dir, sx) = boxed("unit-eevdf");
    let text = ran(&dir, "eevdf");
    assert!(says(&text, "HELD scx_box.service eevdf inactive"), "{text}");
    let pid = text.lines().find_map(|l| l.strip_prefix("PID ")).expect("the helper's pid");
    let refused = format!(
        "UNDER another PRISM run (pid {pid}) holds sched_ext for its own arm, a scheduler it loaded or EEVDF: Two runs cannot each choose what sched_ext runs"
    );
    assert!(says(&text, &refused), "{text}");
    assert!(!dir.join("started").exists(), "a load under an EEVDF arm starts nothing");
    assert!(says(&text, "ENDED scx_box active"), "{text}");
    assert!(text.contains("scx_box is loaded: stopping scx_box.service, which starts again when the arm ends"), "{text}");
    // Its end lets the lock go with the unit's start, and the next takes
    // both; that one is dropped with its unit aside, which starts it.
    assert!(says(&text, "AGAIN scx_box.service"), "{text}");
    assert_eq!(changes(&dir), ["stop scx_box.service", "start scx_box.service", "stop scx_box.service", "start scx_box.service"]);
    assert_eq!((sx.ops().as_deref(), state(&dir).as_str()), (Some("scx_box"), "active"));
}

#[test]
fn a_scheduler_arm_takes_the_units_place_and_gives_it_back_at_its_stop() {
    let (dir, sx) = boxed("unit-arm");
    let text = ran(&dir, "arm");
    assert!(says(&text, "LOADED stub_sched scx_box.service inactive"), "{text}");
    assert!(says(&text, "STOPPED true scx_box active"), "{text}");
    assert_eq!(changes(&dir), ["stop scx_box.service", "start scx_box.service"]);
    assert_eq!(sx.ops().as_deref(), Some("scx_box"));
}

#[test]
fn a_scheduler_that_does_not_load_leaves_the_unit_running() {
    let (dir, sx) = boxed("unit-fails");
    let text = ran(&dir, "fails");
    assert!(says(&text, "FAILED true scx_box active"), "{text}");
    assert_eq!(changes(&dir), ["stop scx_box.service", "start scx_box.service"]);
    assert_eq!(sx.ops().as_deref(), Some("scx_box"));
}

#[test]
fn a_load_leaves_the_unit_aside_and_its_unload_starts_it() {
    let (dir, sx) = boxed("unit-load");
    let text = ran(&dir, "load");
    let rec = Record::read(&dir.join("loaded")).unwrap().unwrap();
    let _ends = Ends::with(rec.pid);
    assert!(says(&text, "LEFT scx_box.service stub_sched inactive"), "{text}");
    assert!(text.contains("stopping scx_box.service, which starts again at the unload"), "{text}");
    // The process that loaded is gone, and its guard started nothing.
    assert_eq!(changes(&dir), ["stop scx_box.service"]);
    assert_eq!((sx.ops().as_deref(), state(&dir).as_str()), (Some("stub_sched"), "inactive"));
    assert_eq!(rec.unit.as_deref(), Some(UNIT));
    assert!(rec.alive(), "the scheduler runs on past the process that loaded it");

    let text = ran(&dir, "unload");
    assert!(says(&text, "UNLOADED true Some(2) scx_box active"), "{text}");
    assert_eq!(changes(&dir), ["stop scx_box.service", "start scx_box.service"]);
}

#[test]
fn an_unload_starts_the_unit_of_a_scheduler_that_ended_by_itself() {
    let (dir, sx) = boxed("unit-ended");
    ran(&dir, "load");
    let rec = Record::read(&dir.join("loaded")).unwrap().unwrap();
    assert!(Command::new("kill").arg("-KILL").arg(format!("-{}", rec.pid)).status().unwrap().success());
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || !rec.alive()));
    // No kernel clears the stand-in's name for a killed scheduler.
    set_ops(&sx, "");
    assert_eq!(state(&dir), "inactive", "the box is left on EEVDF, its unit still stopped");

    let text = ran(&dir, "unload");
    assert!(says(&text, "UNLOADED true None scx_box active"), "{text}");
}

#[test]
fn a_scheduler_no_running_unit_is_named_after_is_refused_and_left_alone() {
    let (dir, _) = boxed("unit-refused");
    let text = ran(&dir, "refused");
    assert!(says(&text, "HAND scx_hand is loaded and no systemd unit scx_hand.service runs it: stop it, then run the bench"), "{text}");
    assert!(says(&text, "OTHER scx_box is loaded and scx_box.service is not what runs it: stop it, then run the arm"), "{text}");
    assert!(says(&text, "LOAD true true scx_box is loaded and scx_box.service is not what runs it: stop it, then load"), "{text}");
    assert!(!dir.join("started").exists(), "a load refused starts nothing");
    assert!(says(&text, "NONE true"), "{text}");
    assert!(changes(&dir).is_empty(), "nothing is stopped or started: {:?}", changes(&dir));
}

#[test]
fn a_unit_set_aside_comes_back_however_its_run_ends() {
    let (dir, sx) = boxed("unit-ends");
    let text = ran(&dir, "ends");
    assert!(says(&text, "ASIDE eevdf inactive"), "{text}");
    assert!(says(&text, "DROPPED scx_box active"), "{text}");
    assert!(says(&text, "KEPT eevdf inactive"), "{text}");
    assert_eq!(changes(&dir), ["stop scx_box.service", "start scx_box.service", "stop scx_box.service", "start scx_box.service"]);
    assert_eq!((sx.ops().as_deref(), state(&dir).as_str()), (Some("scx_box"), "active"));

    // Killed outright, the run starts nothing itself: Its watcher does.
    let (dir, sx) = boxed("unit-killed");
    let mut helper = helper_in(&dir, "killed").stdout(Stdio::piped()).spawn().unwrap();
    let _reader = until_ready(helper.stdout.take().unwrap());
    assert_eq!((sx.ops(), state(&dir).as_str()), (None, "inactive"));
    helper.kill().unwrap();
    helper.wait().unwrap();
    assert!(
        common::wait_for(Duration::from_secs(20), Duration::from_millis(50), || state(&dir) == "active"),
        "the watcher starts the unit a killed run left stopped"
    );
    assert_eq!(sx.ops().as_deref(), Some("scx_box"));
    assert_eq!(changes(&dir), ["stop scx_box.service", "start scx_box.service"]);
}

#[test]
fn a_run_begun_as_a_killed_runs_unit_is_started_again_finds_the_boxs_scheduler_loaded() {
    // The unit's scheduler loads 0.4 s after systemctl is done with its
    // start, outside PRISM as it does under systemd.
    let (dir, sx) = boxed("unit-replayed");
    fs::write(dir.join("slow"), "").unwrap();
    let mut systemd = Command::new("sh")
        .args(["-c", "until [ -e \"$0/asked\" ]; do sleep 0.01; done; sleep 0.4; echo scx_box > \"$0/sched_ext/root/ops\""])
        .arg(&dir)
        .spawn()
        .unwrap();
    let mut helper = helper_in(&dir, "killed").stdout(Stdio::piped()).spawn().unwrap();
    let (_, reader) = until_ready(helper.stdout.take().unwrap());
    helper.kill().unwrap();
    helper.wait().unwrap();

    // The run after it waits out the dead run's cleanup, and so finds the
    // scheduler there to set aside: Begun before sched_ext named it, the
    // run would find none and hold nothing.
    let text = ran(&dir, "eevdf");
    assert!(says(&text, "HELD scx_box.service eevdf inactive"), "{text}");
    // The cleanup is the watcher's, or this run's own where it found the
    // journal's lock free ahead of the watcher.
    let by_watcher: Vec<String> = reader.lines().map_while(Result::ok).collect();
    let waited = format!("start scx_box.service: {} reads scx_box ", sx.ops_file().display());
    let said = by_watcher.iter().map(String::as_str).chain(text.lines()).filter(|l| l.contains(&waited)).count();
    assert_eq!(said, 1, "the cleanup waits for sched_ext to name the unit's scheduler, once: {by_watcher:?}\n{text}");
    assert!(systemd.wait().unwrap().success());
}
