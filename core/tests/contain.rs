mod common;

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use common::{Ends, as_a_user, as_helper, fixture, gone, logged, message, role, runs, signal, stat_of, through, until_ready};
use prism_core::boxlock::BoxLock;
use prism_core::child::{self, Output, Spawn};
use prism_core::guard::{self, Replay, Stage, Undo};
use prism_core::journal;
use prism_core::{Processes, SIGINT, SIGKILL, Spent};

/// A shell that starts a sleep in a session of its own, so outside the
/// shell's group, writes the sleep's pid to the file it is named after, and
/// goes on only once the sleep leads that session.
const ESCAPES: &str =
    "setsid sleep 300 & echo $! > \"$0\"; until read -r x x x x x sid x < /proc/$!/stat && [ \"$sid\" = \"$!\" ]; do :; done";

/// The CPU time a burner takes before it ends.
const BURNED: Duration = Duration::from_millis(300);

/// A stand-in for a sched_ext scheduler, in the directory it is named
/// after: Up once its `up` file is there, it takes 0.3 s to stop, and
/// writes to `saw` what the width's file read as it went.
const SCHEDULER: &str = "trap 'sleep 0.3; cat \"$0/width\" > \"$0/saw\"; exit 0' TERM; : > \"$0/up\"; while :; do sleep 0.05; done";

fn escaping(script: &str, pid_file: &Path) -> Spawn {
    Spawn::new([OsStr::new("sh"), OsStr::new("-c"), OsStr::new(script), pid_file.as_os_str()])
}

/// The sleep a script started in a session of its own, once it runs.
fn escapee(pid_file: &Path) -> Option<u32> {
    let pid: u32 = fs::read_to_string(pid_file).ok()?.trim().parse().ok()?;
    let (name, fields) = stat_of(pid)?;
    (name == "sleep" && fields.get(3) == Some(&pid.to_string())).then_some(pid)
}

/// The cgroup a process is in, as the kernel's tree names it.
fn cgroup_of(pid: u32) -> String {
    let text = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    text.lines().find_map(|l| l.strip_prefix("0::")).unwrap_or("").to_string()
}

fn cgroup_dir(name: &str) -> PathBuf {
    Path::new("/sys/fs/cgroup").join(name.trim_start_matches('/'))
}

/// Each child of process `pid` with its name, one that ended and was never
/// waited for among them.
fn children_of(pid: u32) -> Vec<(u32, String)> {
    let mine = pid.to_string();
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|p| stat_of(p).filter(|(_, fields)| fields.get(1) == Some(&mine)).map(|(name, _)| (p, name)))
        .collect()
}

/// The watcher of the PRISM process `pid`: Its child named prismwatch.
fn watcher_of(pid: u32) -> Option<u32> {
    children_of(pid).into_iter().find(|(_, name)| name == "prismwatch").map(|(p, _)| p)
}

fn found_watcher(pid: u32) -> u32 {
    let mut watcher = None;
    common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || {
        watcher = watcher_of(pid);
        watcher.is_some()
    });
    watcher.expect("the helper's watcher")
}

/// What the host lane holds, on files of the test's own: A width and a
/// governor, a directory that goes with the run, a unit to start again, and
/// one change undone before the run dies.
fn holds(dir: &Path) {
    let put = |name: &str, value: &str| Replay::Write { path: dir.join(name), value: value.to_string() };
    let back = |name: &str, value: &'static str| {
        let file = dir.join(name);
        Box::new(move || fs::write(file, value).unwrap()) as Undo
    };
    let (width, governor, undone) = (dir.join("width"), dir.join("governor"), dir.join("undone"));
    guard::hold_with(Stage::Host, "width", &[put("width", "1")], || fs::write(&width, "0").map(|()| ((), back("width", "1")))).unwrap();
    guard::hold_with(Stage::Host, "governor", &[put("governor", "powersave")], || {
        fs::write(&governor, "performance").map(|()| ((), back("governor", "powersave")))
    })
    .unwrap();
    let scratch = dir.join("scratch");
    fs::create_dir_all(scratch.join("deep")).unwrap();
    fs::write(scratch.join("deep/file"), "left").unwrap();
    guard::register_with(Stage::Final, "scratch", &[Replay::Remove { path: scratch }], || {}).unwrap();
    let started = dir.join("started");
    let argv = ["sh", "-c", "echo started >> \"$0\"", started.to_str().unwrap()].map(OsString::from).to_vec();
    guard::register_with(Stage::Final, "start scx.service", &[Replay::Run { argv, bound: Duration::from_secs(5) }], || {}).unwrap();
    let back = undone.clone();
    let (_, early) = guard::hold_with(Stage::Host, "undone", &[put("undone", "replayed")], || {
        fs::write(&undone, "changed").map(|()| ((), Box::new(move || fs::write(back, "put back").unwrap()) as Undo))
    })
    .unwrap();
    guard::run(early);
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let pid_file = dir.join("escapee");
    let up = |c: &mut child::Child| {
        c.ready(Duration::from_secs(5), Duration::from_millis(10), || escapee(&pid_file).is_some()).expect("the sleep runs");
    };
    match role.as_str() {
        "stop" => {
            let mut plain = Spawn::new(["sh", "-c", "sleep 300 & wait"]).start().unwrap();
            let mut c = escaping(&format!("{ESCAPES}; wait"), &pid_file).start().unwrap();
            up(&mut c);
            println!("INSIDE {}", cgroup_of(escapee(&pid_file).unwrap()));
            let inside = c.members();
            println!("MEMBERS {} {} {}", inside.contains(&c.pid()), inside.contains(&escapee(&pid_file).unwrap()), inside.contains(&plain.pid()));
            println!("STOPPED {} {}", c.stop().sent.unwrap_or(0), plain.stop().sent.unwrap_or(0));
            let left: Vec<String> = c.left().iter().map(|l| format!("{}:{}", l.name, l.pid)).collect();
            println!("LEFT {} {}", left.join(","), plain.left().len());
        }
        "wait" => {
            let ended = escaping(ESCAPES, &pid_file).run().unwrap();
            println!("ENDED {}", ended.code.unwrap_or(-1));
        }
        "interrupt" | "killed" => {
            let _guard = guard::install();
            let mut c = escaping(&format!("{ESCAPES}; wait"), &pid_file).start().unwrap();
            up(&mut c);
            if role == "killed" {
                holds(&dir);
            }
            println!("INSIDE {}", cgroup_of(escapee(&pid_file).unwrap()));
            println!("READY");
            std::thread::sleep(Duration::from_secs(60));
            println!("NOT ENDED");
        }
        "armed" => {
            let _guard = guard::install();
            holds(&dir);
            let mut scheduler = Spawn::new([OsStr::new("sh"), OsStr::new("-c"), OsStr::new(SCHEDULER), dir.as_os_str()])
                .stage(Stage::Scheduler)
                .start()
                .unwrap();
            scheduler.ready(Duration::from_secs(5), Duration::from_millis(10), || dir.join("up").exists()).expect("the scheduler's stand-in runs");
            println!("INSIDE {}", cgroup_of(scheduler.pid()));
            println!("READY");
            std::thread::sleep(Duration::from_secs(60));
            println!("NOT ENDED");
        }
        "fresh" => {
            let _guard = guard::install();
            guard::exit(0);
        }
        "slow" => {
            let _guard = guard::install();
            let started = dir.join("started");
            let argv = ["sh", "-c", "sleep 1; echo started >> \"$0\"", started.to_str().unwrap()].map(OsString::from).to_vec();
            guard::register_with(Stage::Final, "start scx.service", &[Replay::Run { argv, bound: Duration::from_secs(5) }], || {}).unwrap();
            println!("READY");
            std::thread::sleep(Duration::from_secs(60));
            println!("NOT ENDED");
        }
        // A start that returns before what it started names itself, as
        // systemctl start does for a unit whose scheduler has yet to load.
        "starts" => {
            let _guard = guard::install();
            let argv = ["touch", dir.join("asked").to_str().unwrap()].map(OsString::from).to_vec();
            let bound = Duration::from_millis(std::env::var("PRISM_TEST_BOUND").unwrap().parse().unwrap());
            let replay = [
                Replay::Run { argv, bound: Duration::from_secs(5) },
                Replay::Await { path: dir.join("object/names"), value: "scx".into(), bound },
            ];
            guard::register_with(Stage::Final, "start scx.service", &replay, || {}).unwrap();
            println!("READY");
            std::thread::sleep(Duration::from_secs(60));
            println!("NOT ENDED");
        }
        "named" => {
            let lock = BoxLock::try_take(&dir.join("box.lock"), None).unwrap();
            println!("TOOK {} {}", lock.is_some(), fs::read_to_string(dir.join("object/names")).unwrap_or_default().trim());
        }
        "handed" => {
            let _guard = guard::install();
            let err = guard::exec(as_helper("became").env("PRISM_TEST_DIR", &dir));
            panic!("the helper became no other: {err}");
        }
        "became" => {
            let children: Vec<String> = children_of(std::process::id()).into_iter().map(|(_, name)| name).collect();
            println!("CHILDREN {} {}", children.len(), children.join(","));
            println!("JOURNALS {}", fs::read_dir(dir.join("prism/runs")).map_or(0, Iterator::count));
        }
        "queued" => {
            let lock = BoxLock::try_take(&dir.join("box.lock"), None).unwrap();
            println!("TOOK {} {}", lock.is_some(), dir.join("started").exists());
        }
        "signalled" => {
            let _guard = guard::install();
            let held = dir.join("held");
            let own = cgroup_dir(&cgroup_of(std::process::id()));
            let mine = format!("prism-{}-", std::process::id());
            let pipe = held.clone();
            // The start waits to open its child's output, a pipe nothing
            // reads yet, with the child's cgroup made: Frozen there, the
            // child is born frozen, and is signalled before it takes a step.
            let holder = std::thread::spawn(move || {
                let mut cgroup = None;
                common::wait_for(Duration::from_secs(10), Duration::from_millis(1), || {
                    let made = fs::read_dir(&own).ok().and_then(|all| {
                        all.flatten().find(|e| e.file_name().to_string_lossy().starts_with(&mine)).map(|e| e.path())
                    });
                    cgroup = made;
                    cgroup.is_some()
                });
                let frozen = cgroup.as_ref().is_some_and(|c| fs::write(c.join("cgroup.freeze"), "1").is_ok());
                let _reads = fs::File::open(&pipe);
                let cgroup = cgroup.filter(|_| frozen)?;
                let mut born = None;
                common::wait_for(Duration::from_secs(10), Duration::from_millis(1), || {
                    born = fs::read_to_string(cgroup.join("cgroup.procs")).ok().and_then(|text| text.trim().parse::<u32>().ok());
                    born.is_some()
                });
                let sent = born.is_some_and(|pid| {
                    Command::new("kill").arg("-HUP").arg(pid.to_string()).status().is_ok_and(|status| status.success())
                });
                let _ = fs::write(cgroup.join("cgroup.freeze"), "0");
                born.filter(|_| sent)
            });
            let ended = Spawn::new(["sleep", "5"]).stdout(Output::Path(held)).stderr(Output::Null).run().unwrap();
            let signalled = holder.join().unwrap();
            println!("ENDED {} {}", signalled.is_some(), ended.signal.unwrap_or(0));
            guard::exit(0);
        }
        "detached" => {
            let _guard = guard::install();
            let c = Spawn::new(["sleep", "300"]).stdout(Output::Null).stderr(Output::Null).start().unwrap();
            println!("INSIDE {}", cgroup_of(c.pid()));
            let pid = c.detach();
            println!("DETACHED {pid} {}", cgroup_of(pid));
            guard::exit(0);
        }
        "burns" => {
            // Spin until this thread has run for BURNED, as the kernel
            // counts it: A read that fails ends the spin, and the test.
            let run_ns = || {
                let stat = fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
                stat.split_whitespace().next().and_then(|ns| ns.parse::<u128>().ok()).unwrap_or(u128::MAX)
            };
            while run_ns() < BURNED.as_nanos() {
                std::hint::spin_loop();
            }
        }
        "accounts" => {
            let burner = || {
                let mut argv = vec![std::env::current_exe().unwrap().into_os_string()];
                argv.extend(["--exact", "helper", "--nocapture", "--test-threads=1", "--quiet"].map(OsString::from));
                argv
            };
            // A child of PRISM's, read while it runs and once it is gone.
            let before = Spent::now().unwrap();
            let were = Processes::now();
            let mut c = Spawn::new(burner())
                .env("PRISM_TEST_ROLE", "burns")
                .env("PRISM_TEST_DIR", &dir)
                .stdout(Output::Null)
                .stderr(Output::Null)
                .start()
                .unwrap();
            let inside = cgroup_dir(&cgroup_of(c.pid()));
            let seen = common::wait_for(Duration::from_secs(10), Duration::from_millis(10), || {
                before.until(&Spent::now().unwrap()).own >= BURNED / 6
            });
            println!("LIVE {}", seen && c.running());
            let named = were.until(&Processes::now());
            println!("NAMED {} {}", named.iter().any(|t| t.pid == c.pid()), named.iter().any(|t| t.pid == std::process::id()));
            let beside = prism_core::threads_beside();
            println!("BESIDE {} {} {}", beside.contains(&std::process::id()), beside.contains(&c.pid()), beside.contains(&1));
            println!("ENDED {}", c.wait().unwrap().code.unwrap_or(-1));
            println!("GONE {}", !inside.exists());
            println!("CHILD {}", before.until(&Spent::now().unwrap()).own.as_millis());
            // A process started with no child of PRISM's around it.
            let before = Spent::now().unwrap();
            let mut apart = as_helper("burns").env("PRISM_TEST_DIR", &dir).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            println!("APART {}", prism_core::threads_beside().contains(&apart.id()));
            let ran = apart.wait().unwrap();
            let took = before.until(&Spent::now().unwrap());
            println!("OUTSIDE {} {} {}", ran.success(), took.own.as_millis(), took.others.as_millis());
            println!("SHARE {} {}", took.others_pct(), 100.0 * took.others.as_secs_f64() / took.wall.as_secs_f64());
            // What a process outside PRISM took, by its pid and name: A
            // shell that spins until it is killed, read twice while it runs.
            let were = Processes::now();
            let mut spinner =
                Command::new("/bin/sh").args(["-c", "while :; do :; done"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let pid = spinner.id();
            let its = |from: &Processes| from.until(&Processes::now()).into_iter().find(|t| t.pid == pid);
            let took_some = |from: &Processes| {
                common::wait_for(Duration::from_secs(10), Duration::from_millis(10), || its(from).is_some_and(|t| t.cpu >= BURNED / 6))
            };
            let first = took_some(&were);
            let mid = Processes::now();
            let second = took_some(&mid);
            let now = Processes::now();
            let all = were.until(&now);
            let ordered = all.windows(2).all(|pair| pair[0].cpu >= pair[1].cpu);
            let whole = all.into_iter().find(|t| t.pid == pid);
            let since = mid.until(&now).into_iter().find(|t| t.pid == pid);
            let ms = |t: &Option<prism_core::Took>| t.as_ref().map_or(0, |t| t.cpu.as_millis());
            let name = whole.as_ref().map_or(String::new(), |t| t.name.clone());
            let pct = whole.as_ref().map_or(0.0, |t| t.pct);
            println!("SPINNER {first} {second} {name} {} {} {pct} {ordered}", ms(&whole), ms(&since));
            let _ = spinner.kill();
            let _ = spinner.wait();
        }
        "scoped" => {
            let _guard = guard::install();
            println!("OWN {}", cgroup_of(std::process::id()));
            println!("LAST {}", std::env::args().next_back().unwrap_or_default());
            println!("RUNTIME {}", std::env::var("XDG_RUNTIME_DIR").unwrap_or_default());
            let c = Spawn::new(["sleep", "300"]).stdout(Output::Null).stderr(Output::Null).start().unwrap();
            println!("INSIDE {}", cgroup_of(c.pid()));
            guard::exit(0);
        }
        other => panic!("unknown role {other}"),
    }
}

/// The words after `key` on the line a helper printed it on.
fn said(text: &str, key: &str) -> Vec<String> {
    text.lines().find_map(|l| l.strip_prefix(key)).map(|rest| rest.split_whitespace().map(String::from).collect()).unwrap_or_default()
}

/// The messages `out` logged, each checked to come after the one before it
/// in `expected`, which names each by how it starts.
fn in_order(out: &str, expected: &[String]) {
    let lines = logged(out.as_bytes());
    let mut from = 0;
    for want in expected {
        let at = lines[from..].iter().position(|l| message(l).starts_with(want.as_str()));
        from += at.unwrap_or_else(|| panic!("no '{want}' after line {from} of:\n{}", lines.join("\n"))) + 1;
    }
}

#[test]
fn a_stop_names_and_ends_what_left_the_childs_group() {
    let dir = fixture("contain-stop");
    let out = as_helper("stop").env("PRISM_TEST_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = escapee_was(&dir);
    assert_eq!(said(&text, "STOPPED "), ["15", "15"], "both ended on their first signal: {text}");
    let left: Vec<String> = logged(&out.stdout).into_iter().filter(|l| l.contains("left running outside its group")).collect();
    assert_eq!(left.len(), 1, "the child that left nothing says nothing: {text}");
    assert!(left[0].contains("[WARN]") && left[0].ends_with(&format!("ended now: sleep (pid {pid})")), "{}", left[0]);
    assert_eq!(said(&text, "LEFT "), [format!("sleep:{pid}"), "0".to_string()], "each child holds what its own stop ended: {text}");
    assert!(gone(pid), "the sleep that left the group is ended");
    let inside = &said(&text, "INSIDE ")[0];
    assert!(inside.rsplit('/').next().unwrap().starts_with("prism-"), "it ran in a cgroup of the child's own: {inside}");
    assert!(!cgroup_dir(inside).exists(), "the cgroup is removed");
    assert_eq!(said(&text, "MEMBERS "), ["true", "true", "false"], "a child's members are itself and what left its group, and no other child: {text}");
}

/// The pid a helper's escaping script wrote.
fn escapee_was(dir: &Path) -> u32 {
    fs::read_to_string(dir.join("escapee")).expect("the script wrote its sleep's pid").trim().parse().unwrap()
}

#[test]
fn a_wait_names_and_ends_what_the_child_left_outside_its_group() {
    let dir = fixture("contain-wait");
    let out = as_helper("wait").env("PRISM_TEST_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let pid = escapee_was(&dir);
    assert_eq!(said(&text, "ENDED "), ["0"], "{text}");
    assert!(text.contains(&format!("sh left running outside its group, ended now: sleep (pid {pid})")), "{text}");
    assert!(gone(pid));
}

/// A run makes its journal and then locks it, and a run that starts between
/// the two finds the journal there with its lock free: It is its run's own,
/// since that run is still there. The journal of a run that is gone, its
/// lock free, is done and removed.
#[test]
fn a_starting_run_leaves_the_journal_of_a_run_still_there() {
    let dir = fixture("contain-starting");
    let runs = dir.join("prism/runs");
    fs::create_dir_all(&runs).unwrap();
    let me = std::process::id();
    let started = child::start_time(me).expect("this process's start");
    let (there, gone) = (runs.join(format!("{me}-{started}.journal")), runs.join(format!("{me}-{}.journal", started + 1)));
    fs::write(&there, "").unwrap();
    fs::write(&gone, "").unwrap();
    let out = as_helper("fresh").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(there.exists(), "the journal of a run still there is left to it");
    assert!(!gone.exists(), "the journal of a run that is gone is done and removed");
}

#[test]
fn an_interrupt_ends_what_left_the_childs_group_and_the_watcher_with_it() {
    let dir = fixture("contain-interrupt");
    let mut helper =
        as_helper("interrupt").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).stdout(Stdio::piped()).spawn().unwrap();
    let (before, mut reader) = until_ready(helper.stdout.take().unwrap());
    let pid = escapee_was(&dir);
    let watcher = found_watcher(helper.id());
    assert_eq!(stat_of(watcher).unwrap().1[3], watcher.to_string(), "the watcher leads a session of its own");
    assert_eq!(cgroup_of(watcher), cgroup_of(helper.id()), "and stays out of every child's cgroup");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 1, "the run keeps one journal");
    signal(helper.id(), "INT");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGINT));
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    assert!(rest.contains(&format!("sh left running outside its group, ended now: sleep (pid {pid})")), "{rest}");
    assert!(!rest.contains("ended without its cleanup"), "the watcher finds nothing to do: {rest}");
    assert!(gone(pid) && gone(watcher));
    assert!(!cgroup_dir(&said(&before, "INSIDE ")[0]).exists());
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "a cleanup that ran leaves no journal");
}

/// What cleaning up after the "killed" helper says, in the guard's order:
/// The child, the host's changes newest first, then the last stage.
fn cleanup_said(dir: &Path, helper: u32) -> Vec<String> {
    vec![
        format!("PRISM {helper} ended without its cleanup: Cleaning up after it"),
        "sh was left running: Ending ".to_string(),
        format!("governor: {} is powersave again", dir.join("governor").display()),
        format!("width: {} is 1 again", dir.join("width").display()),
        "start scx.service: sh -c ".to_string(),
        format!("scratch: {} is removed", dir.join("scratch").display()),
        format!("PRISM {helper} is cleaned up after"),
    ]
}

fn put_back(dir: &Path, pid: u32, inside: &str) {
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    assert_eq!((read("width").as_str(), read("governor").as_str()), ("1", "powersave"), "the host's files are as they were");
    assert_eq!(read("started"), "started\n", "the command ran once");
    assert!(!dir.join("scratch").exists(), "the directory that went with the run is removed, with what it held");
    assert_eq!(read("undone"), "put back", "an undo that ran is not done again");
    assert!(gone(pid), "the sleep that left the group is ended");
    assert!(!cgroup_dir(inside).exists(), "the cgroup is removed");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
}

#[test]
fn a_killed_prism_is_cleaned_up_after_by_its_watcher_in_the_guards_order() {
    let dir = fixture("contain-killed");
    let mut helper =
        as_helper("killed").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).stdout(Stdio::piped()).spawn().unwrap();
    let (before, mut reader) = until_ready(helper.stdout.take().unwrap());
    let pid = escapee_was(&dir);
    helper.kill().unwrap();
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    in_order(&rest, &cleanup_said(&dir, helper.id()));
    assert!(rest.contains(&format!("sleep (pid {pid})")), "the sleep is named: {rest}");
    assert!(!rest.contains("undone:"), "{rest}");
    put_back(&dir, pid, &said(&before, "INSIDE ")[0]);
}

/// A run that holds a width, a governor, a unit to start again and a
/// scheduler's stand-in, up to its READY line.
fn armed(dir: &Path, mut helper: Command) -> (std::process::Child, String, BufReader<ChildStdout>) {
    let mut helper = helper.env("PRISM_TEST_DIR", dir).env("XDG_RUNTIME_DIR", dir).stdout(Stdio::piped()).spawn().unwrap();
    let (before, reader) = until_ready(helper.stdout.take().unwrap());
    (helper, before, reader)
}

#[test]
fn an_exit_unloads_the_scheduler_and_waits_for_it_to_be_gone_before_it_puts_the_host_back() {
    let dir = fixture("contain-armed-exit");
    let (mut helper, before, mut reader) = armed(&dir, as_helper("armed"));
    signal(helper.id(), "INT");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGINT));
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    assert_eq!(read("saw").trim(), "0", "the width was still narrowed when the scheduler went: {rest}");
    assert_eq!((read("width").as_str(), read("governor").as_str()), ("1", "powersave"), "and the host is back after it");
    assert!(!cgroup_dir(&said(&before, "INSIDE ")[0]).exists(), "the scheduler's cgroup is removed");
    assert!(!rest.contains("ended without its cleanup"), "the watcher finds nothing to do: {rest}");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "a cleanup that ran leaves no journal");
}

#[test]
fn a_watcher_unloads_a_killed_runs_scheduler_before_it_puts_the_host_back() {
    let dir = fixture("contain-armed-killed");
    let (mut helper, before, mut reader) = armed(&dir, as_helper("armed"));
    helper.kill().unwrap();
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    let who = format!("PRISM {}", helper.id());
    in_order(
        &rest,
        &[
            format!("{who} ended without its cleanup: Cleaning up after it"),
            "sh was left running: Ending ".to_string(),
            format!("governor: {} is powersave again", dir.join("governor").display()),
            format!("width: {} is 1 again", dir.join("width").display()),
            "start scx.service: sh -c ".to_string(),
            format!("{who} is cleaned up after"),
        ],
    );
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    assert_eq!(read("saw").trim(), "0", "the width was still narrowed when the scheduler went: {rest}");
    assert_eq!((read("width").as_str(), read("governor").as_str()), ("1", "powersave"));
    assert_eq!(read("started"), "started\n", "the unit's start ran once, last");
    assert!(!cgroup_dir(&said(&before, "INSIDE ")[0]).exists(), "the scheduler's cgroup is removed");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
}

/// A kill of the whole cgroup a run is in takes the run and everything it
/// started at once. The watcher of a run under root stands outside that
/// cgroup; here the test moves the watcher out, as far as its own cgroup.
#[test]
fn a_kill_of_the_cgroup_a_run_is_in_is_cleaned_up_after_by_a_watcher_out_of_its_reach() {
    let dir = fixture("contain-armed-cgroup");
    let own = cgroup_dir(&cgroup_of(std::process::id()));
    let scope = own.join(format!("prism-test-scope-{}", std::process::id()));
    fs::create_dir(&scope).expect("a cgroup for the run");
    // A shell moves itself into the scope and becomes the helper there.
    let mut born_there = Command::new("sh");
    born_there.arg("-c").arg("echo $$ > \"$0/cgroup.procs\" && exec \"$@\"").arg(&scope);
    let (mut helper, before, mut reader) = armed(&dir, through(born_there, &as_helper("armed")));
    assert_eq!(cgroup_dir(&cgroup_of(helper.id())), scope, "the run is in the scope");
    let inside = cgroup_dir(&said(&before, "INSIDE ")[0]);
    assert!(inside.starts_with(&scope), "and so is its scheduler: {}", inside.display());
    let watcher = found_watcher(helper.id());
    fs::write(own.join("cgroup.procs"), watcher.to_string()).expect("the watcher moves out of the scope");
    fs::write(scope.join("cgroup.kill"), "1").expect("the scope takes a kill");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    let mut rest = String::new();
    reader.read_to_string(&mut rest).unwrap();
    let who = format!("PRISM {}", helper.id());
    in_order(
        &rest,
        &[
            format!("{who} ended without its cleanup: Cleaning up after it"),
            format!("governor: {} is powersave again", dir.join("governor").display()),
            format!("width: {} is 1 again", dir.join("width").display()),
            "start scx.service: sh -c ".to_string(),
            format!("{who} is cleaned up after"),
        ],
    );
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    assert_eq!((read("width").as_str(), read("governor").as_str()), ("1", "powersave"), "the host's files are as they were");
    assert_eq!(read("started"), "started\n", "the unit's start ran once");
    assert!(gone(watcher), "the watcher ends once the box is back");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
    let left: Vec<PathBuf> = fs::read_dir(&scope).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    assert!(left.is_empty(), "no cgroup of the run is left in the scope: {left:?}");
    fs::remove_dir(&scope).expect("the scope holds nothing");
}

/// The `scoped` helper, started where a user's PRISM can make no cgroup, as
/// in an SSH or console login's session scope: A cgroup of the test's own
/// with its write bit taken away, which a shell moves itself into and
/// becomes the helper in, a word that holds a $ last on its command line.
/// `path` is the PATH the helper is given, where not the test's own. The
/// cgroup comes back with the helper's pid and what it wrote.
fn scoped_where_its_user_owns_no_cgroup(dir: &Path, path: Option<&str>) -> (PathBuf, u32, std::process::Output) {
    let own = cgroup_dir(&cgroup_of(std::process::id()));
    let foreign = own.join(format!("prism-test-{}", dir.file_name().unwrap().to_string_lossy()));
    fs::create_dir(&foreign).expect("a cgroup to start the run in");
    fs::set_permissions(&foreign, fs::Permissions::from_mode(0o555)).expect("the cgroup gives up its write bit");
    let mut run = as_helper("scoped");
    run.arg("$HOME");
    let mut born_there = Command::new("/bin/sh");
    born_there.arg("-c").arg("echo $$ > \"$0/cgroup.procs\" && exec \"$@\"").arg(&foreign);
    let mut born_there = through(born_there, &run);
    if let Some(path) = path {
        born_there.env("PATH", path);
    }
    let helper = born_there.env("PRISM_TEST_DIR", dir).env("XDG_RUNTIME_DIR", dir).stdout(Stdio::piped()).spawn().unwrap();
    let pid = helper.id();
    (foreign, pid, helper.wait_with_output().unwrap())
}

/// A user's PRISM that can make no cgroup where it is started runs again in
/// a scope the user's systemd makes for it: Under the same pid, with the
/// command line and the runtime directory it was given, its child inside.
#[test]
fn a_run_without_root_where_its_user_owns_no_cgroup_takes_a_scope_of_its_own() {
    as_a_user();
    let dir = fixture("contain-scope");
    let (foreign, pid, out) = scoped_where_its_user_owns_no_cgroup(&dir, None);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let scope = cgroup_dir(&said(&text, "OWN ")[0]);
    let name = scope.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with(&format!("prism-{pid}-")) && name.ends_with(".scope"), "the run is in a scope named for it: {}", scope.display());
    let line = format!("{} is not PRISM's to make a cgroup in: Taking a scope of its own, {name}", foreign.display());
    assert!(logged(&out.stdout).iter().any(|l| message(l) == line), "it says where it goes: {text}");
    let inside = cgroup_dir(&said(&text, "INSIDE ")[0]);
    assert!(inside.starts_with(&scope) && inside != scope, "its child is in a cgroup inside the scope: {}", inside.display());
    assert_eq!(said(&text, "LAST "), ["$HOME"], "its command line is as it was given");
    assert_eq!(said(&text, "RUNTIME "), [dir.to_str().unwrap()], "and so is its runtime directory");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
    assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(20), || !scope.exists()), "the scope ends with the run");
    fs::remove_dir(&foreign).expect("the cgroup the run was started in holds nothing");
}

/// Where no scope can be taken, here with no systemd-run on the PATH to ask
/// through, a run starts nothing: It says why and exits 2, with no journal
/// opened.
#[test]
fn a_run_that_can_take_no_scope_starts_nothing_and_exits_2() {
    as_a_user();
    let dir = fixture("contain-no-scope");
    let (foreign, _, out) = scoped_where_its_user_owns_no_cgroup(&dir, Some("/nonexistent"));
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{text}");
    let lines = logged(&out.stdout);
    let refusal = lines.iter().map(|l| message(l)).find(|m| m.contains("systemd-run did not run")).unwrap_or_else(|| panic!("it says why: {text}"));
    assert!(
        refusal.starts_with(&format!("{} is not PRISM's to make a cgroup in, and systemd-run did not run to ask for a scope: ", foreign.display())),
        "{refusal}"
    );
    assert!(refusal.ends_with(": Run it as root, or from a scope of the user's own, as a desktop terminal is"), "{refusal}");
    assert!(said(&text, "OWN ").is_empty(), "nothing ran: {text}");
    assert!(!dir.join("prism").exists(), "no journal was opened");
    fs::remove_dir(&foreign).expect("the cgroup the run was started in holds nothing");
}

#[test]
fn the_next_run_cleans_up_after_a_prism_whose_watcher_died_too() {
    let dir = fixture("contain-stale");
    let mut helper =
        as_helper("killed").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).stdout(Stdio::piped()).spawn().unwrap();
    let (before, _reader) = until_ready(helper.stdout.take().unwrap());
    let pid = escapee_was(&dir);
    let watcher = found_watcher(helper.id());
    signal(watcher, "KILL");
    assert!(gone(watcher));
    helper.kill().unwrap();
    helper.wait().unwrap();
    assert!(runs(pid), "nothing has cleaned up yet");
    assert_eq!(fs::read_to_string(dir.join("width")).unwrap(), "0");
    let out = as_helper("fresh").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    in_order(&String::from_utf8_lossy(&out.stdout), &cleanup_said(&dir, helper.id()));
    put_back(&dir, pid, &said(&before, "INSIDE ")[0]);
}

#[test]
fn a_run_that_takes_the_box_waits_out_the_cleanup_after_a_run_that_died() {
    let dir = fixture("contain-settle");
    let mut helper =
        as_helper("slow").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).stdout(Stdio::piped()).spawn().unwrap();
    let (_, mut reader) = until_ready(helper.stdout.take().unwrap());
    helper.kill().unwrap();
    helper.wait().unwrap();
    let out = as_helper("queued").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(said(&text, "TOOK "), ["true", "true"], "it holds the box only once the dead run's command has run: {text}");
    let mut said_by_either = String::new();
    reader.read_to_string(&mut said_by_either).unwrap();
    said_by_either.push_str(&text);
    let who = format!("PRISM {}", helper.id());
    in_order(&said_by_either, &[format!("{who} ended without its cleanup"), format!("{who} is cleaned up after")]);
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
}

/// A helper that owes a start and its wait, killed once it is ready: What
/// the cleanup after it said, and what the next run found as it took the
/// box.
fn killed_owing_a_start(dir: &Path, bound_ms: &str) -> (String, Vec<String>) {
    let mut helper = as_helper("starts")
        .env("PRISM_TEST_DIR", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("PRISM_TEST_BOUND", bound_ms)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (_, mut reader) = until_ready(helper.stdout.take().unwrap());
    helper.kill().unwrap();
    helper.wait().unwrap();
    let out = as_helper("named").env("PRISM_TEST_DIR", dir).env("XDG_RUNTIME_DIR", dir).output().unwrap();
    // The cleanup is the watcher's, or the next run's where that run finds
    // the journal's lock free ahead of the watcher: What either logged.
    let mut cleaned = String::new();
    reader.read_to_string(&mut cleaned).unwrap();
    let next = String::from_utf8_lossy(&out.stdout);
    cleaned.push_str(&next);
    (cleaned, said(&next, "TOOK "))
}

#[test]
fn a_replayed_start_waits_for_what_it_started_to_name_itself() {
    // What the start asks for runs outside PRISM, as a unit does under
    // systemd, and names itself 0.4 s after it is asked.
    let dir = fixture("contain-await");
    let names = dir.join("object/names");
    let mut manager = Command::new("sh")
        .args(["-c", "until [ -e \"$0/asked\" ]; do sleep 0.01; done; sleep 0.4; mkdir \"$0/object\"; echo scx > \"$0/object/names\""])
        .arg(&dir)
        .spawn()
        .unwrap();
    let (cleaned, took) = killed_owing_a_start(&dir, "5000");
    assert_eq!(took, ["true", "scx"], "the next run takes the box only once what the start started names itself: {cleaned}");
    let reads = format!("start scx.service: {} reads scx ", names.display());
    let lines = logged(cleaned.as_bytes());
    assert_eq!(lines.iter().filter(|l| message(l).starts_with(&reads)).count(), 1, "the cleanup waits for it, once: {cleaned}");
    assert!(manager.wait().unwrap().success());

    // What never names itself costs the cleanup the wait's bound, and the
    // watcher says so and goes on.
    let dir = fixture("contain-await-none");
    let (cleaned, took) = killed_owing_a_start(&dir, "300");
    assert_eq!(took, ["true"], "{cleaned}");
    assert!(dir.join("asked").exists(), "the start ran");
    let never = format!("start scx.service: {} does not read scx 0.3 s on", dir.join("object/names").display());
    let lines = logged(cleaned.as_bytes());
    assert_eq!(lines.iter().filter(|l| message(l) == never).count(), 1, "{cleaned}");
}

#[test]
fn a_prism_that_becomes_another_program_leaves_it_no_watcher_and_no_journal() {
    let dir = fixture("contain-handed");
    let out = as_helper("handed").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert_eq!(said(&text, "CHILDREN "), ["0"], "the watcher is waited for ahead of the hand-over: {text}");
    assert_eq!(said(&text, "JOURNALS "), ["0"], "and the journal is removed: {text}");
}

#[test]
fn a_signal_that_reaches_a_child_before_its_program_runs_is_the_childs_own_and_prism_runs_on() {
    let dir = fixture("contain-signalled");
    assert!(Command::new("mkfifo").arg(dir.join("held")).status().unwrap().success());
    let out = as_helper("signalled").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "PRISM took the child's signal for its own: {:?}\n{text}", out.status);
    assert_eq!(said(&text, "ENDED "), ["true", "1"], "the hangup sent to the child alone ended it: {text}");
    assert!(!text.contains("interrupted"), "{text}");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the run ended in order");
}

/// The mean time one of `n` runs of `run` takes, `apart` slept between two.
fn mean_of(n: u32, apart: Duration, mut run: impl FnMut()) -> Duration {
    let mut spent = Duration::ZERO;
    for _ in 0..n {
        std::thread::sleep(apart);
        let t0 = Instant::now();
        run();
        spent += t0.elapsed();
    }
    spent / n
}

#[test]
fn a_cgroup_of_its_own_costs_a_childs_start_and_end_a_bounded_time() {
    let plain = || assert!(Command::new("true").status().unwrap().success());
    let contained = || assert_eq!(Spawn::new(["true"]).run().unwrap().code, Some(0));
    // A child that joined its cgroup by a write would wait out a grace
    // period of the kernel's, some milliseconds, unless another had joined a
    // moment before: One born inside waits for none, started alone or not.
    let alone = Duration::from_millis(25);
    let (bare, bare_alone) = (mean_of(20, Duration::ZERO, plain), mean_of(10, alone, plain));
    let (together, apart) = (mean_of(20, Duration::ZERO, contained), mean_of(10, alone, contained));
    println!("COST plain {bare:?} and {bare_alone:?} alone, contained {together:?} together and {apart:?} alone");
    // The start alone, which is what a phase's clock sees of it.
    let mut plain_running = Vec::new();
    let mut running = Vec::new();
    let quiet = || Spawn::new(["sleep", "30"]).stdout(Output::Null).stderr(Output::Null);
    let start_bare = mean_of(20, Duration::ZERO, || plain_running.push(Command::new("sleep").arg("30").spawn().unwrap()));
    let start_bare_alone = mean_of(10, alone, || plain_running.push(Command::new("sleep").arg("30").spawn().unwrap()));
    // The standard library forks, where it otherwise shares its memory with
    // the child until the exec, for a child that takes a user.
    let me = prism_core::user::euid();
    let start_forked =
        mean_of(20, Duration::ZERO, || plain_running.push(Command::new("sleep").arg("30").uid(me).spawn().unwrap()));

    let start_together = mean_of(20, Duration::ZERO, || running.push(quiet().start().unwrap()));
    let start_apart = mean_of(10, alone, || running.push(quiet().start().unwrap()));
    // What of a contained start is the making of its cgroup, timed on one
    // made beside the test's own.
    let beside = cgroup_dir(&cgroup_of(std::process::id())).join(format!("cost-{}", std::process::id()));
    let mut making = Duration::ZERO;
    for _ in 0..20 {
        let t0 = Instant::now();
        fs::create_dir(&beside).unwrap();
        making += t0.elapsed();
        fs::remove_dir(&beside).unwrap();
    }
    println!(
        "START plain {start_bare:?} and {start_bare_alone:?} alone, forked {start_forked:?}, contained {start_together:?} together and {start_apart:?} alone, a cgroup made in {:?}",
        making / 20
    );
    for mut c in plain_running {
        c.kill().unwrap();
        c.wait().unwrap();
    }
    // A stop waits on the child's end itself: One that asked after it every
    // 20 ms took 20 ms. Half are stopped one by one, half told to stop
    // together and then stopped.
    let mut together_stopped = running.split_off(running.len() / 2);
    let t0 = Instant::now();
    for c in &mut running {
        c.stop();
    }
    let stop_each = t0.elapsed() / running.len() as u32;
    let t0 = Instant::now();
    together_stopped.iter_mut().for_each(child::Child::stop_begin);
    for c in &mut together_stopped {
        c.stop();
    }
    let stop_together = t0.elapsed() / together_stopped.len() as u32;
    println!("STOP contained {stop_each:?} each one by one, {stop_together:?} each told together");
    assert!(stop_each < Duration::from_millis(5), "a contained child's stop: {stop_each:?}");
    assert!(stop_together < Duration::from_millis(5), "a contained child's stop, told with the rest: {stop_together:?}");
    let few_forks = start_forked * 4 + Duration::from_millis(1);
    assert!(start_apart < few_forks, "a child started alone: {start_apart:?}, where the standard library's fork takes {start_forked:?}");
    assert!(together < Duration::from_millis(50), "children started together: {together:?} each, {bare:?} with no cgroup");
    assert!(apart < Duration::from_millis(100), "a child started alone: {apart:?}, {bare_alone:?} with no cgroup");
}

#[test]
fn a_stop_waits_for_what_left_the_group_only_until_the_kernel_says_it_ended() {
    let dir = fixture("contain-event");
    // The kernel says when a cgroup empties: The stop waits on that, not out
    // a bound and not to the next of its own looks.
    let quickest = (0..3)
        .map(|i| {
            let pid_file = dir.join(format!("escapee-{i}"));
            let mut c = escaping(&format!("{ESCAPES}; wait"), &pid_file).start().unwrap();
            c.ready(Duration::from_secs(5), Duration::from_millis(10), || escapee(&pid_file).is_some()).unwrap();
            let pid = escapee(&pid_file).unwrap();
            let t0 = Instant::now();
            c.stop();
            let took = t0.elapsed();
            assert!(!runs(pid), "what left the group has ended by the time the stop returns");
            assert_eq!(c.left().iter().map(|l| l.pid).collect::<Vec<_>>(), [pid]);
            took
        })
        .min()
        .unwrap();
    assert!(quickest < Duration::from_millis(100), "the quickest of three stops took {quickest:?}");
}

#[test]
fn what_prism_starts_takes_its_own_cpu_time_past_its_end_and_any_other_process_the_others() {
    let dir = fixture("contain-accounts");
    let out = as_helper("accounts").env("PRISM_TEST_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}{}", String::from_utf8_lossy(&out.stderr));
    let ms = |word: &str| word.parse::<u128>().unwrap_or_else(|_| panic!("{text}"));
    // Nearly all of what a burner takes: The kernel charges a cgroup at each
    // tick and switch.
    let nearly = BURNED.as_millis() * 9 / 10;
    assert_eq!(said(&text, "LIVE "), ["true"], "a child's time is PRISM's own while it runs, read from its cgroup: {text}");
    assert_eq!((said(&text, "ENDED "), said(&text, "GONE ")), (vec!["0".to_string()], vec!["true".to_string()]), "{text}");
    let child = ms(&said(&text, "CHILD ")[0]);
    assert!(child >= nearly, "and stays PRISM's own once its cgroup is gone: {text}");
    assert!(child < BURNED.as_millis() * 17 / 10, "counted once, not as ended and as running both: {text}");
    let outside = said(&text, "OUTSIDE ");
    assert_eq!(outside[0], "true", "{text}");
    assert!(ms(&outside[1]) < BURNED.as_millis() / 2, "a process PRISM started through no child is none of its own: {text}");
    assert!(ms(&outside[2]) >= nearly, "it is the others': {text}");
    let share: Vec<f64> = said(&text, "SHARE ").iter().map(|w| w.parse().unwrap()).collect();
    assert!((share[0] - share[1]).abs() < 1e-6 && share[0] > 0.0, "the others' share is their time over the wall's, in percent: {text}");
    // The threads beside PRISM are bounded as the others' CPU time is.
    assert_eq!(said(&text, "BESIDE "), ["false", "false", "true"], "neither PRISM's own thread nor a running child's, and init's: {text}");
    assert_eq!(said(&text, "APART "), ["true"], "a process started through no child of PRISM's runs beside it: {text}");
    // The processes outside PRISM are named as the others' CPU time is
    // bounded: None of PRISM's own, each by what it took between two reads.
    assert_eq!(said(&text, "NAMED "), ["false", "false"], "neither a running child of PRISM's nor PRISM itself is one of them: {text}");
    let spinner = said(&text, "SPINNER ");
    assert_eq!(spinner[..3], ["true", "true", "sh"], "a process PRISM started through no child is, under the kernel's name for it: {text}");
    let (whole, since) = (ms(&spinner[3]), ms(&spinner[4]));
    assert!(since >= BURNED.as_millis() / 6 && whole >= since + BURNED.as_millis() / 6, "one that began between two reads took all it has, and less since a later read: {text}");
    let pct: f64 = spinner[5].parse().unwrap();
    assert!(pct > 0.0 && pct <= 105.0, "its share is its time over the wall's, in percent of one CPU: {text}");
    assert_eq!(spinner[6], "true", "the one that took the most comes first: {text}");
}

#[test]
fn a_detached_child_runs_on_outside_every_cgroup_of_prisms() {
    let dir = fixture("contain-detached");
    let out = as_helper("detached").env("PRISM_TEST_DIR", &dir).env("XDG_RUNTIME_DIR", &dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let (inside, detached) = (said(&text, "INSIDE "), said(&text, "DETACHED "));
    let pid: u32 = detached[0].parse().unwrap();
    let _ends = Ends::with(pid);
    assert!(inside[0].rsplit('/').next().unwrap().starts_with("prism-"), "it started in a cgroup of its own: {text}");
    assert_eq!(detached[1], cgroup_of(std::process::id()), "and was moved out to the cgroup PRISM runs in");
    assert!(!cgroup_dir(&inside[0]).exists(), "its cgroup is removed");
    assert!(runs(pid), "it runs on past PRISM");
    assert_eq!(cgroup_of(pid), detached[1]);
    signal(pid, "KILL");
    assert!(gone(pid));
}
