//! A run's recordings go with a run that wrote no report: On its own exit,
//! on a signal and by the watcher after a kill. With a report they stay.

#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::{fixture, role, signal, wait_for};
use prism_core::{SIGKILL, SIGTERM, guard, journal};
use prism_records::{Layout, Unreported};

/// One arm's folder of a run's recordings under the case's directory.
fn arm(dir: &Path) -> PathBuf {
    Layout::arm_dir(&dir.join("tmp"), Some("scx_one"), Some("bench"), "prism-scale-20261222-050000")
}

/// The draw a run recorded there.
fn draw(dir: &Path) -> PathBuf {
    arm(dir).join("12c/latency/draw/events.bin")
}

/// This test binary run again as the run that records, its journal in the
/// case's directory.
fn as_helper(role: &str, dir: &Path) -> Command {
    let mut cmd = common::as_helper(role);
    cmd.env("PRISM_TEST_DIR", dir).env("XDG_RUNTIME_DIR", dir).stdout(Stdio::piped());
    cmd
}

/// A run that records until it is ended: The helper, once its draw is
/// written. Its journal holds the folder once, however often the run named
/// it.
fn recording(dir: &Path) -> Child {
    let helper = as_helper("records", dir).spawn().unwrap();
    let written = wait_for(Duration::from_secs(20), Duration::from_millis(20), || draw(dir).is_file());
    assert!(written, "the run records");
    let journals: Vec<PathBuf> = fs::read_dir(dir.join("prism/runs")).unwrap().flatten().map(|entry| entry.path()).collect();
    assert_eq!(journals.len(), 1, "the run keeps one journal: {journals:?}");
    let held = fs::read_to_string(&journals[0]).unwrap();
    assert_eq!(held.lines().filter(|line| line.contains(" recordings remove ")).count(), 1, "{held}");
    helper
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let unreported = Unreported::default();
    // Held before anything is written there, and once however often named.
    for _ in 0..2 {
        unreported.hold(&arm(&dir)).expect("the folder is held");
    }
    fs::create_dir_all(draw(&dir).parent().unwrap()).unwrap();
    fs::write(draw(&dir), "a draw's recording").unwrap();
    match role.as_str() {
        "reports" => unreported.reported(),
        "ends" => {}
        "records" => guard::halt(),
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_runs_recordings_stay_with_its_report_and_go_without_one() {
    // A run that wrote its report leaves its recordings where it names them.
    let dir = fixture("reported");
    let out = as_helper("reports", &dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(fs::read_to_string(draw(&dir)).unwrap(), "a draw's recording");

    // One that ended with none takes them with it, the arm's whole folder.
    let dir = fixture("unreported");
    let out = as_helper("ends", &dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(!arm(&dir).exists(), "the recordings are removed");
    assert!(arm(&dir).parent().unwrap().is_dir(), "and nothing above them");
}

#[test]
fn a_run_stopped_or_killed_as_it_records_leaves_no_recording() {
    let dir = fixture("stopped");
    let mut helper = recording(&dir);
    signal(helper.id(), "TERM");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGTERM), "it dies by the signal, its cleanup run");
    assert!(!arm(&dir).exists(), "the recordings are removed");

    // The watcher holds the helper's stdout until it has cleaned up.
    let dir = fixture("killed");
    let mut helper = recording(&dir);
    helper.kill().unwrap();
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    let mut rest = String::new();
    helper.stdout.take().unwrap().read_to_string(&mut rest).unwrap();
    assert!(rest.contains(&format!("recordings: {} is removed", arm(&dir).display())), "{rest}");
    assert!(!arm(&dir).exists(), "the recordings are removed");
}
