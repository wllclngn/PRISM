mod common;

use std::fs;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Ends, HELPER, SEEN, as_helper, fixture, on_its_own, program, role, seen_after, stat_of, through};
use prism_core::changes::Changes;
use prism_core::child::{self, NotReady, Output, Spawn};
use prism_core::user::User;
use prism_core::{SIGKILL, SIGTERM};

fn sh(script: &str) -> Spawn {
    Spawn::new(["sh", "-c", script])
}

/// The /proc stat line of the shell that runs it.
const OWN_STAT: &str = "read -r stat < /proc/$$/stat; printf '%s\\n' \"$stat\"";

/// Whether the process a /proc stat line is of runs in its terminal's
/// foreground group: Its group is the terminal's.
fn in_foreground(stat: &str) -> bool {
    let fields: Vec<&str> = stat.rsplit_once(')').map(|(_, rest)| rest.split_whitespace().collect()).unwrap_or_default();
    fields.len() > 5 && fields[2] == fields[5]
}

fn printed(spawn: Spawn) -> String {
    String::from_utf8_lossy(&spawn.output().unwrap().stdout).trim().to_string()
}

/// The limit on the memory the shell that runs it locks, soft then hard, as
/// ulimit prints them: KiB, or unlimited.
const LOCKED: &str = "echo \"$(ulimit -S -l) $(ulimit -H -l)\"";

#[test]
fn helper() {
    let Some(role) = role() else { return };
    match role.as_str() {
        "terminal" => {
            let handed = in_foreground(&printed(sh(OWN_STAT).terminal()));
            let back = in_foreground(&fs::read_to_string("/proc/self/stat").unwrap());
            let plain = in_foreground(&printed(sh(OWN_STAT)));
            println!("HANDED={handed} BACK={back} PLAIN={plain}");
        }
        "stdin" => {
            let reads = "readlink /proc/self/fd/0";
            println!("GIVEN={} UNSET={}", printed(sh(reads).terminal()), printed(sh(reads)));
        }
        "environment" => {
            let me = User::invoking().unwrap();
            let says = "echo \"$HOME|$USER|$LOGNAME|$XDG_RUNTIME_DIR|$PRISM_CHILD|$OWN|$X\"";
            println!("USERS {}", printed(sh(says).as_user(&me).env("X", "given")));
            println!("PRISMS {}", printed(sh(says)));
        }
        "unstartable" => {
            let dir = std::path::PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
            let no_program = dir.join("data");
            fs::write(&no_program, "no program").unwrap();
            let os = |started: io::Result<child::Child>| started.err().and_then(|e| e.raw_os_error()).unwrap_or(0);
            let absent = os(Spawn::new(["/nonexistent/prism-no-such-binary"]).start());
            let unfound = os(Spawn::new(["prism-no-such-program"]).start());
            let denied = os(Spawn::new([&no_program]).start());
            let nul = Spawn::new(["true", "a\0b"]).start().err().map(|e| e.kind());
            println!("ERRNO {absent} {unfound} {denied} {}", nul == Some(io::ErrorKind::InvalidInput));
            let own = fs::read_to_string("/proc/self/cgroup").unwrap();
            let own = Path::new("/sys/fs/cgroup").join(own.lines().find_map(|l| l.strip_prefix("0::/")).unwrap());
            let mine = format!("prism-{}-", std::process::id());
            let left = fs::read_dir(own).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&mine)).count();
            println!("CGROUPS {left}");
        }
        "locked" => {
            let (soft, hard) = child::locked_limit().unwrap();
            let limits = |spawn: Spawn| match spawn.output() {
                Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
                Err(e) => format!("errno {}", e.raw_os_error().unwrap_or(0)),
            };
            println!("PLAIN {}", limits(sh(LOCKED)));
            println!("ENOUGH {}", limits(sh(LOCKED).locked(soft / 2)));
            println!("RAISED {}", limits(sh(LOCKED).locked(soft * 2)));
            println!("OVER {}", limits(sh(LOCKED).locked(hard.saturating_add(1 << 20))));
        }
        "replaced" => {
            fs::remove_file(std::env::current_exe().unwrap()).unwrap();
            let again = Spawn::new([child::OWN].into_iter().chain(HELPER)).env("PRISM_TEST_ROLE", "again");
            println!("STARTED {}", printed(again).lines().filter(|line| line.starts_with("AGAIN")).count());
        }
        "again" => println!("AGAIN"),
        other => panic!("unknown role {other}"),
    }
}

/// A run can wait an hour for the box, and an install in that hour puts
/// another file where its own was: It still starts itself again.
#[test]
fn a_prism_whose_file_was_replaced_as_it_ran_starts_itself_again() {
    let copy = fixture("replaced").join("prism-test");
    fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
    let helper = as_helper("replaced");
    let mut own = Command::new(&copy);
    own.args(helper.get_args());
    for (name, value) in helper.get_envs() {
        match value {
            Some(value) => own.env(name, value),
            None => own.env_remove(name),
        };
    }
    // A sibling test's fork holds the copy open to write until its child
    // execs, and a file open so does not start.
    let mut ran = own.output();
    let start = Instant::now();
    while ran.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::ExecutableFileBusy) && start.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(10));
        ran = own.output();
    }
    let out = ran.unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.lines().any(|line| line == "STARTED 1"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    assert!(!copy.exists(), "its file was gone as it did");
}

#[test]
fn a_child_given_the_terminal_holds_it_while_it_runs_and_prism_takes_it_back() {
    // script(1) runs the helper on a terminal of its own, in its foreground.
    let exe = std::env::current_exe().unwrap();
    let line = format!("'{}' {}", exe.display(), HELPER.join(" "));
    let out = on_its_own(Command::new("script").args(["-qec", &line, "/dev/null"]).env("PRISM_TEST_ROLE", "terminal"))
        .stdin(Stdio::null())
        .output()
        .expect("util-linux's script runs");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("HANDED=true BACK=true PLAIN=false"), "{text}");
}

#[test]
fn a_child_given_the_terminal_reads_prisms_stdin_where_another_reads_nothing() {
    let given = fixture("terminal-stdin").join("given");
    fs::write(&given, "").unwrap();
    let out = as_helper("stdin").stdin(fs::File::open(&given).unwrap()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains(&format!("GIVEN={} UNSET=/dev/null", given.display())), "{text}");
}

#[test]
fn a_stop_ends_the_group_on_its_first_signal() {
    let mut c = Spawn::new(["sleep", "30"]).start().unwrap();
    let pid = c.pid();
    assert!(c.running());
    let ended = c.stop();
    assert_eq!(ended.signal, Some(SIGTERM));
    assert_eq!(ended.sent, Some(SIGTERM));
    assert!(!ended.killed());
    assert!(!common::group_runs(pid));
}

#[test]
fn a_child_reads_the_file_it_is_given_and_nothing_unset() {
    let dir = fixture("stdin");
    let given = dir.join("given");
    fs::write(&given, "4\n2\n").unwrap();
    let echo = "while read -r l; do printf '%s\\n' \"$l\"; done";
    let out = sh(echo).stdin(fs::File::open(&given).unwrap()).output().unwrap();
    assert_eq!((out.ended.code, out.stdout.as_slice()), (Some(0), &b"4\n2\n"[..]));
    let bare = sh(echo).output().unwrap();
    assert_eq!((bare.ended.code, bare.stdout.len()), (Some(0), 0), "/dev/null unset");
}

#[test]
fn a_child_that_ignores_its_stop_signal_is_killed_past_the_bound() {
    let flag = fixture("child-ignores").join("trapped");
    let script = format!("trap '' TERM; touch '{}'; while :; do sleep 0.1; done", flag.display());
    let mut c = sh(&script).stop_bound(Duration::from_millis(300)).start().unwrap();
    c.ready(Duration::from_secs(5), Duration::from_millis(20), || flag.exists()).unwrap();
    let pid = c.pid();
    let start = Instant::now();
    let ended = c.stop();
    assert!(ended.killed(), "{ended}");
    assert_eq!(ended.signal, Some(SIGKILL));
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert!(!common::group_runs(pid));
}

#[test]
fn a_stop_waits_on_a_file_the_child_still_writes_and_kills_past_the_bound_without_one() {
    let dir = fixture("child-growing");
    // On SIGTERM it writes a line every 50 ms for a second, then ends in order.
    let writes = |out: &Path, up: &Path| {
        format!(
            "trap 'i=0; while [ $i -lt 20 ]; do echo line >> \"{}\"; sleep 0.05; i=$((i+1)); done; exit 0' TERM; touch \"{}\"; while :; do sleep 0.05; done",
            out.display(),
            up.display()
        )
    };
    let bound = Duration::from_millis(300);
    let lines = |out: &Path| fs::read_to_string(out).unwrap_or_default().lines().count();

    let (out, up) = (dir.join("held"), dir.join("held-up"));
    let mut held = sh(&writes(&out, &up)).stop_bound(bound).stop_waits_on(&out).start().unwrap();
    held.ready(Duration::from_secs(5), Duration::from_millis(20), || up.exists()).unwrap();
    let ended = held.stop();
    assert_eq!((ended.code, ended.sent), (Some(0), Some(SIGTERM)), "it wrote on past the bound and ended in order: {ended}");
    assert_eq!(lines(&out), 20);

    let (out, up) = (dir.join("cut"), dir.join("cut-up"));
    let mut cut = sh(&writes(&out, &up)).stop_bound(bound).start().unwrap();
    cut.ready(Duration::from_secs(5), Duration::from_millis(20), || up.exists()).unwrap();
    let ended = cut.stop();
    assert!(ended.killed(), "with no file to wait on, the bound ends it: {ended}");
    assert!(lines(&out) < 20);
}

#[test]
fn a_stop_reaches_everything_the_child_started() {
    let mut c = sh("sleep 30 & sleep 30 & wait").start().unwrap();
    let pid = c.pid();
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(5), || c.members().len() == 3), "the shell and its two sleeps run");
    c.stop();
    assert!(!common::group_runs(pid), "no process of the group is left");
}

#[test]
fn a_wait_ends_what_the_child_left_in_its_group() {
    let mut c = sh("sleep 30 & exit 0").start().unwrap();
    let pid = c.pid();
    let ended = c.wait().unwrap();
    assert_eq!(ended.code, Some(0));
    assert_eq!(ended.sent, None);
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || !common::group_runs(pid)), "the sleep it left is ended");
}

#[test]
fn dropping_a_child_stops_it() {
    let pid = {
        let c = Spawn::new(["sleep", "30"]).start().unwrap();
        c.pid()
    };
    assert!(!common::group_runs(pid));
}

#[test]
fn a_stop_takes_only_as_long_as_the_child_does_to_end() {
    // A stop that asked after its child every 20 ms took 20 ms at the least.
    let fastest = (0..5)
        .map(|_| {
            let mut c = Spawn::new(["sleep", "30"]).start().unwrap();
            std::thread::sleep(Duration::from_millis(20));
            let start = Instant::now();
            let ended = c.stop();
            let took = start.elapsed();
            assert_eq!(ended.sent, Some(SIGTERM));
            took
        })
        .min()
        .unwrap();
    assert!(fastest < Duration::from_millis(20), "the fastest of five stops took {fastest:?}");
}

/// A shell that takes `takes` seconds to end once it is told to, and makes
/// `up` once it would.
fn slow_to_stop(up: &Path, takes: &str) -> Spawn {
    sh(&format!("trap 'sleep {takes}; exit 0' TERM; touch '{}'; while :; do sleep 0.05; done", up.display()))
}

#[test]
fn children_told_to_stop_together_end_in_the_time_of_the_slowest() {
    let dir = fixture("child-together");
    let mut children: Vec<child::Child> = (0..4)
        .map(|i| {
            let up = dir.join(format!("up-{i}"));
            let mut c = slow_to_stop(&up, "0.3").start().unwrap();
            c.ready(Duration::from_secs(5), Duration::from_millis(20), || up.exists()).unwrap();
            c
        })
        .collect();
    let start = Instant::now();
    children.iter_mut().for_each(child::Child::stop_begin);
    for c in &mut children {
        assert!(c.stop_left().is_some_and(|left| left < Duration::from_secs(3)), "its bound of 3 s counts from its signal");
        let ended = c.stop();
        assert_eq!((ended.code, ended.sent), (Some(0), Some(SIGTERM)), "{ended}");
    }
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(300), "each takes 300 ms to end: {took:?}");
    assert!(took < Duration::from_millis(600), "four stops of 300 ms each, one after another, take 1.2 s: {took:?}");
}

#[test]
fn a_stop_signal_goes_out_once_however_often_the_stop_is_asked_for() {
    let dir = fixture("child-once");
    let (told, up) = (dir.join("told"), dir.join("up"));
    // It counts its signals, and ends in order 300 ms after the first.
    let script = format!(
        "trap 'echo told >> \"{0}\"' TERM; touch \"{1}\"; while [ ! -s \"{0}\" ]; do sleep 0.02; done; sleep 0.3",
        told.display(),
        up.display()
    );
    let mut c = sh(&script).start().unwrap();
    c.ready(Duration::from_secs(5), Duration::from_millis(20), || up.exists()).unwrap();
    assert_eq!(c.stop_left(), Some(Duration::from_secs(3)), "the whole bound, before a stop begins");
    c.stop_begin();
    std::thread::sleep(Duration::from_millis(50));
    c.stop_begin();
    std::thread::sleep(Duration::from_millis(50));
    let ended = c.stop();
    assert_eq!((ended.code, ended.sent), (Some(0), Some(SIGTERM)), "a second signal would have ended its sleep: {ended}");
    assert_eq!(fs::read_to_string(&told).unwrap(), "told\n");
}

#[test]
fn a_bounded_wait_ends_with_the_child_or_at_its_bound() {
    let mut quick = Spawn::new(["sleep", "0.05"]).start().unwrap();
    let start = Instant::now();
    assert!(quick.ended_within(Duration::from_secs(5)));
    assert!(start.elapsed() < Duration::from_secs(1), "the wait ends with the child, not at its bound");
    assert_eq!(quick.wait().unwrap().code, Some(0));

    let mut slow = Spawn::new(["sleep", "30"]).start().unwrap();
    let start = Instant::now();
    assert!(!slow.ended_within(Duration::from_millis(100)));
    assert!(start.elapsed() >= Duration::from_millis(100));
    assert!(slow.running());
}

#[test]
fn a_wait_on_several_children_ends_at_the_first_to_end() {
    let slow = Spawn::new(["sleep", "30"]).start().unwrap();
    let mut quick = Spawn::new(["sleep", "0.1"]).start().unwrap();
    let start = Instant::now();
    child::wait_any([&slow, &quick], &[], Duration::from_secs(5));
    let took = start.elapsed();
    assert!(took < Duration::from_secs(1), "it ends with the quick one, not at its bound: {took:?}");
    assert!(!quick.running());

    let start = Instant::now();
    child::wait_any([&slow], &[], Duration::from_millis(100));
    assert!(start.elapsed() >= Duration::from_millis(100), "with none ended it waits out its bound");
    child::wait_any([], &[], Duration::from_millis(1));

    // A descriptor of the caller's own ends the wait as a child's end does.
    let (mut says, hears) = UnixStream::pair().unwrap();
    let seen = seen_after(move || io::Write::write_all(&mut says, b"x").unwrap(), || child::wait_any([&slow], &[hears.as_fd()], Duration::from_secs(5)));
    assert!(seen < SEEN, "it ends as the descriptor reads ready: {seen:?}");
    let start = Instant::now();
    child::wait_any([], &[hears.as_fd()], Duration::from_secs(5));
    assert!(start.elapsed() < SEEN, "and a descriptor still ready ends the next at once");
}

/// A child's CPU time is the kernel's own count of it and whatever it started,
/// as it runs and once it has ended.
#[test]
fn a_child_s_cpu_time_counts_what_it_started_and_stands_past_its_end() {
    let spins = |seconds: &str| format!("timeout {seconds} sh -c 'while :; do :; done' & timeout {seconds} sh -c 'while :; do :; done'; wait");
    let t0 = Instant::now();
    let mut child = sh(&spins("0.4")).stdout(Output::Null).start().unwrap();
    assert!(!child.ended_within(Duration::from_millis(200)));
    let running = child.cpu().unwrap();
    child.wait().unwrap();
    let (ended, wall) = (child.cpu().unwrap(), t0.elapsed());
    assert!(running >= Duration::from_millis(50) && ended > running, "two that spin, 0.2 s in and at their end: {running:?} {ended:?}");
    assert!(ended >= Duration::from_millis(200) && ended <= 2 * wall + Duration::from_millis(50), "{ended:?} of {wall:?}");
    assert_eq!(child.stop().signal, None);
    assert_eq!(child.cpu(), Some(ended), "a second stop changes nothing of it");

    let mut idle = Spawn::new(["sleep", "0.3"]).start().unwrap();
    idle.wait().unwrap();
    assert!(idle.cpu().unwrap() < Duration::from_millis(50));
}

#[test]
fn a_detached_child_runs_on() {
    let c = Spawn::new(["sleep", "30"]).start().unwrap();
    let pid = c.detach();
    let _ends = Ends::with(pid);
    std::thread::sleep(Duration::from_millis(100));
    assert!(common::group_runs(pid));
    let end = child::end_group(pid, SIGTERM, Duration::from_secs(2));
    assert_eq!(end.sent, Some(SIGTERM));
    assert!(end.gone);
}

#[test]
fn a_start_waits_on_the_callers_readiness_test() {
    let dir = fixture("child-ready");
    let flag = dir.join("up");
    let script = format!("sleep 0.3; touch '{}'; sleep 30", flag.display());
    let mut c = sh(&script).start().unwrap();
    let start = Instant::now();
    c.ready(Duration::from_secs(5), Duration::from_millis(20), || flag.exists()).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(250));
    c.stop();
}

#[test]
fn an_early_exit_is_reported_with_its_logs_tail() {
    let dir = fixture("child-early");
    let log = dir.join("stderr");
    let mut c = sh("echo one >&2; echo two >&2; exit 3").stderr(Output::Path(log.clone())).start().unwrap();
    let err = c.ready(Duration::from_secs(5), Duration::from_millis(20), || false).unwrap_err();
    match &err {
        NotReady::Exited { ended, tail } => {
            assert_eq!(ended.code, Some(3));
            assert_eq!(tail, "one\ntwo");
        }
        other => panic!("{other}"),
    }
    assert_eq!(err.to_string(), "exited 3 before it was ready");
}

#[test]
fn readiness_has_a_bound() {
    let mut c = Spawn::new(["sleep", "30"]).start().unwrap();
    let err = c.ready(Duration::from_millis(200), Duration::from_millis(20), || false).unwrap_err();
    assert!(matches!(err, NotReady::Timeout { .. }), "{err}");
    c.stop();
}

/// A child that writes `says` to the descriptor it keeps after `after`
/// seconds and then runs on, and PRISM's end of that descriptor.
fn says_on_its_descriptor(after: &str, says: &str, then: &str) -> (child::Child, UnixStream) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let theirs = OwnedFd::from(theirs);
    let script = format!("sleep {after}; printf '{says}' >&{}; {then}", theirs.as_raw_fd());
    (sh(&script).keep(theirs).start().unwrap(), ours)
}

#[test]
fn a_wait_on_a_descriptor_ends_when_the_child_writes_to_it() {
    let (mut c, mut ours) = says_on_its_descriptor("0.3", "up\\n", "sleep 30");
    let start = Instant::now();
    c.ready_on(ours.as_fd(), Duration::from_secs(10)).unwrap();
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(250), "it waits for the write: {took:?}");
    assert!(took < Duration::from_secs(5), "and ends at it, not at its bound: {took:?}");
    let mut said = [0u8; 8];
    let n = ours.read(&mut said).unwrap();
    assert_eq!(&said[..n], b"up\n");
    assert!(c.running());
    c.stop();
}

#[test]
fn a_wait_on_a_descriptor_ends_with_the_child_or_at_its_bound() {
    let dir = fixture("child-ready-on");
    let log = dir.join("stderr");
    let (ours, theirs) = UnixStream::pair().unwrap();
    let mut gone = sh("echo no >&2; exit 4").keep(OwnedFd::from(theirs)).stderr(Output::Path(log)).start().unwrap();
    let start = Instant::now();
    // The child's end of the descriptor closes as it exits, which reads
    // ready too: Whichever the wait sees first, the child's end is what it
    // reports once the child is gone.
    let err = loop {
        match gone.ready_on(ours.as_fd(), Duration::from_secs(10)) {
            Ok(()) => assert!(start.elapsed() < Duration::from_secs(5), "the child's end is never reported"),
            Err(e) => break e,
        }
    };
    match &err {
        NotReady::Exited { ended, tail } => {
            assert_eq!(ended.code, Some(4));
            assert_eq!(tail, "no");
        }
        other => panic!("{other}"),
    }

    let (mut quiet, ours) = says_on_its_descriptor("30", "up", "true");
    let start = Instant::now();
    let err = quiet.ready_on(ours.as_fd(), Duration::from_millis(200)).unwrap_err();
    assert!(matches!(err, NotReady::Timeout { .. }), "{err}");
    assert!(start.elapsed() >= Duration::from_millis(200));
    quiet.stop();
}

#[test]
fn a_wait_on_several_descriptors_says_which_of_them_is_ready() {
    // The quiet pair's far end stays open here, so nothing is ever read on it.
    let (quiet_ours, _quiet_theirs) = UnixStream::pair().unwrap();
    let (mut c, mut ours) = says_on_its_descriptor("0.3", "up", "sleep 30");
    let start = Instant::now();
    let ready = c.ready_on_any(&[quiet_ours.as_fd(), ours.as_fd()], Duration::from_secs(10)).unwrap();
    assert_eq!(ready, [false, true], "the one written to, in the order they were given");
    assert!(start.elapsed() < Duration::from_secs(5), "it ends at the write, not at its bound");
    let mut said = [0u8; 8];
    assert_eq!(ours.read(&mut said).unwrap(), 2);
    let err = c.ready_on_any(&[quiet_ours.as_fd(), ours.as_fd()], Duration::from_millis(200)).unwrap_err();
    assert!(matches!(err, NotReady::Timeout { .. }), "with nothing more to read, its bound ends it: {err}");
    c.stop();
}

#[test]
fn a_write_to_a_watched_file_ends_a_wait_and_is_taken_once() {
    let dir = fixture("child-writes");
    let (quiet, written) = (dir.join("quiet"), dir.join("written"));
    fs::write(&quiet, "").unwrap();
    fs::write(&written, "").unwrap();
    let mut writes = prism_core::Writes::to(&[quiet.as_path(), written.as_path()]).unwrap();
    assert!(!writes.take(), "nothing is told of a file nobody wrote to");
    let mut c = sh(&format!("sleep 0.3; echo line >> '{}'; sleep 30", written.display())).start().unwrap();
    let start = Instant::now();
    c.ready_on(writes.event(), Duration::from_secs(10)).unwrap();
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(250) && took < Duration::from_secs(5), "the wait ends at the write: {took:?}");
    assert!(writes.take(), "the write is told");
    assert!(!writes.take(), "and told once");
    let err = c.ready_on(writes.event(), Duration::from_millis(200)).unwrap_err();
    assert!(matches!(err, NotReady::Timeout { .. }), "{err}");
    c.stop();
    let missing = prism_core::Writes::to(&[dir.join("absent").as_path()]).err().expect("a file that is not there");
    assert!(missing.to_string().contains("absent"), "{missing}");
}

/// A child that makes its file 130 ms after it starts: A wait that asked
/// every 100 ms would see the file 70 ms later.
#[test]
fn a_wait_on_what_the_kernel_tells_of_ends_as_it_tells_with_the_child_or_at_its_bound() {
    let dir = fixture("child-ready-as");
    let flag = dir.join("up");
    let mut c = sh(&format!("sleep 0.13; : > '{}'; exec sleep 30", flag.display())).start().unwrap();
    c.ready_as(&mut Changes::within(&dir), Duration::from_secs(10), || flag.exists()).unwrap();
    let late = fs::metadata(&flag).unwrap().modified().unwrap().elapsed().unwrap_or_default();
    assert!(late < SEEN, "the wait ends as the file is made: {late:?}");
    c.stop();

    let mut gone = sh("sleep 0.13; echo gone >&2; exit 3").stderr(Output::Path(dir.join("stderr"))).start().unwrap();
    let start = Instant::now();
    match gone.ready_as(&mut Changes::within(&dir), Duration::from_secs(10), || false).unwrap_err() {
        NotReady::Exited { ended, tail } => assert_eq!((ended.code, tail.as_str()), (Some(3), "gone")),
        other => panic!("{other}"),
    }
    assert!(start.elapsed() < Duration::from_secs(2), "its exit ends the wait");

    let mut quiet = Spawn::new(["sleep", "30"]).start().unwrap();
    let start = Instant::now();
    let err = quiet.ready_as(&mut Changes::within(&dir), Duration::from_millis(200), || false).unwrap_err();
    assert!(matches!(err, NotReady::Timeout { .. }), "{err}");
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(200) && took < Duration::from_millis(400), "its bound ends it and nothing sooner: {took:?}");
    quiet.stop();
}

/// Without root a child that runs as the invoking user keeps the environment
/// PRISM was started in, a HOME its caller pointed elsewhere among it, and
/// takes from the passwd database only what of its user's four is not set.
#[test]
fn a_child_inherits_the_log_and_keeps_its_callers_environment() {
    assert!(!prism_core::user::is_root(), "the suite runs as a user: Under root a child's four are the passwd database's");
    let dir = fixture("child-env");
    let me = User::invoking().unwrap();
    let out = as_helper("environment")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", dir.join("home"))
        .env("USER", "as-called")
        .env("OWN", "kept")
        .env_remove("LOGNAME")
        .env_remove("SUDO_USER")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let said = |what: &str| text.lines().find_map(|l| l.strip_prefix(what)).unwrap_or_else(|| panic!("{what}: {text}")).to_string();
    let (home, run) = (dir.join("home"), dir.display());
    assert_eq!(said("USERS "), format!("{}|as-called|{}|{run}|1|kept|given", home.display(), me.name), "LOGNAME alone is the passwd database's");
    assert_eq!(said("PRISMS "), format!("{}|as-called||{run}|1|kept|", home.display()), "a child that runs as PRISM does starts from PRISM's own");
}

#[test]
fn a_child_let_lock_memory_has_its_limit_raised_to_that_and_one_whose_limit_cannot_be_does_not_start() {
    let (_, hard) = child::locked_limit().unwrap();
    // The helper starts under a soft limit a quarter of its hard one, as a
    // shell lowers its own: 1024 KiB under no hard limit.
    let (low, top) = match hard {
        u64::MAX => (1024, "unlimited".to_string()),
        hard => (hard / 1024 / 4, (hard / 1024).to_string()),
    };
    assert!(low > 0, "a hard limit of {hard} bytes leaves no soft limit to raise");
    let mut lowered = Command::new("sh");
    lowered.args(["-c", "ulimit -S -l \"$0\" && exec \"$@\"", &low.to_string()]);
    let out = through(lowered, &as_helper("locked")).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let said = |what: &str| text.lines().find_map(|l| l.strip_prefix(what)).unwrap_or_else(|| panic!("{what}: {text}")).to_string();
    assert_eq!(said("PLAIN "), format!("{low} {top}"), "a child starts under PRISM's own limit");
    assert_eq!(said("ENOUGH "), format!("{low} {top}"), "a limit that takes what it is let lock is left as it is");
    assert_eq!(said("RAISED "), format!("{} {top}", low * 2), "the soft limit alone, under a hard one that takes it");
    let over = match (hard, prism_core::user::is_root()) {
        (u64::MAX, _) => "unlimited unlimited".to_string(),
        (hard, true) => format!("{0} {0}", hard / 1024 + 1024),
        (_, false) => "errno 1".to_string(),
    };
    assert_eq!(said("OVER "), over, "past the hard limit root raises both, and no other child starts");
}

#[test]
fn run_starts_and_waits() {
    assert_eq!(sh("exit 7").run().unwrap().code, Some(7));
    assert!(Spawn::new(["/nonexistent/prism-no-such-binary"]).run().is_err());
    assert!(Spawn::new(Vec::<String>::new()).start().is_err());
}

/// What `start` gives, asked again while the file it runs is still open to
/// write in a child another test's thread forked a moment ago.
fn once_free<T>(start: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let t0 = Instant::now();
    loop {
        match start() {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && t0.elapsed() < Duration::from_secs(2) => {
                std::thread::sleep(Duration::from_millis(5));
            }
            started => return started,
        }
    }
}

#[test]
fn a_program_that_cannot_start_says_why_and_leaves_no_cgroup() {
    let dir = fixture("unstartable");
    let out = as_helper("unstartable").env("PRISM_TEST_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let said = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_else(|| panic!("no {key} in {text}")).to_string();
    assert_eq!(said("ERRNO "), "2 2 13 true", "no such file twice, a file that is no program, a word with a NUL: {text}");
    assert_eq!(said("CGROUPS "), "0", "{text}");
}

#[test]
fn a_program_is_found_on_the_childs_own_path_and_a_file_with_no_interpreter_runs_under_sh() {
    let dir = fixture("path");
    std::os::unix::fs::symlink("/usr/bin/cat", dir.join("prism-test-cat")).unwrap();
    let path = format!("/nonexistent::{}:/usr/bin", dir.display());
    let found = Spawn::new(["prism-test-cat", "/proc/self/cmdline"]).env("PATH", &path).output().unwrap();
    assert_eq!(found.stdout, b"prism-test-cat\0/proc/self/cmdline\0", "found there, and named to itself as it was given");
    assert!(Spawn::new(["prism-test-cat"]).start().is_err(), "PRISM's own PATH does not hold it");
    let bare = dir.join("bare");
    program(&bare, "echo bare \"$1\"\n");
    let ran = once_free(|| Spawn::new([bare.as_os_str(), "word".as_ref()]).output()).unwrap();
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "bare word\n");
    let here = once_free(|| Spawn::new(["./bare", "there"]).cwd(&dir).output()).unwrap();
    assert_eq!(String::from_utf8_lossy(&here.stdout), "bare there\n", "a name with a slash is read from the child's directory");
}

#[test]
fn a_child_starts_with_no_signal_blocked_sigpipe_as_the_kernel_has_it_and_no_descriptor_of_prisms() {
    let status = String::from_utf8_lossy(&Spawn::new(["cat", "/proc/self/status"]).output().unwrap().stdout).into_owned();
    let mask = |key: &str| {
        let hex = status.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_else(|| panic!("no {key} in {status}"));
        u64::from_str_radix(hex.trim(), 16).unwrap()
    };
    assert_eq!(mask("SigBlk:"), 0, "PRISM blocks every signal across the start, and the program none");
    assert_eq!(mask("SigIgn:") & (1 << 12), 0, "SIGPIPE, which PRISM ignores, is the program's to take");
    // ls holds the directory it lists open at 3. What a plain command of the
    // standard library's lists is what this process leaves open by itself.
    let plain = Command::new("ls").arg("/proc/self/fd").output().unwrap().stdout;
    let ours = Spawn::new(["ls", "/proc/self/fd"]).output().unwrap().stdout;
    assert_eq!(String::from_utf8_lossy(&ours), String::from_utf8_lossy(&plain));
}

#[test]
fn output_gathers_both_streams_whatever_they_were_set_to() {
    let got = sh("printf 'out\\n'; printf 'err\\n' >&2; exit 3").stdout(Output::Null).output().unwrap();
    assert_eq!(got.ended.code, Some(3));
    assert_eq!(got.stdout, b"out\n");
    assert_eq!(got.stderr, b"err\n");
    let big = sh("dd if=/dev/zero bs=1000 count=300 status=none; dd if=/dev/zero bs=1000 count=300 status=none >&2")
        .output()
        .unwrap();
    assert_eq!((big.stdout.len(), big.stderr.len()), (300_000, 300_000));
    assert!(Spawn::new(["/nonexistent/prism-no-such-binary"]).output().is_err());
}

#[test]
fn tail_reads_the_last_lines() {
    let dir = fixture("child-tail");
    let file = dir.join("log");
    let text: String = (1..=100).map(|n| format!("line {n}\n")).collect();
    fs::write(&file, text).unwrap();
    assert_eq!(child::tail(&file, 3), "line 98\nline 99\nline 100");
    assert_eq!(child::tail(&file, 0), "");
    assert_eq!(child::tail(Path::new("/nonexistent/prism"), 3), "");
}

#[test]
fn a_process_s_start_is_the_one_the_kernel_names() {
    let me = std::process::id();
    let kernels = stat_of(me).expect("this process").1[19].parse().ok();
    assert!(kernels.is_some() && child::start_time(me) == kernels, "{kernels:?}");
    assert_eq!(child::start_time(u32::MAX), None);
}

#[test]
fn no_group_but_a_childs_is_ever_signalled() {
    let own = stat_of(std::process::id()).expect("this process").1[2].parse().expect("its group");
    for pgid in [0, 1, own] {
        let end = child::end_group(pgid, SIGTERM, Duration::from_millis(100));
        assert_eq!((end.sent, end.gone), (None, true), "group {pgid}");
    }
}

#[test]
fn a_child_runs_on_the_cpus_it_is_given_without_the_variables_it_drops() {
    let script = "while read -r k v; do [ \"$k\" = Cpus_allowed_list: ] && printf '%s' \"$v\"; done < /proc/self/status
printf ' %s' \"${HOME-unset}\"";
    let out = sh(script).cpus(&[0]).env_remove("HOME").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0 unset");
    assert!(sh("exit 0").cpus(&[]).run().is_err(), "an empty CPU list is refused");
    assert!(sh("exit 0").cpus(&[4096]).run().is_err(), "a CPU past the mask is refused");
}

/// The calling thread's CPUs, as the kernel lists them.
fn thread_cpus() -> String {
    let status = std::fs::read_to_string("/proc/thread-self/status").unwrap();
    status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).unwrap().trim().to_string()
}

#[test]
fn a_pinned_thread_runs_on_its_cpus_until_it_lets_go() {
    let before = thread_cpus();
    {
        let _pinned = prism_core::affinity::Pinned::to(&[0]).unwrap();
        assert_eq!(thread_cpus(), "0");
        let out = sh("while read -r k v; do case $k in Cpus_allowed_list:) printf %s \"$v\" ;; esac; done < /proc/self/status")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "0", "what it starts runs there too");
    }
    assert_eq!(thread_cpus(), before, "free again once it drops");
    assert!(prism_core::affinity::Pinned::to(&[]).is_err());
}

#[test]
fn a_thread_held_before_its_pin_goes_back_to_the_cpus_it_had() {
    let own = prism_core::affinity::own_cpus().unwrap();
    // Every CPU but the last, where there is more than one: A hold that is
    // not every CPU the thread has.
    let some = &own[..own.len().saturating_sub(1).max(1)];
    let _held = prism_core::affinity::Pinned::to(some).unwrap();
    let held = thread_cpus();
    {
        let _pinned = prism_core::affinity::Pinned::to(&some[..1]).unwrap();
        assert_eq!(thread_cpus(), some[0].to_string());
    }
    assert_eq!(thread_cpus(), held, "held to what it had, and not free of it");
}

#[test]
fn a_thread_of_another_process_is_held_on_the_one_cpu_named() {
    let own = prism_core::affinity::own_cpus().unwrap();
    assert!(!own.is_empty() && own.windows(2).all(|pair| pair[0] < pair[1]), "the calling thread's CPUs, ascending: {own:?}");
    let cpu = *own.last().unwrap();
    let mut c = sh("sleep 30").start().unwrap();
    prism_core::affinity::hold(c.pid(), cpu).unwrap();
    let status = fs::read_to_string(format!("/proc/{}/status", c.pid())).unwrap();
    let allowed = status.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).unwrap().trim();
    assert_eq!(allowed, cpu.to_string());
    c.stop();
    assert!(prism_core::affinity::hold(c.pid(), u32::MAX).is_err(), "no CPU has that number");
}

