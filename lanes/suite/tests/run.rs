mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{fixture, parsed, runs};
use prism_core::boxlock::{BoxLock, Hold};
use prism_core::child::Ended;
use prism_core::user::User;
use prism_suite::file::{self, Project};
use prism_suite::run::{End, Given, Ran, Stand, Verdict, run_step, typed, verdict};

/// The project at `root` whose one step runs `script` in sh, with `more`
/// words of the step's.
fn sh(root: &Path, script: &str, more: &str) -> Project {
    let text = format!("project = \"x\"\n[[step]]\nname = \"a\"\nrun = [\"sh\", \"-c\", {}]\n{more}\n", toml(script));
    let read = file::suite_of(&text, root, Path::new("/home/u"));
    assert_eq!(read.faults, Vec::<String>::new());
    read.project
}

/// `s` as a TOML string.
fn toml(s: &str) -> String {
    format!("'''{s}'''")
}

/// The project's one step run and judged, and what it printed.
fn ran(project: &Project, own: &[(&'static str, PathBuf)], stand: Option<Stand>) -> (Ran, (Verdict, String), String) {
    let step = &project.steps[0];
    let log = fixture("log").join("a.log");
    let ran = run_step(project, step, &User::invoking().unwrap(), &log, &Given { own, stand, ..Given::default() });
    let judged = verdict(step, &ran);
    (ran, judged, fs::read_to_string(&log).unwrap_or_default())
}

#[test]
fn a_steps_exit_code_is_its_whole_answer() {
    let dir = fixture("codes");
    let said = |script: &str| ran(&sh(&dir, script, "limit = \"1m\"\nwarn = [3]\nskip = [77]"), &[], None).1;
    assert_eq!(said("echo 12 failed; exit 0"), (Verdict::Pass, String::new()), "no line of what it prints is read");
    assert_eq!(said("exit 3"), (Verdict::Warn, "exited 3".into()));
    assert_eq!(said("exit 77"), (Verdict::Skip, "exited 77, its own word that it did not run".into()));
    assert_eq!(said("echo all passed; exit 1"), (Verdict::Fail, "exited 1".into()));
    assert_eq!(said("exit 78"), (Verdict::Fail, "exited 78".into()));
    assert_eq!(said("kill -USR1 $$"), (Verdict::Error, "ended by signal 10".into()));
}

#[test]
fn a_step_past_its_limit_is_ended_with_all_it_started() {
    let dir = fixture("limit");
    // The sleep it leaves stands in a session of its own.
    let project = sh(&dir, "setsid sh -c 'echo $$ > left; exec sleep 600' & echo begun; sleep 600", "limit = \"1s\"");
    let start = Instant::now();
    let (ran, said, printed) = ran(&project, &[], None);
    assert!(matches!(ran.end, End::TimedOut(Ended { signal: Some(15), .. })), "{ran:?}");
    assert_eq!(said, (Verdict::Error, "past its limit of 1s".into()));
    assert!(ran.took >= Duration::from_secs(1) && start.elapsed() < Duration::from_secs(20), "{ran:?}");
    assert!(printed.ends_with("begun\n"), "{printed}");
    let left: u32 = fs::read_to_string(dir.join("left")).unwrap().trim().parse().unwrap();
    assert!(!runs(left), "what it left still runs");
}

#[test]
fn a_step_that_does_not_start_never_answered() {
    let dir = fixture("unstarted");
    let read = parsed("x", "project = \"x\"\n[[step]]\nname = \"a\"\nrun = [\"prism-no-such-program\"]\nlimit = \"1m\"");
    let project = Project { root: dir, ..read.project };
    let (ran, (verdict, note), _) = ran(&project, &[], None);
    assert!(matches!(ran.end, End::Unanswered(_)), "{ran:?}");
    assert_eq!(verdict, Verdict::Error);
    assert!(note.starts_with("did not start: No such file or directory"), "{note}");
}

#[test]
fn a_step_starts_in_its_projects_folder_with_the_files_environment_over_prisms() {
    let dir = fixture("a folder");
    let mut project = sh(&dir, "pwd; echo \"$ONE|$TWO|$TMPDIR|$(readlink /proc/self/fd/0)\"; echo to stderr >&2", "limit = \"1m\"\nenv = { TWO = \"the step's\" }");
    project.env = vec![("ONE".into(), "the file's".into()), ("TWO".into(), "the file's".into())];
    let (_, said, printed) = ran(&project, &[("TMPDIR", "/tmp/of-its-own".into())], None);
    assert_eq!(said.0, Verdict::Pass, "{printed}");
    let at = dir.display();
    let first = format!("$ cd '{at}' && {}\n\n", typed(&project, &project.steps[0]));
    assert_eq!(printed, format!("{first}{at}\nthe file's|the step's|/tmp/of-its-own|/dev/null\nto stderr\n"));
}

#[test]
fn a_command_is_said_as_a_shell_reads_it_back() {
    let read = parsed(
        "x",
        "project = \"x\"\nenv = { A = \"1\", B = \"two words\" }\n[[step]]\nname = \"a\"\nrun = [\"python3\", \"tests/run.py\", \"-k\", \"it's\", \"\", \"--jobs=4\"]\nlimit = \"1s\"\nenv = { A = \"2\" }",
    );
    assert_eq!(typed(&read.project, &read.project.steps[0]), "B='two words' A=2 python3 tests/run.py -k 'it'\\''s' '' --jobs=4");
}

/// A step handed a program to start through is that program's own command:
/// Here a link to env(1), under whose name its process begins, which a trace
/// knows its tree by.
#[test]
fn a_step_starts_through_the_program_it_is_handed() {
    let dir = fixture("through");
    let link = dir.join("ps1x0");
    std::os::unix::fs::symlink("/usr/bin/env", &link).unwrap();
    let project = sh(&dir, "echo \"$0|$(ps -o ppid= -p $$ | tr -d ' ')\"", "limit = \"1m\"");
    let log = dir.join("a.log");
    let ran = run_step(&project, &project.steps[0], &User::invoking().unwrap(), &log, &Given { through: Some(&link), ..Given::default() });
    assert_eq!(verdict(&project.steps[0], &ran), (Verdict::Pass, String::new()));
    let printed = fs::read_to_string(&log).unwrap();
    assert!(printed.starts_with(&format!("$ cd {} && sh -c ", dir.display())), "the command is said as the file has it: {printed}");
    assert_eq!(printed.lines().last(), Some(format!("sh|{}", std::process::id()).as_str()), "and it is this process's child, env(1) having become it");
}

/// A lock of the test's own, taken as a run takes the box.
fn own_lock(name: &str) -> (PathBuf, BoxLock) {
    let path = fixture(name).join("box.lock");
    match BoxLock::take(&path, None).unwrap() {
        Hold::Own(lock) => (path, lock),
        Hold::Under(by) => panic!("held by {by:?}"),
        Hold::Never(name) => panic!("after {name}"),
    }
}

#[test]
fn a_step_that_waits_on_the_box_its_run_holds_is_stopped_with_the_word_that_leaves_it() {
    let (path, lock) = own_lock("waits");
    let dir = fixture("waits-in");
    let project = sh(&dir, &format!("flock '{}' true", path.display()), "limit = \"1m\"\nbox = \"hold\"");
    let start = Instant::now();
    let (ran, (verdict, note), _) = ran(&project, &[], Some(Stand::Holds(&lock)));
    assert_eq!(verdict, Verdict::Error, "{ran:?}");
    assert!(note.starts_with("stopped, since flock (pid "), "{note}");
    assert!(note.ends_with("waits on the box this run holds for the step and would with no end: box = \"wait\" leaves the box to the step"), "{note}");
    assert!(start.elapsed() < Duration::from_secs(20), "it is not left to its limit: {:?}", start.elapsed());
}

#[test]
fn a_step_that_leaves_the_box_alone_runs_under_the_hold_to_its_end() {
    let (_, lock) = own_lock("under");
    let dir = fixture("under-in");
    let (_, said, _) = ran(&sh(&dir, "sleep 0.2", "limit = \"1m\"\nbox = \"hold\""), &[], Some(Stand::Holds(&lock)));
    assert_eq!(said, (Verdict::Pass, String::new()));
}

/// What a step stands in the line for the box is no part of its limit, and
/// what it does once it has the box is: Here behind a run that lets go after
/// longer than the step may take.
#[test]
fn a_step_that_takes_the_box_itself_is_timed_from_when_it_has_it() {
    let (path, lock) = own_lock("queued");
    let step = |name: &str, command: &str| sh(&fixture(name), &format!("flock '{}' {command}", path.display()), "limit = \"2s\"\nbox = \"wait\"");
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(4500));
        drop(lock);
    });
    let (first, said, _) = ran(&step("queued-first", "true"), &[], Some(Stand::Leaves(&path)));
    assert_eq!(said, (Verdict::Pass, String::new()), "{first:?}");
    assert!(first.waited >= Duration::from_secs(3) && first.took < Duration::from_secs(2), "{first:?}");
    letting_go.join().unwrap();
    // The box free, the step has it at once, and its limit runs.
    let (second, said, _) = ran(&step("queued-second", "sleep 60"), &[], Some(Stand::Leaves(&path)));
    assert_eq!(said, (Verdict::Error, "past its limit of 2s".into()), "{second:?}");
    assert!(second.waited < Duration::from_secs(1) && second.took >= Duration::from_secs(2), "{second:?}");
}
