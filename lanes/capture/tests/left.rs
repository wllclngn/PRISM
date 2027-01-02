//! What a run left behind, read out of listings written here as montauk
//! answers them.

#[path = "../../../core/tests/common/mod.rs"]
mod common;

use common::{fixture, program};
use prism_capture::left::{Alive, LeftBehind, alive_now, crashes_in, left_behind};

/// PRISM's own process in the listings here, and one that waits in the line
/// for the box.
const OWN: u32 = 2000;
const WAITS: u32 = 5601;

fn one(pid: u32, ppid: u32, state: &str, age_s: f64, name: &str, cmd: &str) -> Alive {
    Alive { pid, ppid, state: state.into(), age_s, name: name.into(), cmd: cmd.into() }
}

/// What stood before a run of a minute, and each of it a minute older but
/// for those of `gone`.
fn stood(gone: &[u32]) -> (Vec<Alive>, Vec<Alive>) {
    let before = vec![
        one(1, 0, "S", 9000.0, "systemd", "/sbin/init"),
        one(2, 0, "S", 9000.0, "kthreadd", "kthreadd"),
        one(40, 2, "I", 9000.0, "kworker/0:1", "kworker/0:1"),
        one(900, 1, "S", 8000.0, "pandemonium", "/usr/bin/pandemonium --adaptive"),
        one(910, 1, "S", 700.0, "worker", "/usr/bin/worker"),
        one(911, 1, "S", 700.0, "worker", "/usr/bin/worker"),
        one(1000, 1, "S", 8900.0, "systemd", "/usr/lib/systemd/systemd --user"),
        one(1100, 1, "S", 8800.0, "kitty", "kitty"),
        one(1101, 1100, "S", 8800.0, "bash", "bash"),
        one(1200, 1100, "S", 8000.0, "chromium", "chromium"),
        one(OWN, 1101, "S", 5.0, "prism", "prism arm true"),
        one(2001, OWN, "S", 4.9, "prismwatch", "prismwatch arm true"),
        one(2100, 1000, "S", 100.0, "sleep", "sleep 600"),
        one(3100, 1, "S", 500.0, "old-job", "old-job"),
    ];
    let after = before.iter().filter(|p| !gone.contains(&p.pid)).map(|p| Alive { age_s: p.age_s + 60.0, ..p.clone() }).collect();
    (before, after)
}

fn named(left: &[LeftBehind]) -> Vec<(u32, Option<&str>, usize)> {
    left.iter().map(|l| (l.process.pid, l.under.as_deref(), l.below)).collect()
}

/// A run left what began under it and answers to the box's first process,
/// to a systemd or to nothing alive, each with what stands below it. What a
/// program that stood before started, what PRISM started, a kernel thread,
/// one that has exited and a run that waits for the box are none of it.
#[test]
fn a_run_left_what_began_under_it_and_answers_to_no_program_that_started_it() {
    let (before, mut after) = stood(&[]);
    after.extend([
        // An orphan that spins, and a container's shim with two below it.
        one(5000, 1, "R", 50.0, "spins-for-x", "/bin/sh /tmp/spins-for-x"),
        one(5100, 1000, "S", 40.0, "containerd-shim", "containerd-shim -id x"),
        one(5101, 5100, "S", 39.0, "sh", "sh -c serve"),
        one(5102, 5101, "S", 38.0, "serve", "serve"),
        // The kernel's own, a browser's, PRISM's montauk and its watcher's.
        one(5200, 2, "I", 30.0, "kworker/3:1", "kworker/3:1"),
        one(5300, 1200, "S", 20.0, "chromium", "chromium --type=renderer"),
        one(5400, OWN, "R", 0.0, "montauk", "montauk --processes"),
        one(5410, 2001, "S", 1.0, "sh", "sh -c undo"),
        // One that has exited, and a run in the line with what is over and
        // under it.
        one(5500, 1, "Z", 2.0, "sh", ""),
        one(5600, 1, "S", 12.0, "sudo", "sudo prism arm true"),
        one(WAITS, 5600, "S", 11.9, "prism", "prism arm true"),
        one(5602, WAITS, "S", 11.8, "prismwatch", "prismwatch arm true"),
        // One whose parent is not alive, and a second of what stood before.
        one(5700, 6999, "S", 9.0, "lost", "lost"),
        one(5800, 1000, "S", 8.0, "sleep", "sleep 600"),
    ]);
    let left = left_behind(&before, &after, OWN, &[WAITS]);
    assert_eq!(named(&left), [(5000, Some("systemd"), 0), (5100, Some("systemd"), 2), (5700, None, 0), (5800, Some("systemd"), 0)]);
    assert_eq!(left[0].process, one(5000, 1, "R", 50.0, "spins-for-x", "/bin/sh /tmp/spins-for-x"), "as montauk read it");
    // A run in the line that no process of the listing is waits for nothing
    // here: Its pid names none, and what stands is named as it was.
    assert_eq!(named(&left_behind(&before, &after, OWN, &[7]))[..3], [(5000, Some("systemd"), 0), (5100, Some("systemd"), 2), (5600, Some("systemd"), 2)]);
    assert!(left_behind(&before, &before, OWN, &[]).is_empty(), "nothing began under a run that both readings hold");
    assert!(left_behind(&before, &stood(&[]).1, OWN, &[]).is_empty(), "what stood before only aged");
}

/// A unit that stood before the run and stands again was started again: One
/// new process for each like it that is gone, by name and command line, and
/// any past those is left. A pid a new process took over names a new one.
#[test]
fn a_unit_that_stood_before_and_stands_again_is_not_left() {
    let (before, mut after) = stood(&[900, 910, 911, 3100]);
    after.extend([
        one(3100, 1, "S", 3.0, "new-job", "new-job"),
        one(7001, 1, "S", 6.0, "worker", "/usr/bin/worker"),
        one(7002, 1, "S", 5.0, "worker", "/usr/bin/worker"),
        one(7003, 1, "S", 4.0, "worker", "/usr/bin/worker"),
        one(7777, 1, "S", 2.0, "pandemonium", "/usr/bin/pandemonium --adaptive"),
        one(7800, 1, "S", 1.0, "pandemonium", "/usr/bin/pandemonium --bpf"),
    ]);
    let left = left_behind(&before, &after, OWN, &[]);
    assert_eq!(named(&left), [(3100, Some("systemd"), 0), (7003, Some("systemd"), 0), (7800, Some("systemd"), 0)]);
    // What was started by a program and is gone stands for no unit.
    let (mut before, mut after) = stood(&[]);
    before.push(one(1300, 1101, "S", 30.0, "serve", "serve"));
    after.push(one(7900, 1, "S", 10.0, "serve", "serve"));
    assert_eq!(named(&left_behind(&before, &after, OWN, &[])), [(7900, Some("systemd"), 0)]);
}

/// A listing whose rows close on themselves is read to its end.
#[test]
fn rows_that_name_each_other_as_parents_are_read_once() {
    let (before, mut after) = stood(&[]);
    after.extend([one(6000, 6001, "S", 1.0, "a", "a"), one(6001, 6000, "S", 1.0, "b", "b"), one(6002, 6002, "S", 1.0, "c", "c")]);
    assert!(left_behind(&before, &after, OWN, &[]).is_empty(), "each answers to a process that is alive and no manager");
}

/// What is alive is montauk's answer to --processes but for the montauk that
/// answers, each row by the keys PRISM reads and the rest passed over. A
/// montauk that refuses says why, and an answer in another form is no
/// listing.
#[test]
fn what_is_alive_is_montauk_s_listing() {
    let dir = fixture("alive");
    let rows = concat!(
        r#"{"processes":[{"pid":1,"ppid":0,"state":"S","age_s":10871.98,"user":"root","name":"systemd","cmd":"/sbin/init"},"#,
        r#"{"pid":%s,"ppid":9,"state":"R","age_s":0,"user":"mod","name":"montauk","cmd":"montauk --processes"},"#,
        r#"{"pid":4242,"ppid":1,"state":"R","age_s":0.5,"user":"mod","name":"spins","cmd":"/bin/sh spins","orphan_of":77}],"#,
        r#""matched":3,"states":{"S":1,"R":2},"population":3,"collector":"Kernel Module","untracked":0,"pattern":"","basis":"one read"}"#
    );
    let montauk = dir.join("montauk");
    program(&montauk, &format!("#!/bin/sh\n[ \"$*\" = --processes ] || exit 2\nprintf '{rows}' \"$$\"\n"));
    let alive = alive_now(montauk.as_os_str()).unwrap();
    assert_eq!(alive, [one(1, 0, "S", 10871.98, "systemd", "/sbin/init"), one(4242, 1, "R", 0.5, "spins", "/bin/sh spins")]);
    program(&montauk, "#!/bin/sh\necho \"[18:47:49] [ERROR]  unrecognized argument '--processes' (see --help)\" >&2; exit 2\n");
    let err = alive_now(montauk.as_os_str()).expect_err("montauk refused");
    assert!(err.starts_with("montauk --processes exited 2: ") && err.ends_with("unrecognized argument '--processes' (see --help)"), "{err}");
    program(&montauk, "#!/bin/sh\necho '{\"processes\":[{\"pid\":1}]}'\n");
    let err = alive_now(montauk.as_os_str()).expect_err("a row without its keys");
    assert!(err.starts_with("montauk --processes: missing field"), "{err}");
}

/// What of a run crashed is each record of the journal whose process ran in a
/// cgroup that run's PRISM made, a PRISM's under it among them: No other
/// run's, no program's of the user's own and no line that is no record.
#[test]
fn a_run_s_crashes_are_the_journal_s_records_of_its_cgroups() {
    let record = |pid: u32, name: &str, signal: &str, cgroup: &str| format!("{{\"COREDUMP_PID\":\"{pid}\",\"__CURSOR\":\"s=1\",\"COREDUMP_CGROUP\":\"{cgroup}\",\"COREDUMP_COMM\":\"{name}\",\"COREDUMP_SIGNAL_NAME\":\"{signal}\"}}");
    let app = "/user.slice/user-1000.slice/user@1000.service/app.slice/app-kitty.scope";
    let records = [
        record(70, "sh", "SIGSEGV", &format!("{app}/prism-{OWN}-2")),
        record(71, "node", "SIGABRT", &format!("{app}/prism-{OWN}-1/prism-3000-4")),
        record(72, "other", "SIGSEGV", &format!("{app}/prism-{OWN}1-2")),
        record(73, "chromium", "SIGTRAP", app),
        "{\"COREDUMP_PID\":\"74\",\"COREDUMP_COMM\":[240,159]}".into(),
        "-- No entries --".into(),
    ];
    let found: Vec<(String, String, String)> = crashes_in(&records.join("\n"), OWN).into_iter().map(|crash| (crash.pid, crash.name, crash.signal)).collect();
    let crash = |pid: &str, name: &str, signal: &str| (pid.to_string(), name.to_string(), signal.to_string());
    assert_eq!(found, [crash("70", "sh", "SIGSEGV"), crash("71", "node", "SIGABRT")]);
}
