#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use common::{fixture, gone, runs, signal, wait_for};
use prism_work::{Staged, WORKLOADS};

/// How often a test asks what nothing tells it of.
const STEP: Duration = Duration::from_millis(5);

/// The workloads every test that runs one shares. A child another test thread
/// forks while a binary is being written holds the write open until its exec,
/// and running the binary then fails with ETXTBSY, so they are staged once and
/// nothing runs before that is done.
fn staged() -> &'static Staged {
    static STAGED: OnceLock<Staged> = OnceLock::new();
    STAGED.get_or_init(|| Staged::stage(&fixture("run")).expect("staged"))
}

#[test]
fn every_workload_is_staged_executable_with_its_bytes() {
    let dir = fixture("stage");
    let staged = Staged::stage(&dir).expect("staged");
    for (name, bytes) in WORKLOADS {
        let path = staged.path(name).expect("a known workload");
        assert_eq!(fs::read(&path).expect("staged file"), bytes);
        assert_eq!(fs::metadata(&path).expect("metadata").mode() & 0o7777, 0o755);
    }
    assert!(staged.path("nonesuch").is_none());
    assert_eq!(staged.all(), ["probe", "work", "game", "load"].map(|name| dir.join(format!("prism-{name}"))));
}

#[test]
fn a_current_file_is_left_and_a_changed_one_rewritten() {
    let dir = fixture("restage");
    let staged = Staged::stage(&dir).expect("staged");
    let probe = staged.path("probe").expect("probe");
    let work = staged.path("work").expect("work");
    let probe_inode = fs::metadata(&probe).expect("probe").ino();
    fs::write(&work, b"not the workload").expect("overwrite");
    Staged::stage(&dir).expect("staged again");
    assert_eq!(fs::metadata(&probe).expect("probe").ino(), probe_inode);
    assert_eq!(fs::read(&work).expect("work"), WORKLOADS[1].1);
}

#[test]
fn a_directory_others_can_write_is_refused() {
    let dir = fixture("open-dir");
    fs::create_dir_all(&dir).expect("dir");
    fs::set_permissions(&dir, Permissions::from_mode(0o777)).expect("chmod");
    let err = Staged::stage(&dir).expect_err("refused");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
}

/// A folder on the way to the stage that lies where anyone may make one,
/// and that others can write, is theirs to put another stage under: PRISM
/// stages nothing below it and makes nothing there.
#[test]
fn a_stage_under_a_folder_others_can_write_is_refused_and_nothing_is_made() {
    let open = fixture("open-above").join("open");
    fs::create_dir(&open).expect("dir");
    fs::set_permissions(&open, Permissions::from_mode(0o1777)).expect("chmod");
    let above = open.join("prism-run");
    fs::create_dir(&above).expect("dir");
    fs::set_permissions(&above, Permissions::from_mode(0o777)).expect("chmod");
    let err = Staged::stage(&above.join("bin")).expect_err("refused");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(
        err.to_string(),
        format!(
            "{} can be written by its group or by others: PRISM takes a folder in {}, where anyone may make one, only as a real folder of root's or your own that no one else can write to",
            above.display(),
            open.display()
        )
    );
    assert!(!above.join("bin").exists());
}

#[test]
fn the_staged_binaries_run() {
    let staged = staged();
    let out = Command::new(staged.path("work").expect("work"))
        .args(["burn", "--seconds", "0.05", "--count"])
        .output()
        .expect("work ran");
    assert!(out.status.success());
    let units: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("a count");
    assert!(units > 0);
    let usage = Command::new(staged.path("probe").expect("probe")).output().expect("probe ran");
    assert_eq!(usage.status.code(), Some(2));
}

fn timed(work: &Path, args: &[&str]) -> (Output, Duration) {
    let start = Instant::now();
    let out = Command::new(work).args(args).output().expect("work ran");
    (out, start.elapsed())
}

fn units(out: &Output) -> u64 {
    String::from_utf8_lossy(&out.stdout).trim().parse().expect("a count")
}

#[test]
fn a_startup_spends_its_cpu_time_ahead_of_the_clock_and_outside_the_count() {
    let work = staged().path("work").expect("work");
    let (started, wall) = timed(&work, &["burn", "--startup", "0.2", "--seconds", "0.05", "--count"]);
    assert!(started.status.success());
    assert!(wall >= Duration::from_millis(250), "{wall:?}");
    let (whole, _) = timed(&work, &["burn", "--seconds", "0.25", "--count"]);
    assert!(units(&started) * 2 < units(&whole), "{} units counted after the startup, {} in a whole quarter second", units(&started), units(&whole));
    let (frames, wall) = timed(&work, &["frames", "--startup", "0.1", "--fps", "100", "--seconds", "0.05", "--units", "0"]);
    assert!(frames.status.success());
    assert!(wall >= Duration::from_millis(150), "{wall:?}");
}

#[test]
fn the_game_writes_its_summary_and_one_sample_a_line() {
    let game = staged().path("game").expect("game");
    let dir = fixture("game");
    fs::create_dir_all(&dir).expect("dir");
    let calibrated = Command::new(&game).arg("--calibrate").output().expect("game ran");
    assert!(calibrated.status.success());
    let ipu: f64 = String::from_utf8_lossy(&calibrated.stdout)
        .trim()
        .strip_prefix("ipu=")
        .expect("ipu=")
        .parse()
        .expect("a number");
    assert!(ipu > 0.0);
    let (frames, wakes, audio) = (dir.join("frames"), dir.join("wakes"), dir.join("audio"));
    let out = Command::new(&game)
        .args(["--ipu", &format!("{ipu:.3}"), "--warmup", "0.1", "--duration", "0.3", "--workers", "2", "--jobs", "4"])
        .arg("--out")
        .arg(&frames)
        .arg("--wake-out")
        .arg(&wakes)
        .arg("--audio-out")
        .arg(&audio)
        .output()
        .expect("game ran");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let summary = String::from_utf8_lossy(&out.stdout);
    let value = |key: &str| {
        summary
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .unwrap_or_else(|| panic!("no {key}= in {summary}"))
    };
    assert!(value("measured_s").parse::<f64>().expect("measured_s") > 0.0);
    value("stutters").parse::<u64>().expect("stutters");
    assert!(matches!(value("audio_rt"), "0" | "1"));
    let samples = |path: &Path| -> usize {
        let text = fs::read_to_string(path).expect("samples");
        let values: Vec<u64> = text.lines().map(|l| l.parse().expect("one integer a line")).collect();
        values.len()
    };
    assert_eq!(samples(&frames), value("frames").parse::<usize>().expect("frames"));
    assert!(samples(&frames) > 0 && samples(&wakes) > 0 && samples(&audio) > 0);
}

#[test]
fn the_game_refuses_a_run_it_cannot_make() {
    let game = staged().path("game").expect("game");
    for args in [
        &["--duration", "1"][..],
        &["--ipu", "10", "--wake-mode", "fanfare"][..],
        &["--ipu", "10", "--workers", "0"][..],
        &["--ipu", "10", "--cap-spin-us", "2000"][..],
    ] {
        let (out, _) = timed(&game, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn the_game_prints_no_summary_where_a_series_did_not_reach_its_file() {
    let game = staged().path("game").expect("game");
    let dir = fixture("game-unwritten");
    fs::create_dir_all(&dir).expect("dir");
    let (frames, wakes) = (dir.join("frames"), dir.join("no-folder").join("wakes"));
    let out = Command::new(&game)
        .args(["--ipu", "10", "--warmup", "0", "--duration", "0.1", "--workers", "2", "--jobs", "4"])
        .arg("--out")
        .arg(&frames)
        .arg("--wake-out")
        .arg(&wakes)
        .output()
        .expect("game ran");
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("could not write output"));
    assert!(out.stdout.is_empty(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(fs::read_to_string(&frames).expect("the series that has a folder").lines().count() > 0);
}

#[test]
fn the_game_s_own_limiter_holds_its_cap() {
    let game = staged().path("game").expect("game");
    // An ipu this low makes a frame's work a few microseconds, so the cap
    // alone sets the rate. The limiter paces from the game's start and makes
    // up the time a stall cost it, so a stall in a warm-up would put its
    // frames in the measured window: With none, the window is the limiter's
    // own span and the cap bounds its count.
    let args = ["--ipu", "10", "--warmup", "0", "--duration", "0.5", "--workers", "2", "--jobs", "4", "--cap-hz", "100", "--cap-spin-us", "2000"];
    let (out, _) = timed(&game, &args);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let summary = String::from_utf8_lossy(&out.stdout);
    let value = |key: &str| -> f64 {
        let v = summary.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        v.unwrap_or_else(|| panic!("no {key}= in {summary}")).parse().expect("a number")
    };
    assert_eq!(value("cap_spin_us"), 2000.0);
    let (frames, seconds) = (value("frames"), value("measured_s"));
    assert!(frames <= seconds * 100.0 + 4.0, "{frames} frames in {seconds}s, past a 100 Hz cap and the frames in flight");
    assert!(frames >= seconds * 50.0, "{frames} frames in {seconds}s: the limiter held the frames back");
}

#[test]
fn a_late_burn_prints_how_far_past_its_deadline_it_first_saw_the_clock() {
    let work = staged().path("work").expect("work");
    let (out, wall) = timed(&work, &["burn", "--seconds", "0.05", "--late"]);
    assert!(out.status.success());
    let late: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("one count of microseconds");
    assert!(late as f64 / 1e6 + 0.05 <= wall.as_secs_f64(), "{late}us past a deadline 50ms into a {wall:?} run");
    let run = Command::new(&work).args(["burn", "--seconds", "30", "--late"]).stdout(Stdio::piped()).spawn().expect("work ran");
    thread::sleep(Duration::from_millis(100));
    signal(run.id(), "INT");
    let stopped = run.wait_with_output().expect("reaped");
    assert!(stopped.status.success() && stopped.stdout.is_empty(), "a signal ahead of the deadline leaves no lateness: {stopped:?}");
    for args in [&["burn", "--seconds", "1", "--count", "--late"][..], &["frames", "--fps", "10", "--seconds", "1", "--units", "0", "--late"][..]] {
        let (out, _) = timed(&work, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn the_byte_copier_runs_pinned_to_its_cpu_and_prints_nothing() {
    let work = staged().path("work").expect("work");
    let (out, _) = timed(&work, &["bytes", "--cpu", "0", "--count", "2000"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.is_empty());
    let mut run = Command::new(&work).args(["bytes", "--cpu", "0", "--count", "10000000"]).spawn().expect("work ran");
    let task = format!("/proc/{}", run.id());
    wait_for(Duration::from_secs(5), STEP, || allowed(&task).as_deref() == Some("0"));
    let pinned = allowed(&task);
    run.kill().expect("killed");
    run.wait().expect("reaped");
    assert_eq!(pinned.as_deref(), Some("0"), "it runs on its CPU alone");
    for args in [
        &["bytes", "--count", "10"][..],
        &["bytes", "--cpu", "0"][..],
        &["bytes", "--cpu", "-1", "--count", "1"][..],
        &["bytes", "--cpu", "0", "--count", "0"][..],
        &["bytes", "--startup", "0.1", "--cpu", "0", "--count", "1"][..],
        &["burn", "--cpu", "0", "--seconds", "1"][..],
    ] {
        let (out, _) = timed(&work, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

/// The name a running process goes by and its children's, from /proc.
fn names(pid: u32) -> (String, Vec<String>) {
    let comm = |pid: &str| fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim().to_string());
    let kids = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    (comm(&pid.to_string()).unwrap_or_default(), kids.split_whitespace().filter_map(|k| comm(k).ok()).collect())
}

#[test]
fn each_primitive_s_pair_and_the_fan_out_go_by_names_of_their_own() {
    let work = staged().path("work").expect("work");
    for (args, name) in [
        (&["ipc", "--primitive", "pipe"][..], "prism-ipc-pipe"),
        (&["ipc", "--primitive", "socket"][..], "prism-ipc-sock"),
        (&["ipc", "--primitive", "eventfd"][..], "prism-ipc-evfd"),
        (&["ipc", "--primitive", "sem"][..], "prism-ipc-sem"),
        (&["fanout", "--children", "2"][..], "prism-ipc-fan"),
    ] {
        let mut run = Command::new(&work).args(args).args(["--rounds", "1000000"]).stdout(Stdio::null()).spawn().expect("work ran");
        let (mut parent, mut kids) = (String::new(), Vec::new());
        wait_for(Duration::from_secs(5), STEP, || {
            (parent, kids) = names(run.id());
            parent == name && !kids.is_empty()
        });
        run.kill().expect("killed");
        run.wait().expect("reaped");
        assert_eq!(parent, name, "{args:?}");
        assert!(!kids.is_empty() && kids.iter().all(|k| k == name), "{args:?}: every child goes by its parent's name: {kids:?}");
    }
}

#[test]
fn the_messaging_storm_times_its_run_in_threads_and_in_processes() {
    let work = staged().path("work").expect("work");
    for threads in [true, false] {
        let mode: &[&str] = if threads { &["--threads"] } else { &[] };
        let args = [&["messaging", "--groups", "2", "--loops", "50"][..], mode].concat();
        let (out, wall) = timed(&work, &args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        let us: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().expect("one count of microseconds");
        assert!(us > 0 && u128::from(us) <= wall.as_micros(), "{args:?}: {us}us inside a {wall:?} run");
    }
}

#[test]
fn the_storm_raises_its_own_file_limit_and_refuses_past_the_hard_one() {
    let work = staged().path("work").expect("work");
    // 24 groups of threads hold 976 files in one table, past either limit set.
    let under = |limit: &str| {
        let script = format!("ulimit {limit} 256 && exec \"$0\" messaging --groups 24 --loops 10 --threads");
        Command::new("sh").arg("-c").arg(script).arg(&work).output().expect("sh ran")
    };
    let raised = under("-S -n");
    assert!(raised.status.success(), "{}", String::from_utf8_lossy(&raised.stderr));
    let refused = under("-n");
    assert_eq!(refused.status.code(), Some(1));
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("976 files at once, past the hard limit of 256"), "{said}");
    assert!(refused.stdout.is_empty());
}

#[test]
fn the_storm_refuses_a_run_it_cannot_make() {
    let work = staged().path("work").expect("work");
    for args in [
        &["messaging", "--loops", "10"][..],
        &["messaging", "--groups", "1"][..],
        &["messaging", "--groups", "0", "--loops", "1"][..],
        &["messaging", "--groups", "103", "--loops", "1"][..],
        &["messaging", "--groups", "1", "--loops", "0"][..],
        &["messaging", "--startup", "0.1", "--groups", "1", "--loops", "1"][..],
    ] {
        let (out, _) = timed(&work, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn a_startup_is_refused_where_no_mode_takes_it() {
    let work = staged().path("work").expect("work");
    for args in [
        &["ipc", "--startup", "0.1", "--primitive", "pipe", "--rounds", "1"][..],
        &["burn", "--startup", "0", "--seconds", "1"][..],
    ] {
        let (out, _) = timed(&work, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
}

/// The CPUs a task may run on, from its /proc directory.
fn allowed(task: &str) -> Option<String> {
    let text = fs::read_to_string(format!("{task}/status")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("Cpus_allowed_list:")).map(|v| v.trim().to_string())
}

fn comm(task: &str) -> String {
    fs::read_to_string(format!("{task}/comm")).map(|c| c.trim().to_string()).unwrap_or_default()
}

#[test]
fn the_cold_load_runs_pinned_under_its_own_name_and_prints_nothing() {
    let load = staged().path("load").expect("load");
    let args = ["cold", "--core", "0", "--dwell-ms", "1", "--sizes", "1000,2000", "--mem-sizes", "4096,65536", "--seconds", "1"];
    let (out, wall) = timed(&load, &args);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.is_empty());
    assert!(wall >= Duration::from_secs(1), "{wall:?}");
    let long = ["cold", "--core", "0", "--dwell-ms", "60000", "--sizes", "1000", "--mem-sizes", "4096", "--seconds", "30"];
    let run = Command::new(&load).args(long).stdout(Stdio::piped()).spawn().expect("load ran");
    let task = format!("/proc/{}", run.id());
    let pinned = wait_for(Duration::from_secs(5), STEP, || comm(&task) == "prism-cold" && allowed(&task).as_deref() == Some("0"));
    let seen = (comm(&task), allowed(&task));
    let asked = Instant::now();
    signal(run.id(), "INT");
    let stopped = run.wait_with_output().expect("reaped");
    assert!(pinned, "it runs on its CPU alone as prism-cold: {seen:?}");
    assert!(stopped.status.success() && stopped.stdout.is_empty(), "{stopped:?}");
    assert!(asked.elapsed() < Duration::from_secs(2), "a signal ends its dwell: {:?}", asked.elapsed());
}

#[test]
fn the_starved_task_s_hog_and_waker_run_where_it_puts_them_and_end_with_it() {
    let load = staged().path("load").expect("load");
    // Eight phases of a second each: The hog comes on its CPU two seconds in,
    // the waker on the other four seconds in.
    let run = Command::new(&load).args(["starve", "--core", "1", "--seconds", "8"]).stdout(Stdio::piped()).spawn().expect("load ran");
    let pid = run.id();
    let main = format!("/proc/{pid}/task/{pid}");
    let children = || -> Vec<u32> {
        let kids = fs::read_to_string(format!("{main}/children")).unwrap_or_default();
        kids.split_whitespace().filter_map(|k| k.parse().ok()).collect()
    };
    let mut hog = None;
    let hogged = wait_for(Duration::from_secs(5), STEP, || {
        hog = children().first().copied();
        hog.is_some_and(|h| comm(&format!("/proc/{h}")) == "prism-hog" && allowed(&format!("/proc/{h}")).as_deref() == Some("1"))
    });
    let waker = || -> Option<String> {
        let tasks = fs::read_dir(format!("/proc/{pid}/task")).ok()?;
        tasks.filter_map(Result::ok).map(|t| t.path().to_string_lossy().into_owned()).find(|t| *t != main)
    };
    let woken = wait_for(Duration::from_secs(5), STEP, || {
        waker().is_some_and(|w| comm(&w) == "prism-starve" && allowed(&w).as_deref() == Some("0"))
    });
    let (main_comm, main_cpus) = (comm(&main), allowed(&main));
    signal(pid, "INT");
    let stopped = run.wait_with_output().expect("reaped");
    assert!(hogged, "a hog named prism-hog on CPU 1: {hog:?}");
    assert!(woken, "a waker named prism-starve on CPU 0");
    assert_eq!((main_comm.as_str(), main_cpus.as_deref()), ("prism-starve", Some("1")));
    assert!(hog.is_some_and(|pid| !runs(pid)), "the hog ends with its phase");
    assert!(stopped.status.success() && stopped.stdout.is_empty(), "{stopped:?}");
}

#[test]
fn a_hog_dies_with_the_task_it_starves() {
    let load = staged().path("load").expect("load");
    let mut run = Command::new(&load).args(["starve", "--core", "1", "--seconds", "8"]).spawn().expect("load ran");
    let kids = format!("/proc/{0}/task/{0}/children", run.id());
    let mut hog = None;
    let hogged = wait_for(Duration::from_secs(5), STEP, || {
        hog = fs::read_to_string(&kids).unwrap_or_default().split_whitespace().find_map(|k| k.parse::<u32>().ok());
        hog.is_some()
    });
    run.kill().expect("killed");
    run.wait().expect("reaped");
    assert!(hogged, "a hog came up");
    assert!(hog.is_some_and(gone), "the hog outlived its task");
}

/// A task's scheduling policy from its /proc stat, the 41st field: 0
/// SCHED_OTHER, 1 SCHED_FIFO.
fn policy(task: &str) -> Option<u32> {
    let stat = fs::read_to_string(format!("{task}/stat")).ok()?;
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(41 - 3)?.parse().ok()
}

/// `load storm` with these words, on the CPUs given.
fn storm_on(cpus: &str, words: &[&str]) -> Command {
    let mut run = Command::new("taskset");
    run.args(["-c", cpus]).arg(staged().path("load").expect("load")).arg("storm").args(words);
    run
}

#[test]
fn the_storm_load_wakes_one_thread_a_cpu_beside_its_busy_ones_and_ends_on_a_signal() {
    let run = storm_on("0,1", &["--seconds", "30", "--busy-per-cpu", "2"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("load ran");
    let pid = run.id();
    let tasks = || -> Vec<String> {
        let Ok(dir) = fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
        dir.filter_map(Result::ok).map(|t| t.path().to_string_lossy().into_owned()).collect()
    };
    let named = |all: &[String], name: &str| -> Vec<String> { all.iter().filter(|t| comm(t) == name).cloned().collect() };
    // The process and four busy threads go by prism-storm, a waking thread on
    // each of the two CPUs by prism-wake.
    let up = wait_for(Duration::from_secs(5), STEP, || {
        let all = tasks();
        named(&all, "prism-storm").len() == 5 && named(&all, "prism-wake").len() == 2
    });
    let all = tasks();
    let wakers: Vec<(Option<String>, Option<u32>)> = named(&all, "prism-wake").iter().map(|t| (allowed(t), policy(t))).collect();
    let asked = Instant::now();
    signal(pid, "INT");
    let stopped = run.wait_with_output().expect("reaped");
    let said = String::from_utf8_lossy(&stopped.stderr);
    assert!(up, "five tasks named prism-storm and two prism-wake: {:?}", all.iter().map(|t| comm(t)).collect::<Vec<_>>());
    let mut cpus: Vec<Option<String>> = wakers.iter().map(|(c, _)| c.clone()).collect();
    cpus.sort();
    assert_eq!(cpus, [Some("0".to_string()), Some("1".to_string())], "a waking thread pinned to each CPU");
    // SCHED_FIFO where the run has the right to it, SCHED_OTHER and a word on
    // stderr where it does not.
    let fifo = !said.contains("no right to SCHED_FIFO, so its waking threads run SCHED_OTHER");
    assert!(wakers.iter().all(|(_, p)| *p == Some(u32::from(fifo))), "{wakers:?}: {said}");
    assert!(stopped.status.success() && stopped.stdout.is_empty(), "{stopped:?}");
    assert!(asked.elapsed() < Duration::from_secs(2), "a signal ends it: {:?}", asked.elapsed());
    let t0 = Instant::now();
    let ran = storm_on("0", &["--seconds", "1", "--busy-per-cpu", "1"]).output().expect("load ran");
    assert!(ran.status.success() && ran.stdout.is_empty(), "{ran:?}");
    assert!((Duration::from_secs(1)..Duration::from_secs(3)).contains(&t0.elapsed()), "its seconds: {:?}", t0.elapsed());
}

/// How often a task has given its CPU up to wait, from its /proc directory.
fn waits(task: &str) -> Option<u64> {
    let text = fs::read_to_string(format!("{task}/status")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("voluntary_ctxt_switches:")).and_then(|v| v.trim().parse().ok())
}

/// What a load printed, each line the number it is.
fn printed(out: &Output) -> Vec<f64> {
    String::from_utf8_lossy(&out.stdout).lines().map(|l| l.parse().unwrap_or_else(|_| panic!("a number a line, not {l:?}"))).collect()
}

#[test]
fn the_carry_load_walks_pinned_nowhere_and_prints_each_pass_from_its_deadline() {
    let load = staged().path("load").expect("load");
    // A second of gaps that come to a millisecond each on average, none
    // under half of one: A thousand passes fill it, and a spread that ran
    // short would fit more.
    let (out, wall) = timed(&load, &["carry", "--mem", "16384", "--gap-us", "1000", "--seconds", "1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(wall >= Duration::from_secs(1), "{wall:?}");
    let passes = printed(&out);
    assert!((1..=1100).contains(&passes.len()), "{} passes", passes.len());
    assert!(passes.iter().all(|us| *us >= 0.0), "a walk ends after its deadline: {passes:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.lines().all(|l| l.split_once('.').is_some_and(|(_, ns)| ns.len() == 3)), "microseconds to the nanosecond: {text}");
    let run = Command::new(&load).args(["carry", "--mem", "4194304", "--gap-us", "2000", "--seconds", "30"]).stdout(Stdio::piped()).spawn().expect("load ran");
    let task = format!("/proc/{}", run.id());
    let named = wait_for(Duration::from_secs(5), STEP, || comm(&task) == "prism-carry");
    let (cpus, mine) = (allowed(&task), allowed("/proc/self"));
    let before = waits(&task);
    thread::sleep(Duration::from_millis(200));
    let after = waits(&task);
    let asked = Instant::now();
    signal(run.id(), "INT");
    let stopped = run.wait_with_output().expect("reaped");
    assert!(named, "it goes by prism-carry: {:?}", comm(&task));
    assert_eq!(cpus, mine, "it may run wherever this test may");
    assert!(after > before, "it sleeps between its passes: {before:?}, then {after:?}");
    assert!(stopped.status.success() && !printed(&stopped).is_empty(), "a signal ends it with the passes it has: {stopped:?}");
    assert!(asked.elapsed() < Duration::from_secs(2), "a signal ends its sleep: {:?}", asked.elapsed());
}

/// The CPUs a list of the kernel's names: 0-2,6 is 0, 1, 2 and 6.
fn cpus_of(list: &str) -> Vec<u32> {
    let span = |part: &str| {
        let (lo, hi) = part.split_once('-').unwrap_or((part, part));
        lo.parse::<u32>().expect("a CPU")..=hi.parse::<u32>().expect("a CPU")
    };
    list.split(',').filter(|part| !part.is_empty()).flat_map(span).collect()
}

/// The CPUs that share `cpu`'s cache of `level`, its data cache where the
/// level has two, as the kernel lists them: None where it names it none.
fn shares(cpu: u32, level: u32) -> Option<Vec<u32>> {
    for index in 0.. {
        let read = |name: &str| fs::read_to_string(format!("/sys/devices/system/cpu/cpu{cpu}/cache/index{index}/{name}")).ok().map(|text| text.trim().to_string());
        if read("level")?.parse() == Ok(level) && read("type").as_deref() != Some("Instruction") {
            return Some(cpus_of(&read("shared_cpu_list")?));
        }
    }
    None
}

/// How far CPU `b` lies from CPU `a` in caches, by the names load's hop
/// takes: None for a pair it has no name for.
fn distance(a: u32, b: u32) -> Option<&'static str> {
    let shared = |level| shares(a, level).is_some_and(|with| with.contains(&b));
    match (shared(1), shared(2), shared(3)) {
        (true, _, _) => Some("sibling"),
        (false, true, _) => None,
        (false, false, true) => Some("l3"),
        (false, false, false) => shares(a, 3).map(|_| "far"),
    }
}

#[test]
fn the_hop_load_times_a_walk_at_the_distance_asked_or_says_the_box_has_none() {
    let load = staged().path("load").expect("load");
    let lacks = |to: &str, out: &Output| {
        let said = String::from_utf8_lossy(&out.stderr);
        said.starts_with("load hop: no two CPUs it may run on ") && said.ends_with(&format!(", so --to {to} reads nothing here\n"))
    };
    for to in ["sibling", "l3", "far"] {
        // With one CPU to run on nothing lies at any distance from it: No
        // reading, a reason, and no failure.
        let alone = Command::new("taskset").args(["-c", "0"]).arg(&load).args(["hop", "--to", to, "--mem", "16384", "--rounds", "5"]).output().expect("load ran");
        assert!(alone.status.success() && alone.stdout.is_empty() && lacks(to, &alone), "{to}: {alone:?}");
        let (out, _) = timed(&load, &["hop", "--to", to, "--mem", "16384", "--rounds", "20"]);
        assert!(out.status.success(), "{to}: {out:?}");
        if out.stdout.is_empty() {
            assert!(lacks(to, &out), "{to}: {out:?}");
            continue;
        }
        assert!(printed(&out).len() == 20 && out.stderr.is_empty(), "{to}: a line a round: {out:?}");
        // A run long enough to watch pins itself to two CPUs in turn, and
        // they lie as far apart as it was asked.
        let run = Command::new(&load).args(["hop", "--to", to, "--mem", "4194304", "--rounds", "1000000"]).stdout(Stdio::piped()).spawn().expect("load ran");
        let task = format!("/proc/{}", run.id());
        let mut seen: Vec<u32> = Vec::new();
        let both = wait_for(Duration::from_secs(10), Duration::from_micros(200), || {
            if comm(&task) == "prism-hop"
                && let Some(cpu) = allowed(&task).and_then(|list| list.parse::<u32>().ok())
                && !seen.contains(&cpu)
            {
                seen.push(cpu);
            }
            seen.len() == 2
        });
        let asked = Instant::now();
        signal(run.id(), "INT");
        let stopped = run.wait_with_output().expect("reaped");
        assert!(both, "{to}: it runs on one CPU, then on another: {seen:?}");
        assert_eq!(distance(seen[0], seen[1]), Some(to), "cpu{} and cpu{}", seen[0], seen[1]);
        assert!(stopped.status.success() && !printed(&stopped).is_empty(), "{to}: a signal ends it with the rounds it has: {stopped:?}");
        assert!(asked.elapsed() < Duration::from_secs(2), "{to}: a signal ends it: {:?}", asked.elapsed());
    }
}

#[test]
fn the_pulse_load_is_busy_and_asleep_by_the_clock_on_its_cpu_and_prints_what_it_got_done() {
    let load = staged().path("load").expect("load");
    // Busy for a millisecond and asleep for one on average, it sleeps some
    // five hundred times a second and never more than once in a millisecond
    // and a half; told to sleep for none, it never gives its CPU up.
    for (off, sleeps) in [("1000", true), ("0", false)] {
        let run = Command::new(&load).args(["pulse", "--core", "0", "--on-us", "1000", "--off-us", off, "--seconds", "30"]).stdout(Stdio::piped()).spawn().expect("load ran");
        let task = format!("/proc/{}", run.id());
        let pinned = wait_for(Duration::from_secs(5), STEP, || comm(&task) == "prism-pulse" && allowed(&task).as_deref() == Some("0"));
        // The move to its CPU is behind it before its waits are counted.
        thread::sleep(Duration::from_millis(50));
        let (since, before) = (Instant::now(), waits(&task).expect("its waits"));
        thread::sleep(Duration::from_millis(300));
        let (after, over) = (waits(&task).expect("its waits"), since.elapsed().as_secs_f64());
        let asked = Instant::now();
        signal(run.id(), "INT");
        let stopped = run.wait_with_output().expect("reaped");
        assert!(pinned, "off {off}: it runs on its CPU alone as prism-pulse");
        let rate = (after - before) as f64 / over;
        match sleeps {
            true => assert!((50.0..800.0).contains(&rate), "off {off}: {rate:.0} sleeps a second"),
            false => assert_eq!(after, before, "off {off}: it never sleeps"),
        }
        assert!(stopped.status.success() && units(&stopped) > 0, "off {off}: a signal ends it with the turns it got done: {stopped:?}");
        assert!(asked.elapsed() < Duration::from_secs(2), "off {off}: a signal ends it: {:?}", asked.elapsed());
    }
    let (out, wall) = timed(&load, &["pulse", "--core", "0", "--on-us", "200", "--off-us", "200", "--seconds", "1"]);
    assert!(out.status.success() && units(&out) > 0, "{out:?}");
    assert!((Duration::from_secs(1)..Duration::from_secs(3)).contains(&wall), "its seconds: {wall:?}");
}

#[test]
fn the_load_refuses_a_run_it_cannot_make() {
    let load = staged().path("load").expect("load");
    for args in [
        &[][..],
        &["warm", "--core", "0", "--seconds", "1"][..],
        &["cold", "--core", "0", "--seconds", "1"][..],
        &["cold", "--core", "0", "--dwell-ms", "1", "--sizes", "0", "--mem-sizes", "4096", "--seconds", "1"][..],
        &["cold", "--core", "0", "--dwell-ms", "1", "--sizes", "1000,", "--mem-sizes", "4096", "--seconds", "1"][..],
        &["starve", "--core", "0"][..],
        &["starve", "--core", "-1", "--seconds", "1"][..],
        &["starve", "--core", "0", "--seconds", "1", "--dwell-ms", "5"][..],
        &["starve", "--core", "0", "--seconds"][..],
        &["storm"][..],
        &["storm", "--seconds", "1", "--core", "0"][..],
        &["storm", "--seconds", "1", "--busy-per-cpu", "0"][..],
        &["storm", "--seconds", "1", "--busy-per-cpu", "65"][..],
        &["storm", "--seconds", "1", "--sleep-us", "0"][..],
        &["storm", "--seconds", "1", "--spin-us", "-1"][..],
        &["carry", "--mem", "16384", "--gap-us", "1000"][..],
        &["carry", "--gap-us", "1000", "--seconds", "1"][..],
        &["carry", "--mem", "16384", "--seconds", "1"][..],
        // Two lines of 64 bytes make the least cycle a walk can take.
        &["carry", "--mem", "127", "--gap-us", "1000", "--seconds", "1"][..],
        &["carry", "--mem", "16384", "--gap-us", "0", "--seconds", "1"][..],
        &["carry", "--mem", "16384", "--gap-us", "1000", "--seconds", "1", "--core", "0"][..],
        // More passes than a run holds the timings of.
        &["carry", "--mem", "16384", "--gap-us", "1", "--seconds", "86400"][..],
        &["hop", "--to", "near", "--mem", "16384", "--rounds", "1"][..],
        &["hop", "--mem", "16384", "--rounds", "1"][..],
        &["hop", "--to", "l3", "--rounds", "1"][..],
        &["hop", "--to", "l3", "--mem", "16384"][..],
        &["hop", "--to", "l3", "--mem", "16384", "--rounds", "0"][..],
        &["hop", "--to", "l3", "--mem", "16384", "--rounds", "1", "--seconds", "1"][..],
        &["pulse", "--on-us", "50", "--off-us", "50", "--seconds", "1"][..],
        &["pulse", "--core", "0", "--off-us", "50", "--seconds", "1"][..],
        &["pulse", "--core", "0", "--on-us", "50", "--seconds", "1"][..],
        &["pulse", "--core", "0", "--on-us", "0", "--off-us", "50", "--seconds", "1"][..],
        &["pulse", "--core", "0", "--on-us", "50", "--off-us", "-1", "--seconds", "1"][..],
        &["pulse", "--core", "0", "--on-us", "50", "--off-us", "50"][..],
    ] {
        let (out, _) = timed(&load, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
    }
    for form in ["starve", "pulse"] {
        let rest: &[&str] = if form == "pulse" { &["--on-us", "50", "--off-us", "50"] } else { &[] };
        let (out, _) = timed(&load, &[&[form, "--core", "1000", "--seconds", "1"][..], rest].concat());
        assert_eq!(out.status.code(), Some(1), "{form}: a CPU the box does not have");
    }
}

/// A number's word holds a digit: An empty one is no 0, whichever workload
/// reads it. The stress worker given CPU 0 would spin for good, so each is
/// given two seconds and ended past them.
#[test]
fn an_empty_number_is_refused_by_every_workload() {
    let staged = staged();
    for (workload, args) in [
        ("probe", &["stress-worker", "--cpu", ""][..]),
        ("work", &["bytes", "--cpu", "", "--count", "1"][..]),
        ("load", &["pulse", "--core", "", "--on-us", "50", "--off-us", "50", "--seconds", "1"][..]),
    ] {
        let mut child = Command::new(staged.path(workload).expect(workload)).args(args).stderr(Stdio::null()).spawn().expect("the workload runs");
        if !wait_for(Duration::from_secs(2), STEP, || child.try_wait().expect("its status").is_some()) {
            child.kill().expect("it is ended");
        }
        assert_eq!(child.wait().expect("its status").code(), Some(2), "{workload} {args:?}");
    }
}
