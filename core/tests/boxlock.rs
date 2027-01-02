mod common;

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use common::{HELPER, as_helper, fixture, on_its_own, signal, until_ready};
use prism_core::boxlock::{self, BoxLock, Hold, Holder};
use prism_core::child::{self, Spawn};
use prism_core::{guard, journal};

/// The test binary run again as a run that takes the lock PRISM_TEST_LOCK
/// names: It says how it stands to the box, and its own pid and its
/// parent's, or holds the lock until it is stopped.
#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = common::role() else { return };
    let path = PathBuf::from(std::env::var_os("PRISM_TEST_LOCK").expect("the lock's path"));
    if role == "holds" {
        let _guard = guard::install();
        let _lock = BoxLock::take(&path, None).expect("its turn comes");
        println!("READY");
        thread::sleep(Duration::from_secs(60));
        return;
    }
    let (me, parent) = (std::process::id(), std::os::unix::process::parent_id());
    match BoxLock::take(&path, None).expect("the lock is taken or found held") {
        Hold::Own(_lock) => println!("OWN {me} {parent}"),
        Hold::Under(holder) => println!("UNDER {} {} {me} {parent}", holder.pid, holder.name),
        Hold::Never(name) => println!("NEVER {name}"),
    }
}

/// How a run that takes the lock at `path` stands to the box when `launcher`
/// starts it, and what it logged.
fn taken_under(launcher: &[&OsStr], path: &Path) -> (Vec<String>, Vec<String>) {
    let mut words: Vec<OsString> = launcher.iter().map(|word| word.to_os_string()).collect();
    words.push(std::env::current_exe().expect("the test binary").into_os_string());
    words.extend(HELPER.map(OsString::from));
    let out = on_its_own(Command::new(&words[0]).args(&words[1..]).env("PRISM_TEST_ROLE", "take").env("PRISM_TEST_LOCK", path))
        .output()
        .expect("the launcher runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    let stood = text.lines().find(|l| l.starts_with("OWN ") || l.starts_with("UNDER ")).unwrap_or_else(|| panic!("no standing in {text}"));
    (stood.split(' ').map(String::from).collect(), common::logged(&out.stdout))
}

/// Whether the lock comes free: A sibling test's fork holds a copy of every
/// descriptor this process has, the lock's among them, until its child execs.
fn frees(path: &Path) -> bool {
    common::wait_for(Duration::from_secs(2), Duration::from_millis(10), || BoxLock::try_take(path, None).unwrap().is_some())
}

#[test]
fn one_holder_at_a_time() {
    let path = fixture("lock-one").join("nested/dirs/box.lock");
    let first = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    assert!(path.exists(), "the file and its parents are made");
    assert!(BoxLock::try_take(&path, None).unwrap().is_none(), "a second holder waits");
    assert_eq!(first.path(), path);
    drop(first);
    assert!(frees(&path), "free again once dropped");
}

/// flock(1) hands its descriptor to the command it runs, so the holder is
/// stopped as a group: Every process holding the descriptor ends.
#[test]
fn the_lock_is_flock_and_excludes_another_flock_holder() {
    let dir = fixture("lock-flock");
    let path = dir.join("guest.lock");
    let ready = dir.join("held");
    let mut holder = Spawn::new([
        OsStr::new("flock"),
        OsStr::new("-x"),
        path.as_os_str(),
        OsStr::new("sh"),
        OsStr::new("-c"),
        OsStr::new("touch \"$0\"; sleep 30"),
        ready.as_os_str(),
    ])
    .start()
    .expect("flock(1) runs");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || ready.exists()));
    assert!(BoxLock::try_take(&path, None).unwrap().is_none(), "flock(1) holds it");
    holder.stop();
    assert!(frees(&path), "free once its holder ended");
}

/// A holder this process does not descend from is another run, and is
/// waited for.
#[test]
fn take_waits_for_a_holder_that_did_not_start_the_run() {
    let dir = fixture("lock-wait");
    let path = dir.join("box.lock");
    let ready = dir.join("held");
    let mut holder = Spawn::new([
        OsStr::new("flock"),
        OsStr::new("-x"),
        path.as_os_str(),
        OsStr::new("sh"),
        OsStr::new("-c"),
        OsStr::new("touch \"$0\"; sleep 0.6"),
        ready.as_os_str(),
    ])
    .start()
    .expect("flock(1) runs");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || ready.exists()));
    let start = Instant::now();
    let hold = BoxLock::take(&path, None).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(300), "{:?}", start.elapsed());
    assert!(matches!(hold, Hold::Own(_)), "the lock is this run's own once the other let go");
    holder.stop();
}

/// The kernel's table of locks names who took a lock and lists who waits on
/// it, which is how an arm sees a command of its own waiting on its hold.
#[test]
fn the_lock_names_who_took_it_and_who_waits_on_it() {
    let path = fixture("lock-waiters").join("box.lock");
    assert_eq!(boxlock::holder(&path), None, "no file, no holder");
    let held = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    assert_eq!(boxlock::holder(&path).map(|by| by.pid), Some(std::process::id()));
    assert!(held.waiters().is_empty(), "{:?}", held.waiters());
    let mut waiter = Spawn::new([OsStr::new("flock"), path.as_os_str(), OsStr::new("true")]).start().expect("flock(1) runs");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || held.waiters() == [waiter.pid()]), "{:?}", held.waiters());
    drop(held);
    assert!(waiter.ended_within(Duration::from_secs(5)), "the waiter takes the lock let go, and ends");
    assert!(common::wait_for(Duration::from_secs(2), Duration::from_millis(10), || boxlock::holder(&path).is_none()));
}

/// A holder asks who waits on its lock as the kernel tells of the lock's
/// file and on no clock: Nothing is due while no other process has the file
/// open, an open made 130 ms into a wait ends it within 45 ms, a process
/// that waits on the lock is found, and nothing is due once it has gone.
#[test]
fn a_holder_asks_who_waits_as_the_locks_file_is_opened_and_on_no_clock() {
    let path = fixture("lock-waiting").join("box.lock");
    let held = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    let mut waiting = held.waiting();
    assert!(waiting.event().is_some(), "the kernel tells of the lock's file");
    assert_eq!(waiting.among(|| panic!("no table is read, so no one is asked who is inside")), None);
    assert_eq!(waiting.ask(), Duration::MAX, "no other process has the lock's file open");

    let start = Instant::now();
    let opener = {
        let path = path.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(130));
            fs::File::open(path).expect("the lock's file opens")
        })
    };
    child::wait_any([], waiting.event().as_slice(), Duration::from_secs(5));
    let woke = start.elapsed();
    assert!(woke >= Duration::from_millis(130) && woke < Duration::from_millis(175), "{woke:?}");
    let open = opener.join().expect("the opener ends");
    assert_eq!(waiting.among(Vec::new), None, "it is open, and no one waits");
    assert!(waiting.ask() <= Duration::from_secs(1), "the table is due again while the file is open: {:?}", waiting.ask());
    drop(open);
    let quiet = |waiting: &mut boxlock::Waiting| {
        waiting.among(Vec::new);
        waiting.ask() == Duration::MAX
    };
    assert!(common::wait_for(Duration::from_secs(2), Duration::from_millis(5), || quiet(&mut waiting)), "closed, and nothing is due");

    let mut waiter = Spawn::new([OsStr::new("flock"), path.as_os_str(), OsStr::new("true")]).start().expect("flock(1) runs");
    let (start, mut found) = (Instant::now(), None);
    while found.is_none() && start.elapsed() < Duration::from_secs(5) {
        child::wait_any([], waiting.event().as_slice(), waiting.ask().min(Duration::from_secs(5)));
        found = waiting.among(|| vec![waiter.pid()]);
    }
    assert_eq!(found, Some(waiter.pid()), "the waiter is found as it waits");
    waiter.stop();
    assert!(common::wait_for(Duration::from_secs(2), Duration::from_millis(5), || quiet(&mut waiting)), "the waiter gone, nothing is due");
}

/// A run that waited its turn says since when it has the box, and not when
/// it started: The run here stands 1.5 s in the line first.
#[test]
fn a_holder_that_is_a_prism_is_named_with_since_when_it_has_the_box() {
    let path = fixture("lock-since").join("box.lock");
    let mut before = Spawn::new([OsStr::new("flock"), path.as_os_str(), OsStr::new("sleep"), OsStr::new("1.5")]).start().expect("flock(1) runs");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || boxlock::holder(&path).is_some()));
    let mut run = as_helper("holds").env("PRISM_TEST_LOCK", &path).stdout(Stdio::piped()).spawn().unwrap();
    let _reader = until_ready(run.stdout.take().unwrap());
    before.stop();
    let by = boxlock::holder(&path).expect("the run holds it");
    assert_eq!(by.pid, run.id());
    let (started, since) = (by.started().unwrap(), by.since().expect("its journal says"));
    let waited = since.duration_since(started).unwrap();
    assert!(waited >= Duration::from_millis(400) && waited < Duration::from_secs(5), "to the second: {waited:?}");
    let said = by.said();
    assert!(said.contains(", with the box since ") && !said.contains(", started "), "{said}");
    signal(run.id(), "TERM");
    run.wait().unwrap();
}

/// How long a process of a run's own stands in the line for a lock that run
/// does not hold is told from the lock's file alone: Nothing is read until
/// someone opens it, another's wait counts for nothing, and a wait ends as
/// the process takes the lock.
#[test]
fn a_wait_for_a_lock_the_run_leaves_to_its_child_is_told_from_its_file() {
    let path = fixture("lock-queued").join("box.lock");
    let held = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    assert_eq!(boxlock::under(&path).map(|by| by.pid), Some(std::process::id()), "this process holds it");
    let mut queued = boxlock::Queued::at(&path, None).unwrap();
    assert_eq!(queued.look(|| panic!("no one waits, so no one is asked who is inside")), None);
    assert_eq!((queued.ask(), queued.waited()), (Duration::MAX, Duration::ZERO), "no one has opened the lock's file");

    let mut waiter = Spawn::new([OsStr::new("flock"), path.as_os_str(), OsStr::new("sleep"), OsStr::new("30")]).start().expect("flock(1) runs");
    let until = |queued: &mut boxlock::Queued, inside: Vec<u32>, want: bool, bound: u64| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(bound) {
            child::wait_any([], queued.event().as_slice(), queued.ask().min(Duration::from_millis(500)));
            if queued.look(|| inside.clone()) == Some(want) {
                return true;
            }
        }
        false
    };
    assert!(!until(&mut queued, vec![1], true, 2), "another's wait is none of the run's");
    assert_eq!(queued.waited(), Duration::ZERO);
    // Someone opens the file again, and the one inside stands in the line.
    drop(fs::File::open(&path).unwrap());
    assert!(until(&mut queued, vec![waiter.pid()], true, 5), "it stands in the line");
    thread::sleep(Duration::from_millis(300));
    assert!(queued.waited() >= Duration::from_millis(300) && queued.ask() <= Duration::from_secs(1), "{:?}", queued.waited());
    drop(held);
    assert!(until(&mut queued, vec![waiter.pid()], false, 5), "it has the lock");
    let waited = queued.waited();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(queued.waited(), waited, "and its wait is over");
    waiter.stop();
    assert!(boxlock::under(&path).is_none(), "nothing this process descends from holds it");
}

/// Who holds the box is said by name, command and start, and a holder that
/// did not take the lock itself is found by the descriptor it holds it with.
#[test]
fn a_holder_is_named_with_its_command_and_its_start_whoever_took_the_lock() {
    let dir = fixture("lock-holder");
    let path = dir.join("box.lock");
    let ready = dir.join("held");
    fs::write(&path, "").unwrap();
    // A shell that locked descriptor 9 with flock(1) and became a sleep: The
    // table of locks names the flock, which has exited, and the sleep holds
    // on.
    let script = "exec 9<\"$0\"; flock 9; touch \"$1\"; exec sleep 30";
    let mut sleep = Spawn::new([OsStr::new("sh"), OsStr::new("-c"), OsStr::new(script), path.as_os_str(), ready.as_os_str()])
        .start()
        .expect("sh runs");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || ready.exists()));
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || boxlock::holder(&path).is_some_and(|by| by.name == "sleep")));
    let by = boxlock::holder(&path).expect("a held lock");
    assert_eq!((by.pid, by.command().as_str()), (sleep.pid(), "sleep 30"), "{by:?}");
    let said = by.said();
    let clock = said.strip_prefix(&format!("sleep (pid {}), sleep 30, started ", sleep.pid())).unwrap_or_else(|| panic!("{said}"));
    assert!(clock.len() == 8 && clock.as_bytes()[2] == b':' && clock.as_bytes()[5] == b':', "a time of today: {said}");
    let running = by.started().expect("its start").elapsed().unwrap_or_default();
    assert!(running < Duration::from_secs(60), "{running:?}");
    sleep.stop();
    assert!(common::wait_for(Duration::from_secs(2), Duration::from_millis(10), || boxlock::holder(&path).is_none()));

    // A command that runs long is cut, on one line.
    let long = "x".repeat(300);
    let mut wordy = Spawn::new(["sh", "-c", "sleep 30\n:", long.as_str()]).start().expect("sh runs");
    let command = Holder { pid: wordy.pid(), name: "sh".into() }.command();
    assert!(command.starts_with("sh -c sleep 30 : xxx") && command.ends_with("x...") && command.chars().count() == 123, "{command}");
    wordy.stop();
    assert_eq!(Holder { pid: wordy.pid(), name: String::new() }.command(), "", "nothing is left of one that has exited");
}

/// The lock is taken once in a run: A run started by the process that holds
/// it goes under that hold at once, whoever took the lock and however the
/// holder came by it.
#[test]
fn a_run_goes_under_the_hold_of_the_process_that_started_it() {
    let path = fixture("lock-under").join("box.lock");
    let started = Instant::now();

    // This process holds it and starts the run itself, as an arm starts an
    // arm.
    let held = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    let (stood, logged) = taken_under(&[], &path);
    assert_eq!((stood[0].as_str(), stood[1].parse::<u32>().unwrap()), ("UNDER", std::process::id()), "{stood:?}");
    assert_eq!(stood[1], stood[4], "its holder is its parent");
    assert!(logged.iter().any(|l| l.ends_with(&format!("(pid {}) started this run and holds the box: the run goes under that hold", std::process::id()))), "{logged:?}");
    drop(held);
    assert!(frees(&path));

    // A shell that locked descriptor 9 with flock(1): The table of locks
    // names a flock that has exited, and the shell holds on.
    let shell = [OsStr::new("sh"), OsStr::new("-c"), OsStr::new("exec 9<\"$0\"; flock 9; \"$@\" 9<&-"), path.as_os_str()];
    let (stood, _) = taken_under(&shell, &path);
    assert_eq!((stood[0].as_str(), stood[2].as_str()), ("UNDER", "sh"), "{stood:?}");
    assert_eq!(stood[1], stood[4], "its holder is the shell that started it");
    assert!(frees(&path));

    // flock(1) that keeps the descriptor to itself.
    let (stood, _) = taken_under(&[OsStr::new("flock"), OsStr::new("-o"), path.as_os_str()], &path);
    assert_eq!((stood[0].as_str(), stood[2].as_str()), ("UNDER", "flock"), "{stood:?}");
    assert_eq!(stood[1], stood[4]);
    assert!(frees(&path));

    // flock(1) that hands the descriptor on, with a fork and without: The
    // run holds the box itself from its first instruction.
    for launcher in [vec![OsStr::new("flock"), path.as_os_str()], vec![OsStr::new("flock"), OsStr::new("--no-fork"), path.as_os_str()]] {
        let (stood, logged) = taken_under(&launcher, &path);
        assert_eq!(stood[0], "UNDER", "{stood:?}");
        assert_eq!(stood[1], stood[3], "its holder is itself: {stood:?}");
        assert!(logged.iter().any(|l| l.ends_with("): it goes under that hold") && l.contains("this run was started holding the box (")), "{logged:?}");
        assert!(frees(&path));
    }
    assert!(started.elapsed() < Duration::from_secs(20), "no form waited on its own launcher");
}

/// A child handed a share of the lock holds it once its taker lets go, and a
/// child started beside it without one never holds it.
#[test]
fn a_child_that_keeps_a_share_holds_the_lock_for_its_life() {
    let path = fixture("lock-share").join("box.lock");
    let lock = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    let mut bare = Spawn::new(["sleep", "30"]).start().expect("sleep runs");
    let mut kept = Spawn::new(["sleep", "30"]).keep(lock.share().unwrap()).start().expect("sleep runs");
    drop(lock);
    assert!(BoxLock::try_take(&path, None).unwrap().is_none(), "the child with the share holds it");
    kept.stop();
    assert!(frees(&path), "free once that child ended, the other running on");
    bare.stop();
}

/// What an unload needs: The scheduler a load left holds the box through
/// its share, and the run that takes it down takes that hold beside it
/// first, so the box is no other run's between the scheduler's end and what
/// the unload does next.
#[test]
fn a_hold_taken_beside_a_holders_outlives_the_holder() {
    let path = fixture("lock-beside").join("box.lock");
    let lock = BoxLock::try_take(&path, None).unwrap().expect("a free lock");
    let mut bare = Spawn::new(["sleep", "30"]).start().expect("sleep runs");
    let mut kept = Spawn::new(["sleep", "30"]).keep(lock.share().unwrap()).start().expect("sleep runs");
    drop(lock);
    assert!(BoxLock::beside(&path, bare.pid()).unwrap().is_none(), "a process with no descriptor on the lock has no hold to take");
    let beside = BoxLock::beside(&path, kept.pid()).unwrap().expect("the hold of the child with the share");
    kept.stop();
    assert!(BoxLock::try_take(&path, None).unwrap().is_none(), "held on past the child");
    assert_eq!(boxlock::holder(&path).map(|by| by.pid), Some(std::process::id()), "and this process is who holds it now");
    drop(beside);
    assert!(frees(&path), "free once that hold is let go");
    bare.stop();

    let absent = fixture("lock-beside-none").join("box.lock");
    assert!(BoxLock::beside(&absent, std::process::id()).unwrap().is_none(), "no file, no hold");
}


/// The kernel hands its table of locks out a page a read, and a lock let go
/// of between two reads moves each one after it up a place, past the reader.
/// A lock that is held has its holder all the same. The table lists the locks
/// each CPU took in the CPUs' order, so this one is taken on the last of them
/// and those that come and go are ahead of it.
#[test]
fn a_holder_is_named_while_other_locks_come_and_go() {
    let dir = fixture("lock-table");
    let path = dir.join("box.lock");
    let status = fs::read_to_string("/proc/self/status").expect("this process's status");
    let cpus = status.lines().find_map(|line| line.strip_prefix("Cpus_allowed_list:")).expect("the CPUs it may run on").trim();
    let last = cpus.rsplit(['-', ',']).next().unwrap();
    let mut held = Command::new("taskset");
    held.args(["-c", last, "flock", "--no-fork"]).arg(&path).args(["sh", "-c", "echo READY; exec sleep 60"]).stdout(Stdio::piped());
    let mut held = held.spawn().expect("taskset and flock, of util-linux");
    until_ready(held.stdout.take().expect("its stdout is piped"));
    let stop = AtomicBool::new(false);
    let missed = thread::scope(|scope| {
        for at in 0..3 {
            let files: Vec<File> = (0..40).map(|n| File::create(dir.join(format!("passes-{at}-{n}"))).unwrap()).collect();
            let stop = &stop;
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    files.iter().for_each(|file| file.lock().unwrap());
                    files.iter().for_each(|file| file.unlock().unwrap());
                }
            });
        }
        let missed = (0..1500).filter(|_| boxlock::holder(&path).is_none_or(|by| by.pid != held.id())).count();
        stop.store(true, Ordering::Relaxed);
        missed
    });
    held.kill().and_then(|()| held.wait()).expect("it ends");
    assert_eq!(missed, 0, "of 1500 asks");
}
