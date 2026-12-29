//! The kernel's word of a change ends a wait as the change happens: A write
//! to a file, a file that goes and comes back with its directory, what
//! appears in a directory and a uevent of the kernel's own.

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use common::{SEEN, fixture, role, seen_after};
use prism_core::changes::{self, Changes};
use prism_core::child;

/// How long nothing is told for, where nothing changed.
const QUIET: Duration = Duration::from_millis(150);

/// Whether a wait on `changes` runs QUIET long with nothing told.
fn quiet(changes: &Changes) -> bool {
    let start = Instant::now();
    child::wait_any([], changes.event().as_slice(), QUIET);
    start.elapsed() >= QUIET
}

/// The loopback device of the helper's own network namespace, renamed.
const RENAMED: &str = "prism0";

#[test]
fn helper() {
    let Some(role) = role() else { return };
    assert_eq!(role, "hears");
    let renamed = Path::new("/sys/class/net").join(RENAMED).join("ifindex");
    let mut changes = Changes::to(&renamed);
    changes.take();
    println!("HEARS {} {}", changes.event().is_some(), changes.ask(Duration::from_secs(9)).as_secs());
    println!("QUIET {}", quiet(&changes));
    let rename = || assert!(Command::new("ip").args(["link", "set", "lo", "name", RENAMED]).status().unwrap().success());
    let late = seen_after(rename, || {
        // The device's file comes with the kernel's own word of its object.
        let named = changes::wait(&renamed, Duration::from_secs(5), |now| now.is_some());
        println!("NAMED {named} {}", changes::reads(&renamed).unwrap_or_default());
    });
    println!("SEEN {}", late < SEEN);
    println!("TOLD {}", !quiet(&changes));
    changes.take();
    println!("ONCE {}", quiet(&changes));
}

#[test]
fn a_write_to_a_file_is_told_as_it_happens_and_told_once() {
    let dir = fixture("changes-write");
    let file = dir.join("object/attribute");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "one\n").unwrap();
    let mut changes = Changes::to(&file);
    changes.take();
    assert!(quiet(&changes), "nothing is told of a file nobody wrote to");
    assert_eq!(changes.ask(Duration::from_secs(9)), Duration::from_secs(9), "a wait on the kernel's word runs to its bound");

    let written = file.clone();
    let event = changes.event().expect("the kernel's word of the file's directory");
    let late = seen_after(move || fs::write(written, "two\n").unwrap(), || child::wait_any([], &[event], Duration::from_secs(5)));
    assert_eq!(changes::reads(&file).as_deref(), Some("two"));
    assert!(late < SEEN, "the wait ends at the write: {late:?}");
    changes.take();
    assert!(quiet(&changes), "and the write is told once");
}

#[test]
fn a_file_that_goes_and_comes_back_with_its_directory_is_told_of_each_time() {
    let dir = fixture("changes-object");
    let object = dir.join("object");
    let file = object.join("attribute");
    fs::create_dir_all(&object).unwrap();
    fs::write(&file, "up\n").unwrap();

    let gone = object.clone();
    let late = seen_after(move || fs::remove_dir_all(gone).unwrap(), || {
        assert!(changes::wait(&file, Duration::from_secs(5), |now| now.is_none()));
    });
    assert!(late < SEEN, "the wait ends as the directory goes: {late:?}");

    // The directory comes back first and the file is written into it after:
    // A wait begun with neither there sees the write.
    let (made, written) = (object.clone(), file.clone());
    let back = move || {
        fs::create_dir(made).unwrap();
        thread::sleep(Duration::from_millis(60));
        fs::write(written, "back\n").unwrap();
    };
    let late = seen_after(back, || {
        assert!(changes::wait(&file, Duration::from_secs(5), |now| now == Some("back")));
    });
    assert!(late < SEEN, "the wait ends at the write into the directory that came back: {late:?}");
}

#[test]
fn what_appears_in_a_directory_is_told() {
    let dir = fixture("changes-within");
    let mut changes = Changes::within(&dir);
    changes.take();
    assert!(quiet(&changes), "nothing is told of a directory nothing came into");
    let made = dir.join("montauk_1.prom");
    let event = changes.event().expect("the kernel's word of the directory");
    let late = seen_after(move || fs::write(made, "").unwrap(), || child::wait_any([], &[event], Duration::from_secs(5)));
    assert!(dir.join("montauk_1.prom").exists());
    assert!(late < SEEN, "the wait ends as the file appears: {late:?}");
}

#[test]
fn a_wait_sees_what_a_file_comes_to_read_and_gives_up_at_its_bound() {
    let dir = fixture("changes-wait");
    let file = dir.join("object/attribute");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "\n").unwrap();
    assert_eq!(changes::reads(&file), None, "a file that holds nothing reads as one that is not there");
    let start = Instant::now();
    assert!(changes::wait(&file, Duration::from_secs(5), |now| now.is_none()));
    assert!(start.elapsed() < SEEN, "what holds at the start ends the wait there");

    let written = file.clone();
    let late = seen_after(move || fs::write(written, " scx_one \n").unwrap(), || {
        assert!(changes::wait(&file, Duration::from_secs(5), |now| now == Some("scx_one")));
    });
    assert!(late < SEEN, "the wait ends at the write: {late:?}");

    let start = Instant::now();
    assert!(!changes::wait(&file, Duration::from_millis(200), |now| now == Some("scx_other")));
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(200) && took < Duration::from_secs(1), "it gives up at its bound: {took:?}");
}

#[test]
fn a_wait_asks_on_a_clock_only_where_the_kernels_word_cannot_be_had() {
    // Neither the file's directory nor the one above it is there to watch.
    let dir = fixture("changes-clock");
    let file = dir.join("absent/object/attribute");
    let changes = Changes::to(&file);
    assert!(changes.event().is_none());
    assert_eq!(changes.ask(Duration::from_secs(9)), Duration::from_millis(100), "a wait without it looks every step");
    assert_eq!(changes.ask(Duration::from_millis(30)), Duration::from_millis(30));
    let written = file.clone();
    let made = move || {
        fs::create_dir_all(written.parent().unwrap()).unwrap();
        fs::write(written, "up\n").unwrap();
    };
    let late = seen_after(made, || {
        assert!(changes::wait(&file, Duration::from_secs(5), |now| now == Some("up")));
    });
    assert!(late < Duration::from_millis(250), "the change is seen at the next step: {late:?}");
}

/// The kernel sends a uevent as an object of its own is added, removed or
/// moved, and no test may make one on the box. A network namespace of the
/// test's own has one device, its own to rename, and hears the uevents of
/// no other object: A user namespace gives the test one without root.
#[test]
fn a_uevent_of_the_kernels_ends_a_wait_on_a_file_of_its_object() {
    let out = Command::new("unshare")
        .args(["--user", "--map-root-user", "--net", "--mount", "sh", "-c", "mount -t sysfs sysfs /sys && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "helper", "--nocapture", "--test-threads=1", "--quiet"])
        .env("PRISM_TEST_ROLE", "hears")
        .output()
        .expect("unshare, of util-linux");
    let text = String::from_utf8_lossy(&out.stdout);
    let said = |line: &str| text.lines().any(|l| l == line);
    assert!(out.status.success(), "a user and network namespace, and ip to rename its device in: {text}{}", String::from_utf8_lossy(&out.stderr));
    assert!(said("HEARS true 9"), "a process needs no privilege to hear the kernel's uevents: {text}");
    assert!(said("QUIET true"), "nothing is told where no object changed: {text}");
    assert!(said("NAMED true 1"), "the wait sees the device's file under its new name: {text}");
    assert!(said("SEEN true"), "and ends at the kernel's word of it: {text}");
    assert!(said("TOLD true") && said("ONCE true"), "the uevent is told, and once taken told no more: {text}");
}
