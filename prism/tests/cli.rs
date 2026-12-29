//! The binary as a user runs it. Only what needs no root runs here: help,
//! usage errors and the read-only state. Every case returns before PRISM
//! would ask sudo for root, and PRISM's PATH holds no sudo, so one that
//! reaches for root by mistake fails closed. The one sudo a case puts there
//! is a stand-in that runs nothing.

#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{as_a_user, fixture, git, program, signal, wait_for};
use prism_core::user::User;

/// A directory PRISM's PATH is, with no sudo in it: In the build's own, the
/// user's alone.
fn path_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}"));
    fs::create_dir_all(&dir).expect("PATH directory");
    dir
}

/// Whether `path` is a run log in the box's own folder of them.
fn is_run_log(path: &str) -> bool {
    path.starts_with("/tmp/prism/prism-") && path.ends_with(".log")
}

/// Remove the run log a PRISM named on its LOG line: A case's run is no run
/// of the box's, and the box's folder of logs keeps none of a suite's.
fn drop_log(out: &Output) {
    for said in [&out.stdout, &out.stderr] {
        for path in text(said).lines().filter_map(|line| line.split_once("LOG: ")).map(|(_, path)| path) {
            if is_run_log(path) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// The run log the PRISM `pid` has open, for a case that ends its PRISM
/// before the PRISM names it.
fn open_log(pid: u32) -> Option<PathBuf> {
    let open = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    open.flatten().filter_map(|fd| fs::read_link(fd.path()).ok()).find(|path| path.to_str().is_some_and(is_run_log))
}

fn prism_on<S: AsRef<OsStr>>(path: &Path, args: &[S]) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(args)
        .env("PATH", path)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .output()
        .expect("prism runs");
    drop_log(&out);
    out
}

fn prism(args: &[&str]) -> Output {
    prism_on(&path_dir("empty"), args)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What puts the first folder it is given over the second, in a mount
/// namespace nothing else sees, and starts the rest of its words as the
/// user again under the PATH it is given: What the box's root holds reads
/// there as another account's.
const UNDER: &str = r#"mount --bind "$1" "$2" || exit 99
u=$3; g=$4; p=$5; shift 5
exec unshare -U --map-user="$u" --map-group="$g" env PATH="$p" "$@""#;

/// PRISM where `over` stands in the place of its folder of runs, its
/// runtime folder `runtime`'s.
fn prism_over_runs(over: &Path, runtime: &Path, args: &[&str]) -> Output {
    let me = User::invoking().expect("the invoking user");
    Command::new("unshare")
        .args(["-Urm", "sh", "-c", UNDER, "sh"])
        .args([over, Path::new("/tmp/prism")])
        .args([me.uid.to_string(), me.gid.to_string()])
        .arg(path_dir("empty"))
        .arg(env!("CARGO_BIN_EXE_prism"))
        .args(args)
        .env("XDG_RUNTIME_DIR", runtime)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .output()
        .expect("unshare, of util-linux")
}

/// The arm the kernel names now, read as PRISM reads it.
fn kernel_arm() -> String {
    fs::read_to_string("/sys/kernel/sched_ext/root/ops")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "eevdf".into())
}

/// PRISM under setarch's --uname-2.6, by which the kernel names itself
/// 2.6.N to it: PRISM as it runs on a kernel below its floor.
fn prism_on_an_old_kernel(args: &[&str]) -> Output {
    let setarch = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("setarch"))
        .find(|p| p.is_file())
        .expect("setarch, of util-linux, is on PATH");
    Command::new(setarch)
        .arg("--uname-2.6")
        .arg(env!("CARGO_BIN_EXE_prism"))
        .args(args)
        .env("PATH", path_dir("empty"))
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .output()
        .expect("setarch runs prism")
}

#[test]
fn a_kernel_below_the_floor_is_refused_before_anything_runs() {
    let out = prism_on_an_old_kernel(&["state"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("PRISM supports Linux 6.9 and later, and this kernel is 2.6."), "{}", text(&out.stdout));

    let out = prism_on_an_old_kernel(&["arm", "true"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(!text(&out.stdout).contains("COMMAND"), "the command never runs: {}", text(&out.stdout));

    let out = prism_on_an_old_kernel(&["--help"]);
    assert_eq!(out.status.code(), Some(0), "help asks nothing of the kernel");
    assert!(text(&out.stdout).starts_with("usage: prism COMMAND"));
}

#[test]
fn help_prints_the_usage_and_exits_0() {
    for flag in ["-h", "--help"] {
        let out = prism(&[flag]);
        assert_eq!(out.status.code(), Some(0));
        assert!(text(&out.stdout).starts_with("usage: prism COMMAND"), "{}", text(&out.stdout));
    }
    let out = prism(&["--version"]);
    assert_eq!((out.status.code(), text(&out.stdout)), (Some(0), format!("{}\n", env!("CARGO_PKG_VERSION"))));
}

#[test]
fn a_usage_error_names_itself_and_exits_2() {
    let cases: [(&[&str], &str); 34] = [
        (&[], "no command given"),
        (&["arm", "--version"], "unknown option --version"),
        (&["arm", "--trace", "--cores", "4", "true"], "--trace records one draw of the box as it stands, and --cores sets a bench's field or matrix"),
        (&["arm", "--attach", "x", "--duration", "5", "--only", "eevdf"], "--attach records one draw of the box as it stands, and --only sets a bench's field or matrix"),
        (&["arm", "--trace", "--cmd", "true", "true"], "--trace records one draw of the box as it stands, and --cmd sets a bench's field or matrix"),
        (&["arm", "--attach", "a/b", "--duration", "5"], "--attach a/b: one process name as ps prints it, or a part of one, with no path, comma or blank"),
        (&["arm", "--attach", "a b", "--duration", "5"], "--attach a b: one process name as ps prints it, or a part of one, with no path, comma or blank"),
        (&["arm", "--trace"], "arm takes the command to run: prism arm [OPTIONS] CMD..."),
        (&["arm", "--attach", "x"], "--attach takes --duration, the seconds to record for"),
        (&["arm", "--attach", "x", "--duration", "5", "true"], "--attach records a program already running, and takes no command beside it"),
        (
            &["arm", "--trace", "--scheduler", "scx_x", "true"],
            "--trace records under the scheduler the box runs now, and --scheduler loads one: prism bench workload --cmd records a command under each arm of a field",
        ),
        (&["arm", "--attach", "x", "--duration", "5", "--scratch"], "--attach records its command as a bench records a draw, the box held, and takes no --no-lock or --scratch"),
        (&["bench", "--trace", "scale"], "--trace goes with arm, not bench: A bench records its own draws"),
        (&["load", "--no-lock", "scx_x"], "--no-lock goes with arm, not load"),
        (&["state", "--scratch"], "--scratch goes with arm, not state"),
        (&["arm", "--no-lock", "--scheduler", "scx_x", "true"], "--no-lock goes with an arm that names no scheduler: One that names a scheduler holds the box"),
        (&["bogus"], "unknown command bogus"),
        (&["state", "--nope"], "unknown option --nope"),
        (&["state", "extra"], "unexpected argument extra"),
        (&["state", "--settle", "soon"], "--settle soon: seconds"),
        (&["load"], "load takes the scheduler's command: prism load [OPTIONS] CMD..."),
        (&["load", "--mode", "bpf"], "load takes the scheduler's command"),
        (&["arm", "--json"], "arm takes the command to run: prism arm [OPTIONS] CMD..."),
        (&["arm", "--mode"], "--mode takes a value"),
        (&["arm", "--scheduler", "'unclosed", "true"], "--scheduler: no closing quotation"),
        (&["arm", "--", "true"], "-- is not PRISM's: the program's name ends PRISM's options, as in prism arm make -j8"),
        (&["arm", "--background"], "--background takes a value"),
        (&["arm", "--background", " ", "true"], "--background is empty"),
        (&["arm", "--background", "'unclosed", "true"], "--background: no closing quotation"),
        (&["arm", "--background", "x {cpu}", "true"], "--background: '{cpu}' names {cpu}, and a load's words may name {cpus}, the width, alone"),
        (&["arm", "--background", "nonesuch_q -x", "true"], "--background runs nonesuch_q, no workload of PRISM's (probe, work, game, load) and no program on PATH"),
        (&["arm", "--trace", "--background", "nonesuch_q", "true"], "--background runs nonesuch_q, no workload of PRISM's (probe, work, game, load) and no program on PATH"),
        (&["arm", "--no-lock", "--background", "load storm --seconds 1", "true"], "--background loads the box, so it goes with an arm that holds it, and --no-lock leaves the lock to the command"),
        (&["bench", "scale", "--background", "load storm --seconds 1"], "--background goes with arm, not bench: A bench file names its cell's own"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism: {says}")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn an_option_a_command_does_not_read_is_refused_with_what_takes_it() {
    let loads = "records under the scheduler the box runs now";
    let records = "goes with an arm that records, under --trace or --attach, and this one names neither";
    let cases: [(&[&str], String); 40] = [
        // A bench names its field itself, and runs the default one for a
        // --scheduler it never read.
        (&["bench", "sys", "--scheduler", "eevdf", "--duration", "10"], "--scheduler goes with arm, not bench: A bench's field is --only, --schedulers or --arm".into()),
        (&["bench", "sys", "--duration", "10", "--mode", "bpf"], "--mode goes with load and arm, not bench: A bench's arm takes its mode from --arm MODE=COMMAND".into()),
        (&["load", "--scheduler", "scx_x", "scx_x"], "--scheduler goes with arm, not load: load takes the scheduler as its CMD".into()),
        (&["state", "--scheduler", "scx_x"], "--scheduler goes with arm, not state".into()),
        (&["unload", "--mode", "bpf"], "--mode goes with load and arm, not unload".into()),
        (&["state", "--mode=bpf"], "--mode goes with load and arm, not state".into()),
        // An arm that records loads nothing for a mode to file or a settle to
        // wait on, and neither does one that names no scheduler.
        (&["arm", "--trace", "--mode", "bpf", "true"], format!("--trace {loads}, and --mode is for one PRISM loads")),
        (&["arm", "--attach", "x", "--duration", "5", "--settle", "1"], format!("--attach {loads}, and --settle is for one PRISM loads")),
        (&["arm", "--settle", "1", "true"], "--settle goes with an arm that names a scheduler: One that names none loads nothing to settle".into()),
        (&["unload", "--settle", "1"], "--settle goes with load, bench and an arm that names a scheduler, not unload".into()),
        // A bench's field and matrix are a bench's alone.
        (&["arm", "--cores", "4", "true"], "--cores goes with bench, not arm".into()),
        (&["arm", "--iterations", "3", "true"], "--iterations goes with bench, not arm".into()),
        (&["arm", "--scheduler", "eevdf", "--no-trace", "true"], "--no-trace goes with bench, not arm".into()),
        (&["load", "--only", "eevdf", "scx_x"], "--only goes with bench, not load".into()),
        (&["state", "--cmd", "true"], "--cmd goes with bench, not state".into()),
        (&["unload", "--arm", "a=/bin/true"], "--arm goes with bench, not unload".into()),
        // What shapes a recording goes with a run that records.
        (&["arm", "--duration", "5", "true"], format!("--duration {records}")),
        (&["arm", "--info", "version=1", "true"], format!("--info {records}")),
        (&["arm", "--scheduler", "eevdf", "--bpf-lines", "true"], format!("--bpf-lines {records}")),
        (&["arm", "--probes", "dsq", "true"], format!("--probes {records}")),
        (&["arm", "--trace", "--probes", "dsq,kicks", "true"], "--probes: no probe set kicks: storm, resched, dsq, placed".into()),
        (&["bench", "scale", "--probes="], "--probes: it names no probe set: storm, resched, dsq, placed".into()),
        // The fields of a scheduler's maps a run reads are a run's that
        // times or records, each named as the scheduler's source names it.
        (&["arm", "--maps", "knobs.slice_ns", "true"], format!("--maps {records}")),
        (&["arm", "--trace", "--maps", "knobs.slice-ns", "true"], "--maps: 'knobs.slice-ns': a map's field is MAP or MAP.FIELD, as the scheduler's source names them".into()),
        (&["bench", "scale", "--maps="], "--maps: it names no field of a map, as in MAP.FIELD".into()),
        (&["load", "--maps", "ring", "scx_x"], "--maps goes with bench and with arm under --trace or --attach, not load".into()),
        (&["load", "--duration", "5", "scx_x"], "--duration goes with bench and with arm under --trace or --attach, not load".into()),
        (&["queue", "--mode", "bpf"], "--mode goes with load and arm, not queue".into()),
        (&["queue", "--settle", "2"], "--settle goes with load, bench and an arm that names a scheduler, not queue".into()),
        (&["queue", "--duration", "5"], "--duration goes with bench and with arm under --trace or --attach, not queue".into()),
        (&["state", "--after", "a"], "--after goes with a run that waits for the box, not state".into()),
        (&["queue", "--later"], "--later goes with a run that waits for the box, not queue".into()),
        (&["unload", "--job", "a"], "--job goes with a run that waits for the box, not unload".into()),
        (&["arm", "--no-lock", "--job", "a", "true"], "--job is a word on this run's place in the line, and --no-lock leaves the box to the command".into()),
        (&["arm", "--job", "a:b", "true"], "--job a:b: a name of letters, digits, - _ and .".into()),
        (&["arm", "--after", ",", "true"], "--after names no job".into()),
        (&["bench", "media", "--after"], "--after takes a value".into()),
        // A plan is of a bench's run, and of no place in the line.
        (&["arm", "--plan", "true"], "--plan goes with bench, not arm".into()),
        (&["arm", "--trace", "--plan", "true"], "--plan goes with bench, not arm".into()),
        (&["bench", "scale", "--plan", "--later"], "--later is a word on a run's place in the line, and --plan runs nothing".into()),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism: {says}\n\nusage: prism COMMAND")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    // A command PRISM does not know is told so, whatever options it came with.
    let out = prism(&["bogus", "--mode", "bpf"]);
    assert!(text(&out.stderr).starts_with("prism: unknown command bogus"), "{}", text(&out.stderr));
}

#[test]
fn state_names_the_arm_the_kernel_runs() {
    let out = prism(&["state"]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().map(|l| l.get(20..).unwrap_or("")).collect();
    assert_eq!(lines[0], format!("prism state v{}", env!("CARGO_PKG_VERSION")));
    assert_eq!(lines[1], format!("ARM: {}", kernel_arm()));
    assert!(lines[2].starts_with("SCHED_EXT: "), "{stdout}");
    assert!(lines[3].starts_with("HELD BY PRISM: "), "{stdout}");
    assert!(lines[4] == "BOX: free" || lines[4].starts_with("BOX: held by "), "{stdout}");
}

/// Who holds the box is named with its pid, its command and its start, as
/// /proc has them of that process: The run these tests are part of, which
/// holds the box for them, or a flock(1) of this case's where nothing does.
#[test]
fn state_names_who_holds_the_box() {
    as_a_user();
    let lock = PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cache/prism/box.lock");
    fs::create_dir_all(lock.parent().unwrap()).expect("the lock's directory");
    let mut flock = Command::new("flock");
    flock.args(["-n", "--no-fork"]).arg(&lock).args(["sh", "-c", "echo HELD; exec sleep 60"]).stdout(Stdio::piped());
    let mut own = flock.spawn().expect("flock, of util-linux, is on PATH");
    let mut said = String::new();
    BufReader::new(own.stdout.take().expect("its stdout")).read_line(&mut said).expect("it holds the box or ends");
    let (out, doc) = (prism(&["state"]), prism(&["state", "--json"]));

    let (stdout, doc) = (text(&out.stdout), text(&doc.stdout));
    let line = stdout.lines().filter_map(|l| l.get(20..)?.strip_prefix("BOX: held by ")).next().unwrap_or_else(|| panic!("{stdout}"));
    let (name, rest) = line.split_once(" (pid ").expect("its name");
    let (pid, rest) = rest.split_once("), ").expect("its pid");
    // A run of this user's says since when it has the box, and any other
    // holder when it started.
    let (command, since) = rest.rsplit_once(", with the box since ").or_else(|| rest.rsplit_once(", started ")).expect("its command and a time");
    let proc = |file: &str| fs::read_to_string(Path::new("/proc").join(pid).join(file)).unwrap_or_else(|e| panic!("{line}: {e}"));
    let words = proc("cmdline").replace('\0', " ");
    assert_eq!(name, proc("comm").trim());
    assert!(words.split_whitespace().collect::<Vec<_>>().join(" ").starts_with(command.trim_end_matches("...")), "{line}: {words}");
    assert!(since.len() >= 8 && since.ends_with(|c: char| c.is_ascii_digit()), "{line}");
    let named = format!("\"box\":{{\"path\":\"{}\",\"pid\":{pid},\"name\":\"{name}\",\"command\":\"", lock.display());
    assert!(doc.contains(&named) && doc.contains(",\"loaded\":false},\"events\":{"), "{doc}");
    if said == "HELD\n" {
        assert_eq!((name, pid, command), ("sleep", own.id().to_string().as_str(), "sleep 60"), "a holder that is no PRISM");
        own.kill().expect("it ends");
    }
    own.wait().expect("it is waited for");
}

/// The line is shown with whoever has the box first, the same that state
/// names, and each run that waits in its order. What the box runs beside the
/// tests is its own, so what stands there is held to its form.
#[test]
fn queue_shows_who_has_the_box_and_then_the_line_in_its_order() {
    as_a_user();
    let lock = PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cache/prism/box.lock");
    fs::create_dir_all(lock.parent().unwrap()).expect("the lock's directory");
    let mut own = Command::new("flock");
    own.args(["-n", "--no-fork"]).arg(&lock).args(["sh", "-c", "echo HELD; exec sleep 60"]).stdout(Stdio::piped());
    let mut own = own.spawn().expect("flock, of util-linux, is on PATH");
    BufReader::new(own.stdout.take().expect("its stdout")).read_line(&mut String::new()).expect("it holds the box or ends");
    let (out, doc) = (prism(&["queue"]), prism(&["queue", "--json"]));
    let holder = text(&prism(&["state", "--json"]).stdout);
    let _ = own.kill();
    own.wait().expect("it is waited for");

    assert_eq!((out.status.code(), doc.status.code()), (Some(0), Some(0)));
    let (stdout, doc) = (text(&out.stdout), text(&doc.stdout));
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0].get(20..), Some(format!("prism queue v{}", env!("CARGO_PKG_VERSION")).as_str()), "{stdout}");
    assert_eq!(lines[1].split_whitespace().collect::<Vec<_>>(), ["NEXT", "JOB", "FOR", "GOES", "COMMAND"], "{stdout}");
    let nth: Vec<&str> = lines[2..].iter().map(|line| line.split_whitespace().next().unwrap_or("")).collect();
    let waiting = nth.iter().filter(|n| n.parse::<usize>().is_ok()).count();
    let want: Vec<String> = std::iter::once("box".to_string()).chain((1..=waiting).map(|n| n.to_string())).chain(std::iter::repeat_n("-".to_string(), nth.len() - 1 - waiting)).collect();
    assert_eq!(nth, want, "the box, the line in its order, then who knows no line: {stdout}");

    let by = |doc: &str| doc.split_once("\"box\":{").and_then(|(_, rest)| rest.split_once(",\"started\"")).map(|(by, _)| by.to_string());
    assert!(by(&doc).is_some() && by(&doc) == by(&holder), "{doc}\n{holder}");
    assert!(doc.contains(",\"line\":[") && doc.contains("],\"outside\":[") && doc.trim_end().ends_with("]}"), "{doc}");
    assert_eq!(text(&prism(&["queue", "--json"]).stdout).lines().count(), 1);
}

#[test]
fn state_json_is_one_document_on_stdout_alone() {
    let out = prism(&["state", "--json"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let doc = stdout.trim();
    assert!(doc.starts_with(&format!("{{\"arm\":\"{}\",\"ops\":", kernel_arm())), "{doc}");
    for key in ["\"state\":", "\"held\":", "\"box\":", "\"events\":{"] {
        assert!(doc.contains(key), "{key} in {doc}");
    }
    assert!(doc.ends_with("}}"), "{doc}");
}

#[test]
fn unload_with_nothing_held_says_so_and_exits_0() {
    if Path::new("/run/prism/loaded").exists() {
        // Beside a live load an unload reaches for root, which has no way
        // in here.
        let out = prism(&["unload"]);
        assert_eq!(out.status.code(), Some(2));
        assert!(text(&out.stdout).contains("sudo did not run"), "{}", text(&out.stdout));
        return;
    }
    let out = prism(&["unload"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains("UNLOADED: nothing; PRISM holds no scheduler"));
    let out = prism(&["unload", "--json"]);
    assert_eq!(text(&out.stdout).trim(), "{\"unloaded\":null}");
}

#[test]
fn a_bench_that_cannot_run_says_why_before_it_asks_for_root() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli-bench");
    fs::create_dir_all(&dir).expect("fixture directory");
    let bad = dir.join("bad.toml");
    fs::write(&bad, "name = \"Bad\"\ntitle = \"T\"\ncell = []\n").expect("bad bench");
    let bad = bad.to_string_lossy().into_owned();
    let probed = dir.join("probed.toml");
    let bench = "name = \"t\"\ntitle = \"T\"\n[[cell]]\nname = \"c\"\ntitle = \"C\"\n[cell.trace]\npattern = \"x\"\nprobes = [\"kicks\"]\n[[cell.phase]]\nname = \"p\"\nseconds = 1\n";
    fs::write(&probed, bench).expect("probed bench");
    let probed = probed.to_string_lossy().into_owned();
    let under = dir.join("under.toml");
    fs::write(&under, "name = \"u\"\ntitle = \"U\"\n[arm]\nunder = [\"nonesuch_under_q\", \"{cpus}\"]\nhold = 1\n").expect("under bench");
    let under = under.to_string_lossy().into_owned();
    // A process that runs through the whole test: This one, by a part of
    // its name in the other case.
    let running = fs::read_to_string("/proc/self/comm").expect("this test's name").trim().to_uppercase();
    let running = running[1..].to_string();
    let cases: Vec<(Vec<&str>, String)> = vec![
        (vec!["bench", &under, "--arm", "a=/bin/true"], "u's loads run under nonesuch_under_q, and no nonesuch_under_q is on PATH: install it".into()),
        (
            vec!["bench"],
            "bench takes a bench: scale, media, fork_thread, pcpu, coldwake, contention, scx, sys, workload, power, profile, migration or a bench file's path".into(),
        ),
        (
            vec!["bench", "nonesuch"],
            "no bench nonesuch: scale, media, fork_thread, pcpu, coldwake, contention, scx, sys, workload, power, profile, migration or a bench file's path".into(),
        ),
        (
            vec!["bench", "profile", "--cells", "nope"],
            "--cells: profile has no cell nope (thread_g24, proc_g24, ipc, burst, sojourn_pressure, cold_wake, storm)".into(),
        ),
        (
            vec!["bench", "profile", "--no-trace"],
            "every cell of the run runs as its recorded draw alone, which --no-trace takes away".into(),
        ),
        (vec!["bench", "sys"], "every cell of the run runs only with --duration, and none is given".into()),
        (vec!["bench", "sys", "--cells", "probed"], "every cell of the run runs only with --duration, and none is given".into()),
        (vec!["bench", "sys", "--duration", "0"], "--duration 0: seconds above 0 and at most 86400, as in 60".into()),
        (vec!["bench", "scale", "--cells", "compile"], "every cell of the run runs only with --cmd, and none is given".into()),
        (vec!["bench", "workload"], "every cell of the run runs only with --cmd, and none is given".into()),
        (vec!["bench", "workload", "--cmd", "nonesuch_cmd_q --flag"], "--cmd runs nonesuch_cmd_q, and ".into()),
        (vec!["bench", "workload", "--cmd", "CARGO_TARGET_DIR=/x /nonexistent/prog"], "--cmd runs /nonexistent/prog, and ".into()),
        (vec!["bench", "workload", "--cmd", "A=1 B=2"], "--cmd names no program to run".into()),
        (vec!["bench", "scale", "--cells", "compile", "--cmd", "nonesuch_cmd_q"], "--cmd runs nonesuch_cmd_q, and ".into()),
        (vec!["bench", "scx", "--cells", "ci"], "--cells: scx runs no cell, its loads held alone".into()),
        (vec!["bench", "scx", "--only", "eevdf"], "scx grades each load of a scheduler, and the field holds none: EEVDF loads nothing".into()),
        (
            vec!["bench", "scx", "--rounds", "2", "--arm", "a=/bin/true", "--arm", "b=/bin/true"],
            "--rounds reads each round's timed iterations, and scx runs no cell".into(),
        ),
        (
            vec!["bench", "contention", "--cells", "nope"],
            "--cells: contention has no cell nope (regime_sweep, deficit_storm, sojourn_pressure, longrun_interactive, burst_recovery, mixed_storm)".into(),
        ),
        (
            vec!["bench", "contention"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (vec!["bench", "coldwake", "--cells", "nope"], "--cells: coldwake has no cell nope (cold, starve)".into()),
        (
            vec!["bench", "coldwake"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (
            vec!["bench", "coldwake", "--cells", "starve", "--no-trace"],
            "every cell of the run runs as its recorded draw alone, which --no-trace takes away".into(),
        ),
        (
            vec!["bench", "coldwake", "--rounds", "2", "--arm", "a=/bin/true", "--arm", "b=/bin/true"],
            "--rounds reads each round's timed iterations, and every cell of the run runs as its recorded draw alone".into(),
        ),
        (vec!["bench", "pcpu", "--cells", "nope"], "--cells: pcpu has no cell nope (burst, steal, sojourn, pcpu_starve)".into()),
        (
            vec!["bench", "pcpu"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (vec!["bench", "scale", "--bpf-lines", "--no-trace"], "--bpf-lines samples the recorded draws, which --no-trace takes away".into()),
        (vec!["bench", "scale", "--probes", "dsq", "--no-trace"], "--probes arms the recorded draws, which --no-trace takes away".into()),
        (
            vec!["bench", "media", "--cells", "nope"],
            "--cells: media has no cell nope (heavy, contended, paced, sleep_spin, each, spin, cascade, each_contended, spin_contended, cascade_contended)"
                .into(),
        ),
        (
            vec!["bench", "media"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (vec!["bench", "fork_thread", "--cells", "nope"], "--cells: fork_thread has no cell nope (thread_g24, proc_g24)".into()),
        (
            vec!["bench", "fork_thread"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (vec!["bench", "fork_thread", "--no-trace"], "the cells' counters need montauk, and no montauk is on PATH: install it".into()),
        (vec!["bench", "power"], "the cells' counters need montauk, and no montauk is on PATH: install it".into()),
        (
            vec!["bench", "migration", "--cells", "nope"],
            "--cells: migration has no cell nope (price, room_16k_50us, room_256k_50us, room_4m_50us, room_16k_2ms, room_256k_2ms, room_4m_2ms, full_16k, full_256k, full_4m, turn)"
                .into(),
        ),
        (
            vec!["bench", "migration"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (vec!["bench", "migration", "--no-trace"], "the cells' counters need montauk, and no montauk is on PATH: install it".into()),
        (vec!["bench", "power", "--cells", "schbench"], "--cells: power has no cell schbench (idle_floor, messaging, paced".into()),
        (vec!["arm", "--trace", "nonesuch_cmd_q", "--flag"], "arm runs nonesuch_cmd_q, and ".into()),
        (vec!["arm", "--trace", "--no-trace", "true"], "every cell of the run runs as its recorded draw alone, which --no-trace takes away".into()),
        (vec!["arm", "--trace", "true"], "the recorded draws need montauk, and no montauk is on PATH: install it".into()),
        (vec!["arm", "--attach", "nonesuch_name_q", "--duration", "5"], "--attach nonesuch_name_q: no process runs under a name that holds it".into()),
        (vec!["arm", "--attach", &running, "--duration", "5"], "the recorded draws need montauk, and no montauk is on PATH: install it".into()),
        (vec!["bench", "/nonexistent/x.toml"], "/nonexistent/x.toml: No such file".into()),
        (vec!["bench", &bad], format!("{bad}: name 'Bad'")),
        (vec!["bench", "scale", "extra"], "unexpected argument extra".into()),
        (vec!["bench", "scale", "--", "true"], "-- is not PRISM's".into()),
        (vec!["bench", "scale", "--cells", "nope"], "--cells: scale has no cell nope (latency, compile,".into()),
        (vec!["bench", "scale", "--cells", ","], "--cells names no cell".into()),
        (vec!["bench", "scale", "--iterations", "0"], "--iterations 0: a count from 1 to 1000".into()),
        (vec!["bench", "scale", "--rounds", "0"], "--rounds 0: a count from 1 to 1000".into()),
        (
            vec!["bench", "scale", "--rounds", "2", "--iterations", "2", "--arm", "a=/bin/true", "--arm", "b=/bin/true"],
            "--rounds and --iterations cannot be used together: A round is one iteration of every arm".into(),
        ),
        (vec!["bench", "scale", "--rounds", "2", "--arm", "a=/bin/true"], "--rounds takes a field of two or more --arm flags and nothing else".into()),
        (
            vec!["bench", "scale", "--rounds", "2", "--only", "eevdf", "--arm", "a=/bin/true"],
            "--rounds takes a field of two or more --arm flags and nothing else".into(),
        ),
        (
            vec!["bench", "scale", "--rounds", "3", "--arm", "a=/bin/true", "--arm", "b=/bin/true"],
            "--rounds 3: 2 arms take a multiple of 2 rounds, so each arm runs in each place as often".into(),
        ),
        (
            vec!["bench", "scale", "--rounds", "2", "--arm", "a=/bin/true", "--arm", "b=/bin/true"],
            "--rounds reads its rounds with montauk, and no montauk is on PATH: install it".into(),
        ),
        (vec!["bench", "scale", "--cores", "x"], "--cores x: comma-separated CPU counts".into()),
        (vec!["bench", "scale", "--only", "a", "--schedulers", "b"], "--only and --schedulers each name the field".into()),
        (vec!["bench", "scale", "--arm", "eevdf=/bin/true"], "--arm EEVDF: EEVDF is the kernel's own arm".into()),
        (vec!["bench", "scale", "--arm", "x=/nonexistent/sched"], "--arm x: /nonexistent/sched is not an executable".into()),
        (vec!["bench", "scale", "--arm", "a=/bin/true", "--arm", "a=/bin/true"], "--arm a: the mode is given twice".into()),
        (vec!["bench", "scale", "--only", "nonesuch_sched_q"], "the field holds no arm: none of nonesuch_sched_q is on PATH".into()),
        (vec!["bench", "scale", "--info", "version"], "--info version: write KEY=VALUE, as in version=1.2.0".into()),
        (vec!["bench", "scale", "--info", "iteration=3"], "--info iteration: PRISM writes that label itself".into()),
        (vec!["bench", "scale", "--info=version=1", "--info", "version=2"], "--info version: the label is given twice".into()),
        (
            vec!["bench", "scale", "--cells", "burst,latency"],
            "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into(),
        ),
        (vec!["bench", &probed], "t: no montauk probe set kicks (storm, resched, dsq, placed)".into()),
        // A plan is refused what its run is.
        (vec!["bench", "scale", "--cells", "nope", "--plan"], "--cells: scale has no cell nope (latency, compile,".into()),
        (vec!["bench", "scale", "--plan"], "the recorded draws need montauk, and no montauk is on PATH: install it, or run with --no-trace".into()),
        (
            vec!["bench", "scale", "--rounds", "3", "--arm", "a=/bin/true", "--arm", "b=/bin/true", "--plan"],
            "--rounds 3: 2 arms take a multiple of 2 rounds, so each arm runs in each place as often".into(),
        ),
    ];
    for (args, says) in &cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism: {says}")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A bench of one cell at 2 CPUs: A rest of 1s, 10s held, then work its
/// timeout bounds at 20s, with a recorded draw of it.
const PLANNED: &str = "name = \"t\"\ntitle = \"T\"\nsettle = 5\nwidths = [2]\n\
    [[cell]]\nname = \"timed\"\ntitle = \"TIMED\"\nrest = 1\n[cell.trace]\npattern = \"x\"\nprobes = [\"dsq\"]\n\
    [[cell.phase]]\nname = \"hold\"\nseconds = 10\nproc = [{ run = [\"sleep\", \"60\"], stop = true }]\n\
    [[cell.phase]]\nname = \"work\"\nproc = [{ run = [\"true\"], timeout = 20, series = \"s\" }]\n\
    [[cell.reading]]\nname = \"worst\"\nof = \"s\"\nstat = \"max\"\n";

#[test]
fn a_plan_says_the_run_a_command_line_would_make_and_runs_none_of_it() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli-plan");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("fixture directory");
    // PRISM's PATH holds a montauk that leaves a mark where it runs, and no
    // sudo: A plan that recorded anything or reached for root would show.
    let path = dir.join("bin");
    let ran = dir.join("ran");
    program(&path.join("montauk"), &format!("#!/bin/sh\n: > '{}'\n", ran.display()));
    let bench = dir.join("planned.toml");
    fs::write(&bench, PLANNED).expect("a bench");
    let bench = bench.to_string_lossy().into_owned();
    let args = ["bench", &bench, "--only", "eevdf", "--arm", "a=/bin/true", "--iterations", "3", "--probes", "storm", "--plan"];
    let out = prism_on(&path, &args);
    let (said, err) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{said}{err}");
    assert!(err.is_empty(), "a plan with nothing to warn of says nothing beside itself: {err}");
    let montauk = path.join("montauk");
    // The command is the run's own, the word that asked for its plan gone.
    let head = format!(
        "PRISM T: THE PLAN\nCOMMAND:     prism bench {bench} --only eevdf --arm a=/bin/true --iterations 3 --probes storm\n\
         ARMS:        eevdf, true (a)\nCORES:       2\nITERATIONS:  3\n\
         ORDER:       an arm loaded once a width, for every iteration of every cell\n\
         SETTLE:      5s after each load\nDRAWS:       timed ({})\n",
        montauk.display()
    );
    assert!(said.starts_with(&head), "{said}");
    // The cell's loads, its probes with the command line's beside its own,
    // and its readings; a phase that waits for its work is its two bounds.
    let cell = "CELL:        timed (TIMED)\nREST:        1s ahead of each run\nTRACE:       x\nPROBES:      dsq, storm\n\
                PHASE:       hold, 10s\n             sleep 60, stopped as the phase ends\n\
                PHASE:       work, as long as its work takes, 20s at most\n             true, 20s at most\n\
                READINGS:    worst\nONE RUN:     11s at least, 31s at most\nONE DRAW:    14s at least, 34s at most\n";
    assert!(said.contains(cell), "{said}");
    // EEVDF loads nothing to settle: Each arm draws once and runs three
    // times, and the loaded one settles 5s more.
    let runs = "RUNS\n\
                CORES  ARM       LOADS  PRIMED  DRAWS  TIMED      AT LEAST       AT MOST\n\
                \x20   2  eevdf         0       0      1      3           47s        2m 07s\n\
                \x20   2  true (a)      1       0      1      3           52s        2m 12s\n\
                \x20 ALL                1       0      2      6        1m 39s        4m 19s\n";
    assert!(said.contains(runs), "{said}");
    assert!(said.contains("\nNOT COUNTED: a scheduler's own start and stop,"), "{said}");
    // As one document the same run, its lengths in seconds.
    let out = prism_on(&path, &[&args[..], &["--json"]].concat());
    let doc = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{doc}{}", text(&out.stderr));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    assert_eq!(doc.lines().count(), 1, "{doc}");
    assert!(doc.starts_with("{\"bench\":\"t\",\"command\":\"prism bench "), "{doc}");
    let rows = "\"runs\":[{\"cores\":2,\"arm\":\"eevdf\",\"loads\":0,\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":47,\"most_s\":127},\
                {\"cores\":2,\"arm\":\"true (a)\",\"loads\":1,\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":52,\"most_s\":132}],\
                \"least_s\":99,\"most_s\":259,";
    assert!(doc.contains(rows), "{doc}");
    assert!(doc.contains("\"probes\":[\"dsq\",\"storm\"]"), "{doc}");
    assert!(doc.contains("\"name\":\"work\",\"not_run\":null,\"lasts\":{\"least_s\":0,\"most_s\":20}"), "{doc}");
    assert!(!said.contains("MAPS:") && doc.contains("\"counters\":[],\"maps\":[],"), "a run that names no map plans none:\n{said}\n{doc}");
    // The fields of the scheduler's maps a cell reads: Its own, then those
    // of the command line's it does not name.
    let mapped = dir.join("mapped.toml");
    fs::write(&mapped, PLANNED.replace("rest = 1\n", "rest = 1\nmaps = [\"knobs.slice_ns\"]\n")).expect("a bench");
    let mapped = mapped.to_string_lossy().into_owned();
    let asked = ["bench", &mapped, "--arm", "a=/bin/true", "--maps", "ring,knobs.slice_ns", "--plan"];
    let out = prism_on(&path, &asked);
    let read = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{read}{}", text(&out.stderr));
    assert!(read.contains("READINGS:    worst\nMAPS:        knobs.slice_ns, ring\nONE RUN:     11s at least, 31s at most\n"), "{read}");
    let out = prism_on(&path, &[&asked[..], &["--json"]].concat());
    assert!(text(&out.stdout).contains("\"counters\":[],\"maps\":[\"knobs.slice_ns\",\"ring\"],"), "{}", text(&out.stdout));
    // With no draws the run is its timed runs alone, and work no timeout
    // bounds leaves the whole run no most.
    let unbounded = dir.join("unbounded.toml");
    fs::write(&unbounded, PLANNED.replace("timeout = 20, ", "")).expect("a bench");
    let unbounded = unbounded.to_string_lossy().into_owned();
    let out = prism_on(&path, &["bench", &unbounded, "--arm", "a=/bin/true", "--no-trace", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("DRAWS:       none, --no-trace\n"), "{said}");
    assert!(!said.contains("TRACE:"), "{said}");
    assert!(said.contains("PHASE:       work, as long as its work takes\n             true, as long as it takes\n"), "{said}");
    assert!(said.contains("\x20   2  true (a)      1       0      0      1           16s      no bound\n"), "{said}");
    assert!(!ran.exists(), "a plan ran its montauk");
    let _ = fs::remove_dir_all(&dir);
}

/// A bench refuses an arm whose program another user could have changed
/// ahead of its run, and of its plan: A load of it would refuse it in the
/// middle of the run. The same arm is planned once it is closed to them.
#[test]
fn a_bench_refuses_an_arm_whose_program_others_could_have_changed() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cli-loose-arm");
    let _ = fs::remove_dir_all(&dir);
    let sched = dir.join("held/sched");
    program(&sched, "#!/bin/sh\n");
    let bench = dir.join("planned.toml");
    fs::write(&bench, PLANNED).expect("a bench");
    let (bench, arm) = (bench.to_string_lossy().into_owned(), format!("a={}", sched.display()));
    let args = ["bench", &bench, "--arm", &arm, "--no-trace", "--plan"];
    let out = prism(&args);
    assert_eq!(out.status.code(), Some(0), "{}{}", text(&out.stdout), text(&out.stderr));
    assert!(text(&out.stdout).contains("ARMS:        sched (a)\n"), "{}", text(&out.stdout));

    let held = dir.join("held");
    fs::set_permissions(&held, fs::Permissions::from_mode(0o777)).expect("chmod");
    for args in [&args[..], &args[..5]] {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out.stdout));
        assert_eq!(
            text(&out.stderr),
            format!(
                "prism: sched (a): {} can be written by its group or by others: PRISM loads a scheduler only from a file that no one but root or you could have changed\n",
                held.display()
            ),
            "{args:?}"
        );
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_command_that_needs_root_fails_closed_without_sudo() {
    as_a_user();
    let out = prism(&["load", "true"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("sudo did not run"), "{}", text(&out.stdout));
    // EEVDF as an arm loads nothing and still changes what the box runs.
    let out = prism(&["arm", "--scheduler", "eevdf", "true"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("sudo did not run"), "{}", text(&out.stdout));
    // A program the shell expands or reads past an operator first is its to
    // find: PRISM checks only what the shell runs as written. The end-user
    // profile offers montauk's install, as root, on a box without it.
    let needs_none: [&[&str]; 6] = [
        &["bench", "profile"],
        &["bench", "scale", "--no-trace"],
        &["bench", "scale", "--cells", "burst,deadline"],
        &["bench", "media", "--no-trace"],
        &["bench", "workload", "--no-trace", "--only", "eevdf", "--cmd", "$HOME/bin/x --y"],
        &["bench", "workload", "--no-trace", "--only", "eevdf", "--cmd", "(cd /tmp && true)"],
    ];
    for args in needs_none {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(text(&out.stdout).contains("sudo did not run"), "{args:?} needs no montauk: {}", text(&out.stdout));
    }
}

#[test]
fn a_run_handed_to_sudo_leaves_no_watcher_and_no_journal_under_it() {
    as_a_user();
    let dir = path_dir("handed");
    let link = dir.join("fake_cmd");
    let _ = fs::remove_file(&link);
    symlink("/usr/bin/true", &link).expect("a program on PATH");
    // sudo takes PRISM's place, so a child PRISM left is its child. The
    // stand-in is tail following the files it is handed: It runs nothing,
    // never ends on its own and waits for no child, where a shell would wait
    // for one it never started and hide it.
    program(&dir.join("sudo"), "#!/usr/bin/tail -fqc0\n");
    let runtime = dir.join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let mut run = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(["load", "fake_cmd"])
        .env("PATH", &dir)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("prism runs");
    // The process's name and the fields of its /proc stat line past the
    // name: Its state, then its parent.
    let stat = |pid: u32| -> Option<(String, Vec<String>)> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (head, rest) = stat.rsplit_once(')')?;
        Some((head.split_once('(')?.1.to_string(), rest.split_whitespace().map(String::from).collect()))
    };
    let is_sudo = || stat(run.id()).is_some_and(|(name, fields)| name == "sudo" && fields[0] != "Z");
    let t0 = Instant::now();
    while !is_sudo() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let became = is_sudo();
    let mine = run.id().to_string();
    let children: Vec<String> = fs::read_dir("/proc")
        .expect("/proc")
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(stat)
        .filter(|(_, fields)| fields.get(1) == Some(&mine))
        .map(|(name, fields)| format!("{name} ({})", fields[0]))
        .collect();
    let journals = fs::read_dir(runtime.join("prism/runs")).map_or(0, Iterator::count);
    run.kill().expect("the stand-in ends");
    run.wait().expect("the stand-in is waited for");
    assert!(became, "PRISM became sudo");
    assert!(children.is_empty(), "the watcher is waited for ahead of the hand-over: {children:?}");
    assert_eq!(journals, 0, "and its journal is removed");
    let _ = fs::remove_dir_all(&dir);
}

/// sudo starts PRISM with an environment of sudo's own, and the command of
/// the run still starts in its caller's: The PRISM that elevates leaves it,
/// and the one sudo starts takes it, whether sudo starts PRISM as its child
/// or in its own place.
#[test]
fn a_run_handed_to_sudo_starts_its_command_in_its_callers_environment() {
    as_a_user();
    let uid = std::os::unix::fs::MetadataExt::uid(&fs::metadata("/proc/self").unwrap());
    let left = PathBuf::from(format!("/run/user/{uid}/prism/env"));
    assert!(Path::new(&format!("/run/user/{uid}")).is_dir(), "the suite runs as a user with a runtime directory of its own, as a login gives one");
    let dir = path_dir("carried");
    let link = dir.join("fake_cmd");
    let _ = fs::remove_file(&link);
    symlink("/usr/bin/true", &link).expect("a program on PATH");
    let (home, runtime) = (dir.join("home"), dir.join("runtime"));
    fs::create_dir_all(&runtime).expect("a runtime directory");
    // The stand-in drops the environment it was started in, as sudo does,
    // and starts an arm that needs no root around a command that says what
    // it was started with. PRISM is its child, or takes its place. The
    // command's PATH is its caller's too, which here holds no shell. The
    // command also says what the directory an environment is left in holds:
    // Once the run's process is gone the next PRISM that elevates removes
    // what it left, and a case beside this one may be that PRISM, as it may
    // be the one that removes another's file from under this listing.
    let says = format!("echo \"SAYS $HOME|$OWN|$WAYLAND_DISPLAY|$PATH\"; /usr/bin/stat -c \"LEFT %a %n\" {}/*; true", left.display());
    let arm = format!(
        "/usr/bin/env -i PATH=/usr/bin:/bin XDG_RUNTIME_DIR='{}' '{}' arm --no-lock /bin/sh -c '{says}'",
        runtime.display(),
        env!("CARGO_BIN_EXE_prism")
    );
    for (how, script) in [("its child", format!("#!/bin/sh\n{arm}\nexit $?\n")), ("in its place", format!("#!/bin/sh\nexec {arm}\n"))] {
        program(&dir.join("sudo"), &script);
        // The run is asked again while its stand-in is still open to write
        // in a child another case's thread forked a moment ago, which the
        // kernel refuses to start as a busy text file.
        let t0 = Instant::now();
        let (pid, out) = loop {
            let run = Command::new(env!("CARGO_BIN_EXE_prism"))
                .args(["arm", "--scheduler", "fake_cmd", "fake_cmd"])
                .env("PATH", &dir)
                .env("XDG_RUNTIME_DIR", &runtime)
                .env("HOME", &home)
                .env("OWN", "kept")
                .env("WAYLAND_DISPLAY", "wayland-test")
                .env_remove("SUDO_USER")
                .env_remove("PRISM_CHILD")
                .env_remove("PRISM_FLOOR")
                .env_remove("PRISM_LOG")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("prism runs");
            let pid = run.id();
            let out = run.wait_with_output().expect("prism ends");
            drop_log(&out);
            if text(&out.stderr).contains("sudo did not run: Text file busy") && t0.elapsed() < Duration::from_secs(2) {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            break (pid, out);
        };
        let stdout = text(&out.stdout);
        assert_eq!(out.status.code(), Some(0), "{how}: {stdout}{}", text(&out.stderr));
        assert!(stdout.lines().any(|l| l == format!("SAYS {}|kept|wayland-test|{}", home.display(), dir.display())), "{how}: {stdout}");
        // What the run left is one file, its user's alone, there while its
        // command ran.
        let mine: Vec<&str> = stdout.lines().filter_map(|l| l.strip_prefix("LEFT ")).filter(|l| l.contains(&format!("/{pid}-"))).collect();
        assert_eq!(mine.len(), 1, "{how}: {stdout}");
        assert!(mine[0].starts_with("600 "), "{how}: {}", mine[0]);
        // It goes with the next run that elevates: Here by hand, where no
        // case beside this one was that run.
        for path in fs::read_dir(&left).expect("the directory an environment is left in").flatten().map(|entry| entry.path()) {
            if path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(&format!("{pid}-"))) {
                let _ = fs::remove_file(path);
            }
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// A PRISM a case started, ended and waited for, with the run log it made
/// removed.
struct Ran {
    run: std::process::Child,
    log: Option<PathBuf>,
}

impl Ran {
    /// `run`, its log found while it has it open.
    fn of(run: std::process::Child) -> Ran {
        let log = open_log(run.id());
        Ran { run, log }
    }

    fn wait(&mut self) -> std::process::ExitStatus {
        let status = self.run.wait().expect("prism ends");
        if let Some(log) = self.log.take() {
            let _ = fs::remove_file(log);
        }
        status
    }
}

/// An arm with --scratch around `script`, started, and the directory it
/// handed the script, read from the DIR line the script prints once it has
/// filled it.
fn scratch_arm(name: &str, script: &str) -> (Ran, PathBuf) {
    let runtime = path_dir(name).join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let mut run = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(["arm", "--no-lock", "--scratch", "/bin/sh", "-c", script])
        .env("PATH", path_dir("empty"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("prism runs");
    let mut lines = BufReader::new(run.stdout.take().expect("its stdout")).lines();
    let dir = lines.by_ref().map_while(Result::ok).find_map(|l| l.strip_prefix("DIR ").map(PathBuf::from));
    (Ran::of(run), dir.expect("the command names its TMPDIR"))
}

/// A run's scratch directory is the command's TMPDIR, the user's alone, and
/// goes with the run however it ends: At a clean exit, on an interrupt, and
/// after a kill, when the watcher removes it.
#[test]
fn a_scratch_directory_is_the_commands_tmpdir_and_goes_with_the_run() {
    let fills = "/usr/bin/mkdir \"$TMPDIR/deep\"; echo kept > \"$TMPDIR/deep/file\"; /usr/bin/stat -c 'MODE %a' \"$TMPDIR\" > \"$TMPDIR/mode\"; echo \"DIR $TMPDIR\"";
    let gone = |dir: &Path| wait_for(Duration::from_secs(20), Duration::from_millis(20), || !dir.exists());

    let (mut run, dir) = scratch_arm("scratch-clean", &format!("{fills}; /usr/bin/sleep 0.3"));
    assert!(dir.starts_with("/tmp/prism/scratch"), "{}", dir.display());
    assert_eq!(fs::read_to_string(dir.join("mode")).unwrap_or_default().trim(), "MODE 700", "the user's alone, while the command runs");
    assert_eq!(run.wait().code(), Some(0));
    assert!(!dir.exists(), "gone at a clean exit, with what it held");

    let (mut run, dir) = scratch_arm("scratch-interrupt", &format!("{fills}; exec /usr/bin/sleep 30"));
    assert!(dir.join("deep/file").exists(), "there while the command runs");
    signal(run.run.id(), "INT");
    assert_ne!(run.wait().code(), Some(0), "an interrupted arm is no success");
    assert!(!dir.exists(), "gone on an interrupt");

    let (mut run, dir) = scratch_arm("scratch-kill", &format!("{fills}; exec /usr/bin/sleep 30"));
    assert!(dir.join("deep/file").exists(), "there while the command runs");
    run.run.kill().expect("the kill is sent");
    run.wait();
    assert!(gone(&dir), "gone after a kill, removed by the watcher");
}

/// How many times the first thread of the process `pid` has left the CPU of
/// its own accord, by the kernel's count: Once for each sleep it took.
fn sleeps(pid: u32) -> u64 {
    fs::read_to_string(format!("/proc/{pid}/status"))
        .expect("the process is there")
        .lines()
        .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))
        .and_then(|count| count.trim().parse().ok())
        .expect("the kernel counts a thread's switches")
}

/// PRISM's folder of runs stands in /tmp, where anyone may make a folder.
/// A run goes on where it is the user's own real folder, closed to everyone
/// else, and each command that writes there ends before it does anything
/// where the folder is another account's or one others can write to. What
/// the box's root holds reads as another account's to a user in a namespace
/// of their own, so /usr stands there as the other's folder.
#[test]
fn a_run_ends_before_it_starts_where_its_folder_in_tmp_is_not_the_users_own() {
    as_a_user();
    let dir = fixture("cli-held");
    let runtime = dir.join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let mark = dir.join("ran");
    let marks = format!("echo ran > '{}'", mark.display());
    let arm = ["arm", "--no-lock", "/bin/sh", "-c", marks.as_str()];
    let project = dir.join("project");
    fs::create_dir_all(project.join("tests")).expect("the project's folder");
    fs::write(project.join("tests/suite.toml"), format!("project = \"prism-cli-held\"\n[[step]]\nname = \"marks\"\nrun = [\"/bin/sh\", \"-c\", \"\"\"{marks}\"\"\"]\nlimit = \"1m\"\n")).expect("the project's file");
    let (guest, ticket) = (guest_file("held", GUEST), ticket_file("held"));
    // The user's own: The run goes on, in a folder closed to everyone else.
    let out = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(arm)
        .env("PATH", path_dir("empty"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .output()
        .expect("prism runs");
    drop_log(&out);
    assert_eq!(out.status.code(), Some(0), "{}{}", text(&out.stdout), text(&out.stderr));
    assert_eq!(fs::read_to_string(&mark).expect("the command ran"), "ran\n");
    fs::remove_file(&mark).expect("the mark");
    let runs = fs::symlink_metadata("/tmp/prism").expect("PRISM's folder of runs");
    assert!(runs.is_dir() && runs.mode() & 0o022 == 0, "the folder of runs is closed to everyone else");
    let unmapped: u32 = fs::read_to_string("/proc/sys/kernel/overflowuid").expect("the kernel's overflow uid").trim().parse().expect("a uid");
    let holder = User::by_uid(unmapped).expect("the passwd database").map_or_else(|| format!("uid {unmapped}"), |holder| holder.name);
    let only = "PRISM takes a folder in /tmp, where anyone may make one, only as a real folder of root's or your own that no one else can write to";
    let loose = dir.join("loose");
    fs::create_dir(&loose).expect("a folder");
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o777)).expect("its mode");
    let cases = [(Path::new("/usr"), format!("[ERROR]  /tmp/prism is {holder}'s: {only}\n")), (loose.as_path(), format!("[ERROR]  /tmp/prism can be written by its group or by others: {only}\n"))];
    let project = project.to_str().expect("a UTF-8 path");
    let forms: [&[&str]; 4] = [&arm, &["suite", "run", project], &["vm", "check", &guest], &["vm", "check", &ticket]];
    for (over, refused) in &cases {
        for form in forms {
            let out = prism_over_runs(over, &runtime, form);
            let said = format!("{}{}", text(&out.stdout), text(&out.stderr));
            assert_eq!(out.status.code(), Some(2), "{form:?} over {}: {said}", over.display());
            assert!(said.contains(refused.as_str()), "{form:?} over {}: {said}", over.display());
            assert!(!said.contains("LOG: "), "{form:?} over {} opened a log: {said}", over.display());
            assert!(!mark.exists(), "{form:?} over {} ran its command", over.display());
        }
    }
    assert_eq!(fs::read_dir(&loose).expect("the folder").count(), 0, "and nothing is written in a folder it refuses");
}

/// An arm waits on its command's end and asks no clock: The thread that
/// waits sleeps once across 0.8 s of the command's run, where a wait that
/// asked every 100 ms would sleep eight times.
#[test]
fn an_arm_sleeps_until_its_command_ends() {
    let runtime = path_dir("sleeps").join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let mut run = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(["arm", "--no-lock", "/bin/sh", "-c", "echo UP; exec /usr/bin/sleep 1.3"])
        .env("PATH", path_dir("empty"))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("prism runs");
    let mut lines = BufReader::new(run.stdout.take().expect("its stdout")).lines();
    assert!(lines.by_ref().map_while(Result::ok).any(|line| line == "UP"), "the command runs");
    let mut run = Ran::of(run);
    std::thread::sleep(Duration::from_millis(200));
    let before = sleeps(run.run.id());
    std::thread::sleep(Duration::from_millis(800));
    let slept = sleeps(run.run.id()) - before;
    assert!(slept <= 1, "the arm slept {slept} times as its command ran");
    assert_eq!(run.wait().code(), Some(0), "and ends as its command does");
}

/// An arm's --json is one document on stdout alone, the command's own output
/// with the log on stderr: The arm the kernel names, the mode, the command's
/// words and how it ended, by its status or by the signal that ended it,
/// with null for a command that never started. The arm exits 0, 1 and 2 by
/// the same three, and with a command's own 77 and 78.
#[test]
fn arm_json_is_one_document_on_stdout_alone_and_says_how_its_command_ended() {
    let runtime = path_dir("arm-json").join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let cases: [(&[&str], &str, i32); 6] = [
        (&["/bin/sh", "-c", "echo OUT; echo ERR >&2"], "{\"code\":0,\"signal\":null,\"sent\":null}", 0),
        (&["/bin/sh", "-c", "exit 3"], "{\"code\":3,\"signal\":null,\"sent\":null}", 1),
        (&["/bin/sh", "-c", "exit 77"], "{\"code\":77,\"signal\":null,\"sent\":null}", 77),
        (&["/bin/sh", "-c", "exit 78"], "{\"code\":78,\"signal\":null,\"sent\":null}", 78),
        (&["/bin/sh", "-c", "kill -TERM $$"], "{\"code\":null,\"signal\":15,\"sent\":null}", 1),
        (&["/nonexistent/cmd"], "null", 2),
    ];
    for (command, exit, code) in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_prism"))
            .args(["arm", "--no-lock", "--json", "--mode", "bpf"])
            .args(command)
            .env("PATH", path_dir("empty"))
            .env("XDG_RUNTIME_DIR", &runtime)
            .env_remove("PRISM_CHILD")
            .env_remove("PRISM_FLOOR")
            .env_remove("PRISM_LOG")
            .output()
            .expect("prism runs");
        drop_log(&out);
        assert_eq!(out.status.code(), Some(code), "{command:?}: {}", text(&out.stderr));
        let words: Vec<String> = command.iter().map(|w| format!("\"{w}\"")).collect();
        let doc = format!(
            "{{\"arm\":\"{}\",\"mode\":\"bpf\",\"command\":[{}],\"exit\":{exit},\"background\":[],\"ejected\":null,\"unloaded\":null,\"set_aside\":null,\"kernel_crash\":null}}\n",
            kernel_arm(),
            words.join(",")
        );
        assert_eq!(text(&out.stdout), doc, "{command:?}");
        let said = text(&out.stderr);
        assert!(said.contains("prism arm v"), "{command:?}: the log is on stderr: {said}");
        let named = match command {
            [shell, flag, script] => format!("{shell} {flag} '{script}'"),
            _ => command.join(" "),
        };
        assert!(said.contains(&format!("[INFO]   CMD: {named}\n")), "{command:?}: the log names the command: {said}");
        if code == 0 {
            assert!(said.contains("\nOUT\nERR\n"), "the command's output is beside the log: {said}");
        }
    }
}

/// An arm's loads are up from before its command starts until after it ends,
/// each as the document says, and one that ends before the command fails the
/// arm. An arm with a load holds the box, so each of these waits for a run
/// that has it, and what they load it with sleeps or burns one CPU for a
/// fifth of a second.
#[test]
fn an_arm_holds_its_loads_beside_its_command_and_fails_where_one_ends_first() {
    let dir = path_dir("background");
    let runtime = dir.join("runtime");
    let up = dir.join("up");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let _ = fs::remove_file(&up);
    let script = |name: &str, body: String| {
        let at = dir.join(name);
        program(&at, &format!("#!/bin/sh\n{body}\n"));
        at.display().to_string()
    };
    let load = script("load-script", format!("echo $$ \"$1\" > '{0}.new'\n/usr/bin/mv '{0}.new' '{0}'\nexec /usr/bin/sleep 60", up.display()));
    let reads = script("reads", format!("while [ ! -e '{0}' ]; do /usr/bin/sleep 0.01; done\nread -r pid _ < '{0}'\nkill -0 \"$pid\"", up.display()));
    let arm = |load: &str, command: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_prism"))
            .args(["arm", "--json", "--background", load])
            .args(command)
            .env("PATH", path_dir("empty"))
            .env("XDG_RUNTIME_DIR", &runtime)
            .env_remove("PRISM_CHILD")
            .env_remove("PRISM_FLOOR")
            .env_remove("PRISM_LOG")
            .output()
            .expect("prism runs");
        drop_log(&out);
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let ended = |code: i32, load: &str, held: bool, exit: &str| {
        format!("\"exit\":{{\"code\":{code},\"signal\":null,\"sent\":null}},\"background\":[{{\"load\":\"{load}\",\"held\":{held},\"exit\":{exit}}}],\"ejected\":null,")
    };

    // The command ends once it has seen the load's process, whose words had
    // the width put in.
    let sized = format!("{load} {{cpus}}");
    let (code, doc, said) = arm(&sized, &[&reads]);
    assert_eq!(code, Some(0), "{said}");
    assert!(doc.contains(&ended(0, &sized, true, "{\"code\":null,\"signal\":15,\"sent\":15}")), "{doc}");
    assert!(said.contains(&format!("[INFO]   BACKGROUND: {sized}\n")), "{said}");
    let wrote = fs::read_to_string(&up).expect("the load ran");
    let (pid, width) = wrote.trim().split_once(' ').expect("its pid and the width");
    assert_eq!(width, prism_host::Cpus::system().online().expect("the online CPUs").len().to_string());
    assert!(!Path::new("/proc").join(pid).exists(), "the load ended with the arm");

    let (code, doc, said) = arm("/usr/bin/true", &["/usr/bin/sleep", "0.3"]);
    assert_eq!(code, Some(1), "{said}");
    assert!(doc.contains(&ended(0, "/usr/bin/true", false, "{\"code\":0,\"signal\":null,\"sent\":null}")), "{doc}");
    assert!(said.contains("[ERROR]  BACKGROUND: /usr/bin/true exited 0 before the command did, which ran on without it\n"), "{said}");

    // A workload of PRISM's by its name, staged where the user alone writes.
    let (code, doc, said) = arm("work burn --seconds 60", &["/usr/bin/sleep", "0.2"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(doc.contains(&ended(0, "work burn --seconds 60", true, "{\"code\":0,\"signal\":null,\"sent\":15}")), "{doc}");
    assert!(runtime.join("prism/bin/prism-work").is_file());
}

/// Every form reads an option's value in the one way: A word that is not
/// UTF-8 is named as that, and never as a value that is missing.
#[test]
fn a_value_that_is_not_utf8_is_named_as_one_by_every_form() {
    let forms: [&[&str]; 6] =
        [&["arm", "--mode"], &["bench", "media", "--after"], &["compare", "x", "--metric"], &["suite", "run", "--only"], &["vm", "run", "--push"], &["vm", "show", "a", "--kernel"]];
    for form in forms {
        let words: Vec<&OsStr> = form.iter().map(OsStr::new).chain([OsStr::from_bytes(b"\xff")]).collect();
        let out = prism_on(&path_dir("empty"), &words);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{form:?}: {said}");
        assert!(said.contains("\u{fffd} is not UTF-8"), "{form:?}: {said}");
    }
}

#[test]
fn an_elevated_run_names_each_program_as_the_user_s_path_finds_it() {
    as_a_user();
    let dir = path_dir("programs");
    for name in ["scx_fake", "fake_cmd"] {
        let link = dir.join(name);
        let _ = fs::remove_file(&link);
        symlink("/usr/bin/true", &link).expect("a program on PATH");
    }
    let found = |name: &str| dir.join(name).display().to_string();
    let out = prism_on(
        &dir,
        &["bench", "scale", "-v", "--no-trace", "--info", "version=5.25.0", "--only", "scx_fake,eevdf", "--arm=b=scx_fake --nr-cpus {cpus}"],
    );
    let log = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{log}");
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.contains(&format!("--only {},eevdf", found("scx_fake"))), "{elevating}");
    assert!(elevating.contains(&format!("--arm=b={} --nr-cpus '{{cpus}}'", found("scx_fake"))), "{elevating}");
    assert!(elevating.contains(" --info version=5.25.0 "), "the info goes through sudo as given: {elevating}");
    // A --json PRISM took would send its log to stderr: The line on stdout is
    // the proof the program's words after its name stayed the program's.
    let out = prism_on(&dir, &["load", "--mode", "bpf", "-v", "fake_cmd", "x", "fake_cmd", "--json"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.ends_with(&format!("load --mode bpf -v {} x fake_cmd --json", found("fake_cmd"))), "{elevating}");
    // A shell command's program, past its assignments, goes as the file the
    // user's shell runs for it; a builtin's command goes as it is.
    let out = prism_on(&dir, &["bench", "workload", "-v", "--no-trace", "--only", "eevdf", "--cmd", "FOO=1 fake_cmd --x"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.contains(&format!("--cmd FOO=1 {} --x", found("fake_cmd"))), "{elevating}");
    let out = prism_on(&dir, &["bench", "workload", "-v", "--no-trace", "--only", "eevdf", "--cmd", "cd /tmp && fake_cmd"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.contains("--cmd cd /tmp && fake_cmd"), "{elevating}");
    // An arm that records elevates as a bench does: Its command's program
    // as the file the user's PATH finds, the words after it the command's
    // own, and a running program's name as it was given.
    symlink("/usr/bin/true", dir.join("montauk")).expect("a montauk on PATH");
    let out = prism_on(&dir, &["arm", "-v", "--trace", "--duration", "5", "fake_cmd", "--json"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.ends_with(&format!("arm -v --trace --duration 5 {} --json", found("fake_cmd"))), "{elevating}");
    // A load's program goes the same way, and a workload of PRISM's by its
    // own name, whatever PATH holds under it.
    symlink("/usr/bin/true", dir.join("load")).expect("a program of the workload's name");
    let out = prism_on(&dir, &["arm", "-v", "--trace", "--background", "fake_cmd x", "--background=load storm --seconds 1", "fake_cmd"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.ends_with(&format!("arm -v --trace --background {0} x --background=load storm --seconds 1 {0}", found("fake_cmd"))), "{elevating}");
    let me = fs::read_to_string("/proc/self/comm").expect("this test's name").trim().to_string();
    let out = prism_on(&dir, &["arm", "-v", "--attach", &me, "--duration", "5"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.ends_with(&format!("arm -v --attach {me} --duration 5")), "{elevating}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vm_show_prints_the_effective_ticket_alone_on_stdout() {
    let ticket = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lanes/vm/tests/fixtures/ticket-3966.toml");
    let out = prism(&["vm", "show", ticket.to_str().unwrap(), "--only-kernel", "bpf-next", "--reps=2", "--pin-vcpus"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    assert!(shown.starts_with("[ticket]\nid = \"sched-ext/scx#3966\"\n"), "{shown}");
    assert!(shown.contains("\nreps = 2\n") && shown.contains("\npin_vcpus = true\n"), "{shown}");
    assert!(shown.contains("\n# cells: 3, each with its merged expectation\n"), "{shown}");
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    let out = prism(&["vm", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        text(&out.stdout).starts_with("usage: prism vm FORM [OPTIONS] GUEST.toml [CMD...]\n       prism vm FORM TICKET [OPTIONS]\n"),
        "{}",
        text(&out.stdout)
    );
}

#[test]
fn vm_refuses_a_usage_error_with_its_own_usage_and_a_broken_ticket_on_stderr() {
    let cases: [(&[&str], &str); 11] = [
        (&["vm"], "no subcommand given"),
        (&["vm", "boot", "t.toml"], "unknown subcommand boot"),
        (&["vm", "show"], "show takes a TICKET: a ticket file, or - with --ticket-id"),
        (&["vm", "report"], "report takes a TICKET: a ticket file, or - with --ticket-id"),
        (&["vm", "show", "a", "b"], "unexpected argument b"),
        (&["vm", "show", "a", "--reps", "many"], "--reps many: a whole number"),
        (&["vm", "show", "a", "--kernel"], "--kernel takes a value"),
        (&["vm", "show", "a", "--json"], "--json goes with run and report, not show"),
        (&["vm", "show", "a", "--keep-build"], "--keep-build goes with build and run, not show"),
        (&["vm", "report", "a", "--keep-build"], "--keep-build goes with build and run, not report"),
        (&["vm", "show", "a", "--no-kvm"], "unknown option --no-kvm"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}\n\nusage: prism vm FORM")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = prism(&["-v", "vm", "show", "t.toml"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: vm comes first and its options after it, as in prism vm show TICKET -v"), "{}", text(&out.stderr));
    let out = prism(&["vm", "show", "-", "--scheduler", "s=none"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  TICKET - needs --ticket-id"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "the refusal leaves stdout to the ticket");
}

/// A guest no cache holds a provision of.
const GUEST: &str = "name = \"prism-cli-none\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n";

/// A guest's file of a case's own.
fn guest_file(name: &str, guest: &str) -> String {
    let file = path_dir(&format!("vm-{name}")).join("guest.toml");
    fs::write(&file, guest).expect("the guest's file");
    file.to_str().expect("a UTF-8 path").to_string()
}

#[test]
fn vm_refuses_a_guest_forms_usage_error_with_its_own_usage() {
    let cases: [(&[&str], &str); 21] = [
        (&["vm", "run"], "run takes a guest file: prism vm run [OPTIONS] GUEST.toml CMD..."),
        (&["vm", "check"], "check takes a guest file: prism vm check [OPTIONS] GUEST.toml\n"),
        (&["vm", "run", "g.toml"], "run takes the command to run, after the guest file"),
        (&["vm", "drive", "--json", "g.toml"], "drive takes the command to run, after the guest file"),
        (&["vm", "build", "g.toml", "make"], "build takes no command: make is one"),
        (&["vm", "check", "--json", "g.toml"], "--json goes with run and drive, not check"),
        (&["vm", "check", "--push", "x", "g.toml"], "--push goes with run, drive and shell, not check"),
        (&["vm", "shell", "--out", "x", "g.toml"], "--out goes with run and drive, not shell"),
        (&["vm", "build", "--out=x", "g.toml"], "--out goes with run and drive, not build"),
        (&["vm", "check", "--later", "g.toml"], "--later goes with build, run, drive and shell, not check"),
        (&["vm", "run", "--after"], "--after takes a value"),
        (&["vm", "run", "--push"], "--push takes a value"),
        (&["vm", "run", "--montauk"], "--montauk takes a value"),
        (&["vm", "check", "--montauk", "--trace make", "g.toml"], "--montauk goes with run and drive, not check"),
        (&["vm", "build", "--probes", "dsq", "g.toml"], "--probes goes with run and drive, not build"),
        (&["vm", "run", "--probes", "dsq,kicks", "g.toml", "true"], "--probes: no probe set kicks: storm, resched, dsq, placed"),
        (&["vm", "run", "--probes", "dsq", "g.toml", "true"], "--probes arms the recording --montauk makes, and this run names none"),
        (&["vm", "drive", "--montauk=--trace 'make", "g.toml", "true"], "--montauk: no closing quotation"),
        (&["vm", "run", "--montauk", "--sched-detail", "g.toml", "true"], "--montauk takes montauk's own words for a trace, --trace PATTERN among them"),
        (&["vm", "run", "--montauk", "--trace make --trace-out x", "g.toml", "true"], "--montauk takes no --trace-out: The capture comes back as events.bin in the run's folder"),
        (&["vm", "run", "--nope", "g.toml", "true"], "unknown option --nope"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}")) && err.contains("\n\nusage: prism vm FORM"), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    for form in ["check", "build", "run", "drive", "shell"] {
        let out = prism(&["vm", form, "--help"]);
        assert_eq!(out.status.code(), Some(0), "{form}");
        assert!(text(&out.stdout).starts_with("usage: prism vm FORM"), "{form}");
    }
}

#[test]
fn vm_refuses_a_guest_file_that_breaks_a_rule_with_nothing_written() {
    let file = guest_file("broken", &GUEST.replace("cpus = 1", "cpus = 0"));
    let said = format!("[ERROR]  guest {file}: [machine] cpus = 0: A guest has one CPU or more");
    let out = prism(&["vm", "check", &file]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains(&said), "{}", text(&out.stdout));
    assert!(!text(&out.stdout).contains("LOG: "), "no log is opened for it: {}", text(&out.stdout));
    // A word after the file is the command's own, PRISM's --json among them.
    let out = prism(&["vm", "run", &file, "--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains(&said) && out.stderr.is_empty(), "{}", text(&out.stderr));
    // Ahead of it, it is PRISM's, and stdout is left to the document.
    let out = prism(&["vm", "run", "--json", &file, "true"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&said) && out.stdout.is_empty(), "{}", text(&out.stdout));
    let out = prism(&["vm", "build", "/nonexistent/guest.toml"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("[ERROR]  guest /nonexistent/guest.toml: No such file or directory"), "{}", text(&out.stdout));
}

/// What `prism vm check` says a box lacks, where its PATH holds no tool.
fn tool_lacks() -> Vec<String> {
    [
        ("qemu-system-x86_64", "qemu-system-x86"),
        ("qemu-img", "qemu-img"),
        ("ssh", "openssh"),
        ("ssh-keygen", "openssh"),
        ("curl", "curl"),
        ("git", "git"),
        ("tar", "tar"),
    ]
    .iter()
    .map(|(tool, package)| format!("{tool} is not on PATH: Install it, Arch's package being {package}"))
    .collect()
}

#[test]
fn vm_check_names_each_lack_of_a_box_without_the_tools_and_exits_1() {
    let file = guest_file("check", GUEST);
    let out = prism(&["vm", "check", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   GUEST: prism-cli-none, 1G and 1 CPU, its network closed in a run, CMD as arch\n"), "{said}");
    for lack in tool_lacks() {
        assert!(said.contains(&format!("[ERROR]  LACK: {lack}\n")), "{lack:?} is not in:\n{said}");
    }
    // A provision to build is a lack as well, and the last: 0 from check is
    // a run that can go ahead.
    let unbuilt = format!("[ERROR]  LACK: prism-cli-none has no finished provision: prism vm build {file}\n");
    let after = said.split_once(&unbuilt).map(|(_, after)| after).unwrap_or_else(|| panic!("no provision's lack in:\n{said}"));
    assert!(!after.contains("LACK: ") && !said.contains("PROVISION: "), "{said}");
    assert!(!said.contains("can go ahead") && said.contains("[INFO]   LOG: "), "{said}");
}

#[test]
fn vm_run_on_a_box_that_cannot_boot_the_guest_is_a_setup_error_before_anything_boots() {
    let file = guest_file("unable", GUEST);
    for form in ["run", "drive"] {
        let out = prism(&["vm", form, "--json", &file, "true"]);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{said}");
        assert!(said.contains("[ERROR]  this box cannot boot prism-cli-none:\n"), "{said}");
        for lack in tool_lacks() {
            assert!(said.contains(&format!("[ERROR]  {lack}\n")), "{lack:?} is not in:\n{said}");
        }
        assert!(out.stdout.is_empty(), "no document for a run that never began: {}", text(&out.stdout));
    }
    let out = prism(&["vm", "build", &file]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("[ERROR]  this box cannot boot prism-cli-none:\n"), "{}", text(&out.stdout));
    // A session takes trees as a run does, each held to being there.
    let out = prism(&["vm", "shell", "--push", "/nonexistent/tree", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  /nonexistent/tree is not there to push: "), "{said}");
}

#[test]
fn vm_check_names_what_a_run_lacks_to_give_its_guest_a_device_of_the_hosts_and_a_run_refuses_on_it() {
    let file = guest_file("given", &format!("{GUEST}[run]\nqemu = [\"-device\", \"vfio-pci,host=ffff:ff:1f.7\"]\n"));
    let lack = "the box has no PCI device ffff:ff:1f.7: Name it by its address as lspci -D prints it\n";
    let out = prism(&["vm", "check", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains(&format!("[ERROR]  LACK: {lack}")), "{said}");
    // The provision to build stays the last lack.
    let unbuilt = format!("[ERROR]  LACK: prism-cli-none has no finished provision: prism vm build {file}\n");
    let after = said.split_once(&unbuilt).map(|(_, after)| after).unwrap_or_else(|| panic!("no provision's lack in:\n{said}"));
    assert!(!after.contains("LACK: "), "{said}");
    for form in ["run", "drive"] {
        let out = prism(&["vm", form, "--json", &file, "true"]);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{said}");
        assert!(said.contains(&format!("[ERROR]  {lack}")) && out.stdout.is_empty(), "{said}");
    }
    // A build takes none of a run's options, and is held to none of them.
    let out = prism(&["vm", "build", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot boot prism-cli-none:\n") && !said.contains("ffff:ff:1f.7"), "{said}");
    // A device with no address is a broken rule of the file, and refused as one.
    let unnamed = guest_file("given-unnamed", &format!("{GUEST}[run]\nqemu = [\"-device\", \"vfio-pci\"]\n"));
    let out = prism(&["vm", "check", &unnamed]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("[run] qemu holds vfio-pci: A device of the host's is named by host= and its PCI address"), "{}", text(&out.stdout));
}

/// A guest that boots a kernel no box holds.
const KERNEL_GUEST: &str = "name = \"prism-cli-kernel\"\n[kernel]\nimage = \"absent/bzImage\"\n[machine]\nmemory = \"1G\"\ncpus = 1\n";

#[test]
fn vm_boots_a_kernels_guest_with_no_command_and_reaches_into_it_with_nothing() {
    let file = guest_file("kernel", KERNEL_GUEST);
    let image = Path::new(&file).with_file_name("absent/bzImage");
    let no_qemu = "qemu-system-x86_64 is not on PATH: Install it, Arch's package being qemu-system-x86\n";

    // check names what the boot lacks, and nothing an image's boot takes.
    let out = prism(&["vm", "check", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains(&format!("[INFO]   GUEST: prism-cli-kernel, 1G and 1 CPU, kernel {}\n", image.display())), "{said}");
    assert!(said.contains(&format!("[ERROR]  LACK: {no_qemu}")), "{said}");
    assert!(said.contains(&format!("[ERROR]  LACK: the kernel {} cannot be read: No such file or directory\n", image.display())), "{said}");
    assert!(!said.contains("openssh") && !said.contains("qemu-img") && !said.contains("no finished provision"), "{said}");

    let out = prism(&["vm", "build", &file]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("[INFO]   prism-cli-kernel boots a kernel as it is: There is nothing to provision\n"), "{}", text(&out.stdout));

    // Its run takes no command, and a box that cannot boot it starts nothing.
    let out = prism(&["vm", "run", "--json", &file]);
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot boot prism-cli-kernel:\n") && said.contains(&format!("[ERROR]  {no_qemu}")), "{said}");
    assert!(out.stdout.is_empty(), "no document for a run that never began: {}", text(&out.stdout));
    let out = prism(&["vm", "run", &file, "true"]);
    assert_eq!(out.status.code(), Some(2));
    let err = text(&out.stderr);
    assert!(err.starts_with("prism vm: run takes no command with a guest that boots a kernel: true is one\n\nusage: prism vm FORM"), "{err}");

    // The forms that reach into a guest refuse it, with a command or without.
    let cases: [(&[&str], &str); 5] = [
        (&["vm", "drive", &file, "true"], "drive goes with a guest that boots an image"),
        (&["vm", "drive", &file], "drive goes with a guest that boots an image"),
        (&["vm", "shell", &file], "shell goes with a guest that boots an image"),
        (&["vm", "run", "--push", "/tmp", &file], "--push goes with a guest that boots an image"),
        (&["vm", "run", "--montauk", "--trace make", &file], "--montauk goes with a guest that boots an image"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(&format!("[ERROR]  {says}: Nothing reaches into prism-cli-kernel, which boots a kernel\n")), "{args:?}: {said}");
    }
}

/// A ticket of a case's own, which fetches and builds nothing: One kernel
/// that is an image by the kernel's own scheduler.
fn ticket_file(name: &str) -> String {
    let dir = path_dir(&format!("vm-{name}"));
    let image = dir.join("vmlinuz");
    fs::write(&image, "an image no boot reads\n").expect("the kernel's image");
    let ticket = format!(
        "[ticket]\nid = \"prism-cli/{name}#1\"\n[run]\nphases = [\"attach\"]\n[[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{}\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n[[expect]]\nkernels = [\"*\"]\nschedulers = [\"eevdf\"]\nattach = \"skip\"\n",
        image.display()
    );
    let file = dir.join("ticket.toml");
    fs::write(&file, ticket).expect("the ticket's file");
    file.to_str().expect("a UTF-8 path").to_string()
}

#[test]
fn vm_reads_check_build_and_run_as_a_tickets_where_their_file_is_one() {
    let ticket = ticket_file("forms");
    let guest = guest_file("forms", GUEST);
    // A ticket's usage error is told as a ticket's, wherever its file stands
    // among the words.
    let cases: [(&[&str], &str); 12] = [
        (&["vm", "check", &ticket, "--json"], "--json goes with run and report, not check"),
        (&["vm", "build", "--json", &ticket], "--json goes with run and report, not build"),
        (&["vm", "check", &ticket, "--job", "a"], "--job goes with build and run, not check"),
        (&["vm", "report", &ticket, "--after=a"], "--after goes with build and run, not report"),
        (&["vm", "check", &ticket, "--keep-build"], "--keep-build goes with build and run, not check"),
        (&["vm", "run", &ticket, "extra"], "unexpected argument extra"),
        (&["vm", "run", "--reps", "many", &ticket], "--reps many: a whole number"),
        (&["vm", "build", &ticket, "--nope"], "unknown option --nope"),
        (&["vm", "run", "--out", "x", &ticket], "--out goes with a guest file, not a ticket"),
        (&["vm", "run", &ticket, "--push=x"], "--push goes with a guest file, not a ticket"),
        (&["vm", "run", "--montauk", "--trace make", &ticket], "--montauk goes with a guest file, not a ticket"),
        (&["vm", "check", "-", "--bogus"], "unknown option --bogus"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}\n\nusage: prism vm FORM")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    // A guest file's form is the first word, every word after the file
    // being its command's own.
    let cases: [(&[&str], &str); 3] = [
        (&["vm", "-q", "check", &guest], "check"),
        (&["vm", "--out", "x", "run", &guest, "true"], "run"),
        (&["vm", "-v", "drive", &guest, "true"], "drive"),
    ];
    for (args, form) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {form} comes first and its options after it, as in prism vm {form} [OPTIONS] GUEST.toml\n\nusage: prism vm FORM")), "{args:?}: {err}");
    }
    // A ticket's options stand where they like, its form among them. A quiet
    // run names no log for the case to remove, so this one writes a file of
    // the case's own, as a PRISM started by a PRISM writes its parent's.
    fs::write(path_dir("quiet").join("run.log"), "").expect("the case's own log");
    let out = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(["vm", "-q", "check", &ticket])
        .env("PATH", path_dir("empty"))
        .env("PRISM_LOG", path_dir("quiet").join("run.log"))
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .output()
        .expect("prism runs");
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[ERROR]  LACK: ") && !said.contains("[INFO]"), "{said}");
    // The forms that reach into a guest have no ticket to reach into, and a
    // word after a guest file is no ticket's, whatever it names.
    for args in [&["vm", "drive", &ticket, "true"][..], &["vm", "shell", &ticket]] {
        let out = prism(args);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(&format!("[ERROR]  guest {ticket}: It is a ticket, and this form boots a guest file\n")), "{args:?}: {said}");
    }
    let out = prism(&["vm", "run", &guest, "cat", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot boot prism-cli-none:\n") && !said.contains("TICKET: "), "{said}");
}

#[test]
fn vm_holds_a_box_to_what_a_ticket_takes_before_anything_is_built() {
    let ticket = ticket_file("unable");
    let lacks = [
        "montauk is not on PATH: The guest records with the box's own",
        "gcc is not on PATH: The guest's first process and its workloads are compiled here, Arch's package being gcc",
        "ldd is not on PATH: Install it, Arch's package being glibc",
        "strip is not on PATH: Install it, Arch's package being binutils",
        "qemu-system-x86_64 is not on PATH: Install it, Arch's package being qemu-system-x86",
        "qemu-img is not on PATH: Install it, Arch's package being qemu-img",
        "mkfs.ext4 is not on PATH: Install it, Arch's package being e2fsprogs",
    ];
    let out = prism(&["vm", "check", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   prism vm check v") && said.contains("[INFO]   TICKET: prism-cli/unable#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n"), "{said}");
    for lack in lacks {
        assert!(said.contains(&format!("[ERROR]  LACK: {lack}\n")), "{lack:?} is not in:\n{said}");
    }
    assert!(!said.contains("can be built and run") && said.contains("[INFO]   LOG: "), "{said}");

    // build and run refuse the same box in one refusal that names every
    // lack, and no document is written for a run that never began.
    let out = prism(&["vm", "build", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot build and run prism-cli/unable#1:\n"), "{said}");
    for lack in lacks {
        assert!(said.contains(&format!("[ERROR]  {lack}\n")), "{lack:?} is not in:\n{said}");
    }
    let out = prism(&["vm", "run", "--json", "--reps", "2", &ticket]);
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("TICKET: prism-cli/unable#1, 1 kernels by 1 schedulers, 1 cells of 2 reps\n"), "{said}");
    assert!(said.contains("[ERROR]  this box cannot build and run prism-cli/unable#1:\n"), "{said}");
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));

    // A ticket that breaks a rule is refused with nothing written, and a
    // guest booted under anything but KVM is one PRISM does not boot.
    let broken = Path::new(&ticket).with_file_name("broken.toml");
    fs::write(&broken, fs::read_to_string(&ticket).unwrap().replace("id = \"prism-cli/unable#1\"\n", "")).unwrap();
    for form in ["check", "build", "run", "report"] {
        let out = prism(&["vm", form, broken.to_str().unwrap()]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{form}: {said}");
        assert!(said.contains("[ERROR]  ticket.id is required\n") && !said.contains("LOG: "), "{form}: {said}");
    }
    let emulated = Path::new(&ticket).with_file_name("emulated.toml");
    fs::write(&emulated, fs::read_to_string(&ticket).unwrap().replace("[run]\n", "[run]\nkvm = false\n")).unwrap();
    let out = prism(&["vm", "check", emulated.to_str().unwrap()]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[ERROR]  LACK: prism-cli/unable#1: [run] kvm = false asks for TCG, and PRISM boots every guest under KVM\n"), "{said}");
}

/// PRISM with `fed` on its standard input, a pipe.
fn prism_fed(args: &[&str], fed: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_prism"))
        .args(args)
        .env("PATH", path_dir("empty"))
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("prism runs");
    child.stdin.take().expect("its standard input").write_all(fed.as_bytes()).expect("the ticket goes down the pipe");
    let out = child.wait_with_output().expect("prism ends");
    drop_log(&out);
    out
}

#[test]
fn vm_reads_a_ticket_off_a_pipe_once() {
    let fed = fs::read_to_string(ticket_file("piped")).expect("the ticket's text");
    let out = prism_fed(&["vm", "show", "/dev/stdin"], &fed);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("[ticket]\nid = \"prism-cli/piped#1\"\n"), "{}", text(&out.stdout));
    // check reads the pipe for whose form this is and takes the ticket from
    // the same read, where a second one would find the pipe empty.
    let out = prism_fed(&["vm", "check", "/dev/stdin"], &fed);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   TICKET: prism-cli/piped#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n") && !said.contains("ticket.id is required"), "{said}");
}

#[test]
fn vm_holds_a_narrowed_matrix_to_its_own_kernels_alone() {
    let ticket = ticket_file("narrowed");
    let gone = Path::new(&ticket).with_file_name("gone");
    let wider = Path::new(&ticket).with_file_name("wider.toml");
    let second = format!("[[kernel]]\nlabel = \"gone\"\nkind = \"image\"\nimage = \"{}\"\n[[scheduler]]", gone.display());
    fs::write(&wider, fs::read_to_string(&ticket).unwrap().replace("[[scheduler]]", &second)).unwrap();
    let wider = wider.to_str().unwrap();
    // The whole matrix boots a kernel whose image is gone, and is refused.
    let out = prism(&["vm", "show", wider]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  kernel gone: image '{}' not found\n", gone.display())), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "the refusal leaves stdout to the ticket");
    // Narrowed to the kernel that is here, nothing asks after the other.
    let out = prism(&["vm", "show", wider, "--only-kernel", "stock"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    assert!(shown.contains("label = \"stock\"\n") && !shown.contains("label = \"gone\"\n"), "{shown}");
    let out = prism(&["vm", "check", wider, "--only-kernel=stock"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   TICKET: prism-cli/narrowed#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n"), "{said}");
}

/// A bench of two cells: One that is its recorded draw alone, and one that
/// runs only with a command no guest is given.
const DRAWN: &str = "name = \"d\"\ntitle = \"D\"\n\
    [[cell]]\nname = \"drawn\"\ntitle = \"DRAWN\"\ndraw_only = true\n[cell.trace]\npattern = \"x\"\n\
    [[cell.phase]]\nname = \"work\"\nproc = [{ run = [\"true\"], timeout = 20, series = \"s\" }]\n\
    [[cell.reading]]\nname = \"worst\"\nof = \"s\"\nstat = \"max\"\n\
    [[cell]]\nname = \"built\"\ntitle = \"BUILT\"\nneeds = \"cmd\"\n\
    [[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sh\", \"-c\", \"{cmd}\"], span = \"wall_s\" }]\n";

/// A ticket of a case's own with two cells to boot, and the two benches
/// beside it: One kernel that is an image, by the kernel's own scheduler and
/// by one that is a file. `more` goes on after its [run] table's phases.
fn bench_ticket(name: &str, phases: &str, more: &str) -> (String, String, String) {
    let dir = path_dir(&format!("vm-{name}"));
    let image = dir.join("vmlinuz");
    fs::write(&image, "an image no boot reads\n").expect("the kernel's image");
    program(&dir.join("sched"), "#!/bin/sh\nexit 0\n");
    let (planned, drawn) = (dir.join("planned.toml"), dir.join("drawn.toml"));
    fs::write(&planned, PLANNED).expect("a bench");
    fs::write(&drawn, DRAWN).expect("a bench");
    let ticket = format!(
        "[ticket]\nid = \"prism-cli/{name}#1\"\n[run]\nphases = [{phases}]\n{more}[[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{}\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n[[scheduler]]\nlabel = \"new\"\nkind = \"binary\"\nbinary = \"{}\"\nops = \"sched\"\n",
        image.display(),
        dir.join("sched").display()
    )
    .replace("@DRAWN@", drawn.to_str().expect("a UTF-8 path"));
    let file = dir.join(format!("{name}.toml"));
    fs::write(&file, ticket).expect("the ticket's file");
    let said = |path: &Path| path.to_str().expect("a UTF-8 path").to_string();
    (said(&file), said(&planned), said(&drawn))
}

#[test]
fn vm_reads_a_ticket_whose_program_is_not_built_yet_as_sound_and_names_the_lack() {
    let (ticket, planned, _) = bench_ticket("unbuilt", "\"attach\"", "");
    let program = Path::new(&ticket).with_file_name("sched");
    fs::remove_file(&program).expect("the scheduler's program");
    let gone = format!("scheduler new: binary '{}' not found", program.display());

    // The ticket is shown and its bench planned with nothing built.
    let out = prism(&["vm", "show", &ticket]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("binary = \"{}\"\n", program.display())), "{}", text(&out.stdout));
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("PRISM T: THE PLAN, IN GUESTS\n") && text(&out.stdout).contains("SCHEDULERS:  eevdf, new\n"), "{}", text(&out.stdout));

    // check names the program as a lack of the box with what to do about
    // it, and a build and a run are refused for it with the rest.
    let out = prism(&["vm", "check", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    let lack = format!("[ERROR]  LACK: {gone}: Build it, or name the program where it stands\n");
    assert!(said.contains("[INFO]   TICKET: prism-cli/unbuilt#1, 1 kernels by 2 schedulers, 2 cells of 1 reps\n") && said.contains(&lack), "{said}");
    for form in ["build", "run"] {
        let out = prism(&["vm", form, &ticket]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{form}: {said}");
        assert!(said.contains("[ERROR]  this box cannot build and run prism-cli/unbuilt#1:\n") && said.contains(&format!("{gone}: Build it, or name the program where it stands\n")), "{form}: {said}");
    }

    // Recorded runs are judged against the program as it stands, so a
    // report waits for it and writes nothing.
    let out = prism(&["vm", "report", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.ends_with(&format!("[ERROR]  {gone}\n")) && !said.contains("TICKET: ") && !said.contains("LOG: "), "{said}");
}

#[test]
fn vm_plans_the_run_a_tickets_bench_would_make_and_builds_none_of_it() {
    let (ticket, planned, drawn) = bench_ticket("plan", "\"attach\"", "");
    // The run's own words with --plan among them: PRISM's PATH holds none of
    // what a build or a boot takes, and the plan asks for none of it.
    let run = ["vm", "run", &ticket, "--bench", &planned, "--iterations", "3", "--probes", "storm", "--smp", "4", "--threads", "2", "--sockets", "2"];
    let out = prism(&[&run[..], &["--plan"]].concat());
    let (said, err) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{said}{err}");
    assert!(err.is_empty(), "a plan with nothing to warn of says nothing beside itself: {err}");
    let head = format!(
        "PRISM T: THE PLAN, IN GUESTS\nCOMMAND:     prism vm run {ticket} --bench {planned} --iterations 3 --probes storm --smp 4 --threads 2 --sockets 2\n\
         TICKET:      prism-cli/plan#1\nKERNELS:     stock\nSCHEDULERS:  eevdf, new\n\
         MACHINE:     4 CPUs, 2 sockets of 1 core of 2 threads, 1 NUMA node, 4G of memory\nITERATIONS:  3\n\
         DRAWS:       timed; 1 a boot, each capture leaving its guest by a port of its own\n\
         BOUND:       30m 00s a boot, the guest's start and the ticket's other phases in it\n\n"
    );
    assert!(said.starts_with(&head), "{said}");
    // The cell as the bench's own plan says it, the ticket's probes beside
    // its own, at the width the guest is.
    let cell = "CELL:        timed (TIMED)\nREST:        1s ahead of each run\nTRACE:       x\nPROBES:      dsq, storm\n\
                PHASE:       hold, 10s\n             sleep 60, stopped as the phase ends\n\
                PHASE:       work, as long as its work takes, 20s at most\n             true, 20s at most\n\
                READINGS:    worst\nONE RUN:     11s at least, 31s at most\nONE DRAW:    14s at least, 34s at most\n";
    assert!(said.contains(cell), "{said}");
    // One boot a cell of the matrix, each the one arm's pass: A draw and
    // three timed runs, beside the bound the ticket gives a cell.
    let boots = "BOOTS\n\
                 KERNEL  SCHEDULER  PRIMED  DRAWS  TIMED      AT LEAST       AT MOST         BOUND\n\
                 stock   eevdf           0      1      3           47s        2m 07s       30m 00s\n\
                 stock   new             0      1      3           47s        2m 07s       30m 00s\n\
                 ALL                     0      2      6        1m 34s        4m 14s    1h 00m 00s\n\n\
                 NOT COUNTED: a guest's boot and its power-off,\n";
    assert!(said.contains(boots), "{said}");
    assert!(!said.contains("PAST BOUND:") && !said.contains("COUNTERS:"), "{said}");
    // As one document the same run, its lengths in seconds.
    let out = prism(&[&run[..], &["--plan", "--json"]].concat());
    let doc = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{doc}{}", text(&out.stderr));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    assert_eq!(doc.lines().count(), 1, "{doc}");
    assert!(doc.starts_with("{\"bench\":\"t\",\"command\":\"prism vm run "), "{doc}");
    let machine = "\"ticket\":\"prism-cli/plan#1\",\"kernels\":[\"stock\"],\"schedulers\":[\"eevdf\",\"new\"],\
                   \"machine\":{\"cpus\":4,\"online\":4,\"sockets\":2,\"cores\":1,\"threads\":2,\"numa\":1,\"mem\":\"4G\"},\
                   \"iterations\":3,\"draws\":true,\"probes\":[\"storm\"],";
    assert!(doc.contains(machine), "{doc}");
    let rows = "\"boots\":[{\"kernel\":\"stock\",\"scheduler\":\"eevdf\",\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":47,\"most_s\":127,\"bound_s\":1800},\
                {\"kernel\":\"stock\",\"scheduler\":\"new\",\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":47,\"most_s\":127,\"bound_s\":1800}],\
                \"least_s\":94,\"most_s\":254,\"bound_s\":3600,\"not_counted\":[";
    assert!(doc.contains(rows), "{doc}");
    assert!(doc.contains("\"at\":[{\"cores\":4,\"not_run\":null,\"no_draw\":null,\"run\":{\"least_s\":11,\"most_s\":31},\"draw\":{\"least_s\":14,\"most_s\":34}}]"), "{doc}");

    // A pass runs on the CPUs the narrow phase leaves online, and one that
    // may outlast the cell's bound is said to: It would be stopped unread.
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--iterations", "3", "--smp", "4", "--phases", "narrow,attach,detach,widen", "--timeout", "48", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("MACHINE:     4 CPUs, 1 socket of 2 cores of 2 threads, 1 NUMA node, 4G of memory; 2 online for the pass, as the narrow phase leaves them\n"), "{said}");
    assert!(said.contains("stock   eevdf           0      1      3           47s        2m 07s           48s\n"), "{said}");
    let past = "\nPAST BOUND:  one boot's pass may last 2m 07s, and one still running at 48s is stopped with nothing of it read:\n             --timeout SECS raises the bound\n";
    assert!(said.contains(past), "{said}");

    // A ticket's own [bench] table plans as the command line's does: A cell
    // that is its draw alone times nothing, and one no guest can run is said
    // with why.
    let (own, _, _) = bench_ticket("plan-own", "\"attach\", \"bench\", \"detach\"", "[bench]\nname = \"@DRAWN@\"\n");
    let out = prism(&["vm", "run", &own, "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("MACHINE:     8 CPUs, 1 socket of 4 cores of 2 threads, 1 NUMA node, 4G of memory\nITERATIONS:  1\n"), "{said}");
    assert!(said.contains("CELL:        drawn (DRAWN), its recorded draw alone\n") && said.contains("\nAT 8 CORES:  not run: no --cmd given\n"), "{said}");
    assert!(said.contains("stock   eevdf           0      1      0            3s           23s       30m 00s\n"), "{said}");
    // One of PRISM's own benches is named as prism bench names it, and
    // counters a cell asks for are said to go unread.
    let out = prism(&["vm", "run", &ticket, "--bench", "fork_thread", "--cells", "thread_g24", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("\nCOUNTERS:    not read in a guest: A reading over one is missing there\n"), "{said}");

    // show prints the ticket as the command line leaves it: The bench in the
    // load phases' place, and its sockets.
    let out = prism(&["vm", "show", &ticket, "--bench", &planned, "--cells", "timed", "--iterations", "3", "--probes", "storm", "--maps", "knobs.slice_ns,ring", "--sockets", "2", "--smp", "4"]);
    let shown = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(shown.contains("\nsmp = 4\nthreads = 2\nsockets = 2\nnuma = 1\n") && shown.contains("\nphases = [\"attach\", \"bench\"]\n"), "{shown}");
    let table = format!("\n[bench]\nname = \"{planned}\"\ncells = [\"timed\"]\niterations = 3\nprobes = [\"storm\"]\nmaps = [\"knobs.slice_ns\", \"ring\"]\ntrace = true\n\n[[kernel]]\n");
    assert!(shown.contains(&table), "{shown}");
    // The plan says the fields each run of the cell reads in its guest.
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--maps", "knobs.slice_ns,ring", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("READINGS:    worst\nMAPS:        knobs.slice_ns, ring\nONE RUN:"), "{said}");
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--maps", "ring", "--plan", "--json"]);
    assert!(text(&out.stdout).contains("\"probes\":[],\"maps\":[\"ring\"],\"cells\":[{"), "{}", text(&out.stdout));
    let out = prism(&["vm", "show", &ticket]);
    assert!(out.status.success() && !text(&out.stdout).contains("[bench]") && !text(&out.stdout).contains("sockets"), "{}", text(&out.stdout));

    // A bench no guest's pass can make is refused with the plan unsaid.
    let cases: [(&[&str], &str); 15] = [
        (&[], "--plan says the run a ticket's bench would make, and this ticket names none: Add --bench NAME"),
        (&["--cells", "timed"], "--cells goes with a ticket's bench, and this ticket names none: Add --bench NAME"),
        (&["--maps", "ring"], "--maps goes with a ticket's bench, and this ticket names none: Add --bench NAME"),
        (&["--bench", &planned, "--maps", "knobs.slice-ns"], "--maps: 'knobs.slice-ns': a map's field is MAP or MAP.FIELD, as the scheduler's source names them"),
        (&["--bench", &planned, "--cells", "nope"], "--cells: t has no cell nope (timed)"),
        (&["--bench", &planned, "--reps", "2"], "a ticket's bench runs every iteration of a cell in one boot, and run.reps is 2: Give the runs as bench.iterations"),
        (&["--bench", &planned, "--iterations", "3", "--timeout", "47"], "one boot's pass of t lasts 47s at least, and a cell's bound is 47s, its boot included: Raise --timeout"),
        (&["--bench", &planned, "--probes", "kicks"], "--probes: no probe set kicks: storm, resched, dsq, placed"),
        (&["--bench", &planned, "--no-trace", "--probes", "dsq"], "bench.probes arms the recorded draws, which trace = false takes away"),
        (&["--bench", &drawn, "--cells", "drawn", "--iterations", "25"], "d would record 25 draws in one boot, and a guest has ports for 24: Name fewer cells or iterations"),
        (&["--bench", &drawn, "--cells", "drawn", "--no-trace"], "every cell of the run runs as its recorded draw alone, which --no-trace takes away"),
        (&["--bench", &drawn, "--cells", "built"], "no cell of the run runs in a guest of 8 CPUs: built is not run, no --cmd given"),
        (&["--bench", "nosuch"], "no bench nosuch: scale, media, "),
        (&["--bench", "media"], "media opens and closes with a calibration under EEVDF, which a pass in a guest does not: It runs on the box"),
        (&["--bench", &planned, "--sockets", "3", "--smp", "4"], "run.smp 4 is not a multiple of sockets*threads = 6"),
    ];
    for (words, says) in cases {
        let out = prism(&[&["vm", "run", &ticket], words, &["--plan"]].concat());
        assert_eq!(out.status.code(), Some(2), "{words:?}: {}", text(&out.stdout));
        assert!(text(&out.stderr).contains(&format!("[ERROR]  {says}")), "{words:?}: {}", text(&out.stderr));
        assert!(out.stdout.is_empty(), "{words:?}: the refusal leaves stdout to the plan");
    }
    // check, build and run refuse the same bench ahead of what they build.
    for form in ["check", "build", "run"] {
        let out = prism(&["vm", form, &ticket, "--bench", &drawn, "--cells", "built"]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{form}: {said}");
        assert!(said.contains("[ERROR]  no cell of the run runs in a guest of 8 CPUs: built is not run, no --cmd given\n") && !said.contains("LACK: "), "{form}: {said}");
    }
    // One that can is said beside its ticket, before the box is held to it.
    let out = prism(&["vm", "check", &ticket, "--bench", &planned, "--iterations", "3"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    let at = |line: &str| said.find(line);
    let (named, bench, lack) = (at("[INFO]   TICKET: prism-cli/plan#1, 1 kernels by 2 schedulers, 2 cells of 1 reps\n"), at("[INFO]   BENCH: t, cells timed, 3 iterations, 1 draw recorded a boot\n"), at("[ERROR]  LACK: "));
    assert!(named.is_some() && named < bench && bench < lack, "{said}");

    // The plan is a run's, and takes none of a run's own options.
    let cases: [(&[&str], &str); 5] = [
        (&["vm", "show", &ticket, "--plan"], "--plan goes with run, not show"),
        (&["vm", "check", &ticket, "--bench", &planned, "--plan"], "--plan goes with run, not check"),
        (&["vm", "run", &ticket, "--bench", &planned, "--plan", "--keep-build"], "--plan runs nothing, and --keep-build is a run's"),
        (&["vm", "run", &ticket, "--bench", &planned, "--plan", "--job", "x"], "--plan runs nothing, and --job is a run's"),
        (&["vm", "run", &ticket, "--sockets", "many"], "--sockets many: a whole number"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}\n\nusage: prism vm FORM")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

/// The value of `key` in a document PRISM printed, where it is a string.
fn json_text(doc: &str, key: &str) -> String {
    let after = doc.split_once(&format!("\"{key}\":\"")).unwrap_or_else(|| panic!("{key} in {doc}")).1;
    after.split_once('"').expect("the value's end").0.to_string()
}

/// A case's folder in the invoking user's cache, which goes however the
/// case ends.
struct Leaves(PathBuf);

impl Drop for Leaves {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn vm_report_judges_a_tickets_recorded_runs_and_answers_as_one_document() {
    let ticket = ticket_file("report");
    // A ticket's runs and reports are kept in the invoking user's own
    // cache, under the ticket's id: The case's own is all it touches there.
    let found = prism(&["vm", "report", &ticket, "--json"]);
    assert!(!found.stdout.is_empty(), "the report's document: {}", text(&found.stderr));
    let home = Path::new(&json_text(&text(&found.stdout), "report")).parent().expect("the ticket's folder").to_path_buf();
    assert!(home.ends_with(".cache/prism/vm-matrix/tickets/prism-cli-report-1"), "{}", home.display());
    let _leaves = Leaves(home.clone());
    let _ = fs::remove_dir_all(&home);
    let (report, summary) = (home.join("report.txt"), home.join("summary.md"));

    // Nothing run: Each cell says so, and the matrix is no match.
    let out = prism(&["vm", "report", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   TICKET: prism-cli/report#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n"), "{said}");
    let shown = format!("\nvm-matrix report for prism-cli/report#1\nsource: {ticket}\ngenerated: ");
    assert!(said.contains(&shown) && said.contains("\nresult: 0 MATCH, 0 MISMATCH, 0 INCOMPLETE, 1 NOT RUN of 1 cells\n\nMATRIX\n"), "{said}");
    assert!(said.contains("\n  stock   eevdf      NOT RUN  0/0   -       -         -       -       -       no run recorded\n"), "{said}");
    assert!(said.contains(&format!("[INFO]   REPORT: {}\n", report.display())) && said.contains(&format!("[INFO]   SUMMARY: {}\n", summary.display())), "{said}");
    assert!(fs::read_to_string(&report).unwrap().contains("CELL stock x eevdf\n  verdict: NOT RUN\n") && summary.is_file());

    // With --json the log is stderr's and stdout is the one document.
    let out = prism(&["vm", "report", "--json", &ticket]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("[INFO]   REPORT: "), "{}", text(&out.stderr));
    let unrun = format!(
        "{{\"ticket\":\"prism-cli/report#1\",\"source\":\"{ticket}\",\"cells\":[{{\"kernel\":\"stock\",\"scheduler\":\"eevdf\",\"verdict\":\"NOT RUN\",\"reps\":\"0/0\",\"reaped\":null,\
         \"veristat\":\"-\",\"attach\":\"-\",\"phases\":\"-\",\"detach\":\"-\",\"notes\":\"no run recorded\",\"dir\":null,\"programs\":[]}}],\"unrun\":0,\"report\":\"{}\",\"summary\":\"{}\",\"bench\":null,\"held\":false}}\n",
        report.display(),
        summary.display()
    );
    assert_eq!(text(&out.stdout), unrun);

    // A run as a boot leaves it, ending as the ticket expects: The cell is
    // a match, and so is the matrix.
    let run = home.join("runs/stock__eevdf/20261222-010000Z-rep0");
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("cell.json"), "{\"ticket\":\"prism-cli/report#1\",\"kernel\":\"stock\",\"scheduler\":\"eevdf\",\"rep\":0,\"reason\":\"clean-exit\",\"seconds\":12.5,\"kernel_identity\":{},\"scheduler_identity\":{}}").unwrap();
    fs::write(run.join("results.bin"), "@@KV uname.release=7.3.9-test\n@@KV phase.attach.result=skip\n@@END\n").unwrap();
    let out = prism(&["vm", "report", &ticket, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let matched = unrun
        .replace("\"verdict\":\"NOT RUN\",\"reps\":\"0/0\",\"reaped\":null,", "\"verdict\":\"MATCH\",\"reps\":\"1/1\",\"reaped\":\"clean-exit\",")
        .replace("\"veristat\":\"-\",\"attach\":\"-\",\"phases\":\"-\",", "\"veristat\":\"absent\",\"attach\":\"skip\",\"phases\":\"none run\",")
        .replace("\"notes\":\"no run recorded\",\"dir\":null,", &format!("\"notes\":\"\",\"dir\":\"{}\",", run.display()))
        .replace("\"held\":false", "\"held\":true");
    assert_eq!(text(&out.stdout), matched);

    // A narrowed matrix's report is named for what it was narrowed to, and
    // the whole matrix's is left as it was written.
    let whole = fs::read_to_string(&report).unwrap();
    let out = prism(&["vm", "report", &ticket, "--only-scheduler", "eevdf"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    let narrowed = home.join("report-all__eevdf.txt");
    assert!(said.contains(&format!("[INFO]   REPORT: {}\n", narrowed.display())) && said.contains(&format!("[INFO]   SUMMARY: {}\n", home.join("summary-all__eevdf.md").display())), "{said}");
    assert!(said.contains("\nnarrowed: kernels all and schedulers eevdf\n") && said.contains("\nresult: 1 MATCH, 0 MISMATCH, 0 INCOMPLETE, 0 NOT RUN of 1 cells\n"), "{said}");
    assert!(fs::read_to_string(&narrowed).unwrap().contains("\nnarrowed: kernels all and schedulers eevdf\n"));
    assert_eq!(fs::read_to_string(&report).unwrap(), whole);
    let out = prism(&["vm", "report", &ticket, "--only-kernel", "nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("[ERROR]  --only-kernel: unknown labels ['nope']; known: stock\n"), "{}", text(&out.stdout));
}

/// The two made sets and what montauk's comparison answered over them, kept
/// with the capture lane's tests.
fn made() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../lanes/capture/tests/fixtures/compare")
}

/// A PATH for prism compare: A montauk that answers the file `rows`, and
/// the sublimation the tests' own PATH finds.
fn compare_path(name: &str, rows: &Path) -> PathBuf {
    let dir = path_dir(name);
    program(&dir.join("montauk"), &format!("#!/bin/sh\nwhile IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\"; done < '{}'\n", rows.display()));
    let sublimation = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("sublimation"))
        .find(|p| p.is_file())
        .expect("sublimation is on PATH");
    let link = dir.join("sublimation");
    let _ = fs::remove_file(&link);
    symlink(sublimation, &link).expect("sublimation");
    dir
}

/// A pass's rounds are read from its folder as the pass reads them at its
/// end: Here one stopped after two of its rounds, over rows montauk would
/// answer for their two proms.
#[test]
fn compare_reads_the_rounds_a_pass_finished_from_its_folder() {
    let dir = path_dir("rounds");
    let pass = dir.join("pass");
    fs::create_dir_all(&pass).expect("the pass's folder");
    let prom = |k: usize| dir.join(format!("prism-media-{k}.prom")).display().to_string();
    let row = |metric: &str, arm: &str, k: usize, value: f64| {
        format!(
            "{{\"metric\":\"{metric}\",\"labels\":{{\"cell\":\"game\",\"scheduler\":\"scx_x ({arm})\"}},\"capture\":\"prism-media-{k}\",\"version\":\"unknown\",\"commit\":\"unknown\",\"kind\":\"gauge\",\"value\":{value},\"scrapes\":1,\"file\":\"{}\"}}",
            prom(k)
        )
    };
    // The arm b reads above a in the first round and below it in the
    // second. What an iteration keeps of its recordings is no reading.
    let rows = [
        row("prism_media_fps", "a", 1, 400.0),
        row("prism_media_fps", "b", 1, 410.0),
        row("prism_media_fps", "b", 2, 401.0),
        row("prism_media_fps", "a", 2, 405.0),
        row("prism_media_served", "a", 1, 1.0),
        row("prism_media_served", "b", 1, 2.0),
        row("prism_arm", "a", 1, 1.0),
        row("prism_arm", "b", 1, 1.0),
    ];
    let answer = dir.join("rows.json");
    fs::write(&answer, format!("{{\"schema_version\":1,\"rows\":[{}]}}\n", rows.join(","))).expect("the rows");
    let round = |k: usize, order: &str| format!("{{\"round\":{k},\"order\":[{order}],\"prom\":\"{}\"}}", prom(k));
    let manifest = format!(
        "{{\"bench\":\"media\",\"arms\":[\"scx_x (a)\",\"scx_x (b)\"],\"rounds\":[{},{}],\"kept\":[\"prism_media_counted\",\"prism_media_served\"],\"completeness\":null,\"captured\":[]}}\n",
        round(1, "\"scx_x (a)\",\"scx_x (b)\""),
        round(2, "\"scx_x (b)\",\"scx_x (a)\"")
    );
    fs::write(pass.join("manifest.json"), manifest).expect("the manifest");
    let path = compare_path("rounds", &answer);
    let folder = pass.display().to_string();
    let out = prism_on(&path, &["compare", "--rounds", &folder]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    assert!(
        said.starts_with(
            "PRISM ROUNDS media\narms: scx_x (a), scx_x (b)\nrounds: 2\n\n  round 1: scx_x (a) then scx_x (b): prism-media-1.prom\n  round 2: scx_x (b) then scx_x (a): prism-media-2.prom\n\nPOOLED  (the pass's 2 proms and no others)\n"
        ),
        "{said}"
    );
    assert!(said.contains("PAIRED BY ROUND  (2 rounds, each read against itself)"), "{said}");
    // b above a once and below it once.
    let counted = "    ABOVE BELOW LEVEL  LOST WITHHELD  ROW\n        1     1     0     0        0  prism_media_fps  [cell=game commit=unknown version=unknown]\n";
    assert!(said.ends_with(counted), "{said}");
    assert!(!said.contains("served"), "{said}");
    assert!(!said.contains("prism_arm"), "an arm's build is no reading: {said}");
    assert_eq!(fs::read_to_string(pass.join("report.txt")).expect("the read is kept"), said);
    assert_eq!(fs::read_to_string(pass.join("pairs.txt")).unwrap(), "0 400 410\n0 405 401\n");
    assert!(fs::read_to_string(pass.join("pooled.json")).unwrap().starts_with("{\"schema_version\":1,\"compare\":{\"files\":2,\"by\":\"scheduler\","));

    let out = prism_on(&path, &["compare", "--rounds", &folder, "--by", "version"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism compare: --rounds reads a pass as the pass reads itself, and takes no --by beside it\n"), "{}", text(&out.stderr));
    let empty = dir.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let out = prism_on(&path, &["compare", "--rounds", &empty.display().to_string()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  {}/manifest.json: No such file or directory", empty.display())), "{}", text(&out.stderr));
}

#[test]
fn vm_report_compares_a_kernels_schedulers_on_the_recordings_their_runs_left() {
    // One kernel under two schedulers, four reps each over one load phase.
    let dir = path_dir("vm-across");
    let image = dir.join("vmlinuz");
    fs::write(&image, "an image no boot reads\n").expect("the kernel's image");
    let ticket = dir.join("ticket.toml");
    let text_of = format!(
        "[ticket]\nid = \"prism-cli/across#1\"\n[run]\nreps = 4\nphases = [\"attach\", \"strand\"]\n[[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{}\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n[[scheduler]]\nlabel = \"fair\"\nkind = \"none\"\n\
         [[expect]]\nkernels = [\"*\"]\nschedulers = [\"eevdf\", \"fair\"]\nattach = \"skip\"\nphases = \"ok\"\n",
        image.display()
    );
    fs::write(&ticket, text_of).expect("the ticket's file");
    let ticket = ticket.to_str().expect("a UTF-8 path");
    let found = prism(&["vm", "report", ticket, "--json"]);
    assert!(!found.stdout.is_empty(), "the report's document: {}", text(&found.stderr));
    let home = Path::new(&json_text(&text(&found.stdout), "report")).parent().expect("the ticket's folder").to_path_buf();
    assert!(home.ends_with(".cache/prism/vm-matrix/tickets/prism-cli-across-1"), "{}", home.display());
    let _leaves = Leaves(home.clone());
    let _ = fs::remove_dir_all(&home);

    // Each run as a boot leaves it, its recording among the files it sent,
    // and montauk's rows over them: A counter the two schedulers stand apart
    // on, a gauge they share, a gauge one of them alone holds and a process
    // each boot gave a pid of its own.
    let mut rows = Vec::new();
    for (s, (scheduler, shared)) in [("eevdf", [10.0, 13.0, 11.0, 14.0]), ("fair", [12.0, 10.5, 13.5, 11.5])].into_iter().enumerate() {
        for (rep, busy) in shared.into_iter().enumerate() {
            let run = home.join(format!("runs/stock__{scheduler}/20261222-010{rep}00Z-rep{rep}"));
            fs::create_dir_all(run.join("files")).unwrap();
            let cell = format!("{{\"ticket\":\"prism-cli/across#1\",\"kernel\":\"stock\",\"scheduler\":\"{scheduler}\",\"rep\":{rep},\"reason\":\"clean-exit\",\"seconds\":12.5,\"kernel_identity\":{{}},\"scheduler_identity\":{{}}}}");
            fs::write(run.join("cell.json"), cell).unwrap();
            fs::write(run.join("results.bin"), "@@KV uname.release=7.3.9-test\n@@KV phase.attach.result=skip\n@@KV phase.strand.result=ok\n@@END\n").unwrap();
            fs::write(run.join("spec.toml"), "[run]\nphases = [\"attach\", \"strand\"]\n").unwrap();
            let prom = run.join("files/montauk_2026-12-22_01.prom");
            fs::write(&prom, "# montauk_run\n").unwrap();
            let row = |metric: &str, labels: &str, kind: &str, value: f64| {
                format!(
                    "{{\"metric\":\"{metric}\",\"labels\":{{{labels}}},\"capture\":\"{scheduler}-{rep}\",\"version\":\"9.1.0\",\"commit\":\"abc\",\"kind\":\"{kind}\",\"value\":{value},\"scrapes\":30,\"file\":\"{}\"}}",
                    prom.display()
                )
            };
            rows.push(row("montauk_ctx_switches_total", "", "counter", (100 * (s + 1) + rep) as f64));
            rows.push(row("montauk_cpu_busy_ratio", "\"core\":\"0\"", "gauge", busy));
            if s == 0 {
                rows.push(row("montauk_swap_used_bytes", "", "gauge", 3.0));
            }
            rows.push(row("montauk_proc_cpu_seconds_total", &format!("\"cmd\":\"load\",\"pid\":\"{}\"", 77 + 4 * s), "counter", 3.0 + rep as f64));
        }
    }
    let answered = dir.join("rows.json");
    fs::write(&answered, format!("{{\"rows\":[{}]}}\n", rows.join(","))).unwrap();
    let path = compare_path("vm-across-path", &answered);

    // The report compares the two, a group a scheduler and a run a rep,
    // leaves out the series a pid keys and keeps the whole comparison
    // beside it.
    let out = prism_on(&path, &["vm", "report", ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    let whole = home.join("compare-stock.json");
    assert!(said.contains(&format!("[INFO]   COMPARED: {}\n", whole.display())) && said.contains("\nresult: 2 MATCH, 0 MISMATCH, 0 INCOMPLETE, 0 NOT RUN of 2 cells\n"), "{said}");
    let report = fs::read_to_string(home.join("report.txt")).unwrap();
    let section = format!(
        "\nSCHEDULERS COMPARED\n\
         \x20 prism compare by group of each kernel's cells whose load phases ran, over the recording\n\
         \x20 each guest's montauk kept, a group a scheduler and a run a rep; pairs at perm p < 0.05\n\
         \x20 a series a pid or a tid keys is left out, a boot's pids naming other processes in the next\n\
         \x20 stock: eevdf (4 runs), fair (4 runs); 2 of 3 series across 3 metrics compared, 1 of 2 pairs under p 0.05 (about 0.1 expected by chance alone)\n\
         \x20   left out: 2 series a pid or a tid keys\n\
         \x20   whole: {}\n\
         \x20   metric                      pair           mean a  mean b  cliff  magnitude  perm p\n\
         \x20   montauk_ctx_switches_total  eevdf vs fair  101.5   201.5   -1.00  large      0.0286\n\
         \nCELL stock x eevdf\n",
        whole.display()
    );
    assert!(report.contains(&section), "{report}");
    let summary = fs::read_to_string(home.join("summary.md")).unwrap();
    let tail = "\n\n#### Schedulers compared\n\n**stock** (eevdf 4 runs, fair 4 runs): 1 of 2 pairs under permutation p 0.05, about 0.1 expected by chance alone. Left out: 2 series a pid or a tid keys.\n\n\
                | metric | pair | mean a | mean b | cliff | magnitude | perm p |\n|---|---|---|---|---|---|---|\n\
                | montauk_ctx_switches_total | eevdf vs fair | 101.5 | 201.5 | -1.00 | large | 0.0286 |\n";
    assert!(summary.ends_with(tail), "{summary}");
    let kept = fs::read_to_string(&whole).unwrap();
    assert!(kept.starts_with(r#"{"schema_version":1,"compare":{"files":8,"by":"group","better":"lower","pairs":"all","seed":1729,"skipped":0,"warnings":[],"#), "{kept}");
    assert!(kept.contains(r#"{"metric":"montauk_cpu_busy_ratio","cells":[{"cell":"core=0","labels":{"core":"0"},"groups":[{"group":"eevdf","n":4,"#), "montauk's version and commit stay out of a cell: {kept}");
    assert!(!kept.contains("montauk_proc_cpu_seconds_total"), "a series a pid keys is in no cell: {kept}");

    // One scheduler alone is no comparison, and its report leaves the whole
    // matrix's comparison as it was kept.
    let out = prism_on(&path, &["vm", "report", ticket, "--only-scheduler", "fair"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(!fs::read_to_string(home.join("report-all__fair.txt")).unwrap().contains("SCHEDULERS COMPARED"));
    assert!(!home.join("compare-stock-all__fair.json").exists() && fs::read_to_string(&whole).unwrap() == kept);

    // Without montauk the report is written all the same, and says what
    // kept the schedulers from being compared.
    let out = prism(&["vm", "report", ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("[WARN]   stock: its schedulers are not compared: montauk is not on PATH\n"), "{said}");
    let report = fs::read_to_string(home.join("report.txt")).unwrap();
    assert!(report.contains("\n  stock: eevdf (4 runs), fair (4 runs); not compared: montauk is not on PATH\n\nCELL stock x eevdf\n"), "{report}");
    assert!(fs::read_to_string(home.join("summary.md")).unwrap().ends_with("\n\n#### Schedulers compared\n\n**stock** (eevdf 4 runs, fair 4 runs): not compared: montauk is not on PATH.\n"));
}

#[test]
fn compare_answers_runs_as_text_and_as_one_document_on_stdout_alone() {
    let path = compare_path("compare-big", &made().join("big.rows.json"));
    let set = made().join("big");
    let set = set.to_str().unwrap();
    let out = prism_on(&path, &["compare", set, "--pairs", "all"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let answered = fs::read_to_string(made().join("answers/syn-big.scheduler.all.txt")).unwrap();
    assert_eq!(text(&out.stdout), answered, "what montauk's comparison answered over the same runs");
    assert!(text(&out.stderr).contains("[INFO]   12 file(s) by scheduler, lower the better"), "{}", text(&out.stderr));
    let out = prism_on(&path, &["compare", "--json", "--seed=2501", "--higher-better", set]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc = text(&out.stdout);
    assert_eq!(doc.lines().count(), 1, "one document: {doc}");
    let head = concat!(
        r#"{"schema_version":1,"compare":{"files":12,"by":"scheduler","better":"higher","pairs":"all","seed":2501,"skipped":0,"warnings":[],"#,
        r#""metrics":[{"metric":"syn_wait_us","cells":[{"cell":"cell=heavy commit=unknown version=unknown","#,
        r#""labels":{"cell":"heavy","commit":"unknown","version":"unknown"},"groups":[{"group":"eevdf","n":12,"mean":97.25,"#
    );
    assert!(doc.starts_with(head), "{doc}");
    assert!(doc.contains(r#""rank":null,"compared":true,"pairs":[{"a":"eevdf","b":"other (bpf)","cliff":-0.5972222222222222,"magnitude":"large","#), "{doc}");
    assert!(doc.trim_end().ends_with(r#""games_howell":null}]}]}}"#), "{doc}");
    let out = prism_on(&path, &["compare", set, "--drop-label", "cell"]);
    assert_eq!(out.status.code(), Some(2), "a run that would count twice is refused as asked wrong");
    assert!(text(&out.stderr).contains("holds two rows of one run under scheduler eevdf"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
    let out = prism_on(&path, &["compare", set, "--by", "backend"]);
    assert_eq!(out.status.code(), Some(1), "no series carries the axis, so nothing is answered");
    let log = text(&out.stderr);
    assert!(log.contains("48 series left out: no backend on them") && log.contains("[WARN]   no row to compare by backend"), "{log}");
    assert!(out.stdout.is_empty());
}

/// Each arm's build is a sample of a run's prom and no reading of it: A
/// comparison reads none along any axis, where its labels would stand each
/// arm's in a cell of its own.
#[test]
fn compare_reads_no_arm_s_build_along_any_axis() {
    let dir = path_dir("compare-build");
    let prom = |k: usize| dir.join(format!("run-{k}.prom"));
    let row = |metric: &str, labels: &str, k: usize, value: f64| {
        format!(
            "{{\"metric\":\"{metric}\",\"labels\":{{{labels}}},\"capture\":\"run-{k}\",\"version\":\"{k}.0.0\",\"commit\":\"c{k}\",\"kind\":\"gauge\",\"value\":{value},\"scrapes\":1,\"file\":\"{}\"}}",
            prom(k).display()
        )
    };
    let mut rows = Vec::new();
    for k in [1, 2] {
        fs::write(prom(k), "").expect("a prom to name");
        for (arm, value) in [("old", 10.0), ("new", 12.0)] {
            rows.push(row("prism_t_wait", &format!("\"cell\":\"c\",\"scheduler\":\"s ({arm})\""), k, value + k as f64));
            rows.push(row("prism_arm", &format!("\"scheduler\":\"s ({arm})\",\"binary\":\"{arm}{k}\""), k, 1.0));
        }
    }
    let answer = dir.join("rows.json");
    fs::write(&answer, format!("{{\"schema_version\":1,\"rows\":[{}]}}\n", rows.join(","))).expect("the rows");
    let path = compare_path("compare-build", &answer);
    let (one, two) = (prom(1).display().to_string(), prom(2).display().to_string());
    for axis in ["scheduler", "version", "capture"] {
        let out = prism_on(&path, &["compare", "--by", axis, &one, &two]);
        let (said, log) = (text(&out.stdout), text(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{axis}: {log}");
        assert!(said.contains("METRIC prism_t_wait") && !said.contains("prism_arm"), "{axis}: {said}");
        assert!(!log.contains("binary"), "{axis}: {log}");
    }
}

#[test]
fn compare_scans_a_trajectory_along_the_versions() {
    let path = compare_path("compare-traj", &made().join("traj.rows.json"));
    let set = made().join("traj");
    let set = set.to_str().unwrap();
    let out = prism_on(&path, &["compare", "--by", "version", "--trajectory", "--perms", "1999", set]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), fs::read_to_string(made().join("answers/syn-traj.trajectory.perms1999.txt")).unwrap());
    assert!(text(&out.stderr).contains("[INFO]   36 file(s) by version, scanned along it"), "{}", text(&out.stderr));
    let out = prism_on(&path, &["compare", "--by", "version", "--trajectory", "--json", set]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc = text(&out.stdout);
    assert!(doc.starts_with(r#"{"schema_version":1,"trajectory":{"files":36,"by":"version","seed":1729,"skipped":0,"metrics":[{"metric":"syn_latency_us","#), "{doc}");
    assert!(doc.contains(r#""top":[{"cell":"cell=a","labels":{"cell":"a"},"cliff":-1}"#), "{doc}");
    let out = prism_on(&path, &["compare", "--by", "version", "--trajectory", "--drop-label", "cell", set]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("holds two rows of one run under version 1.0.0"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
}

#[test]
fn compare_refuses_a_usage_error_with_its_own_usage() {
    let cases: [(&[&str], &str); 11] = [
        (&["compare"], "no PATH given"),
        (&["compare", "--by", "version", "--group", "a=x"], "--by and --group are two axes: give one"),
        (&["compare", "--group", "a", "x"], "--group a: write NAME=PATH"),
        (&["compare", "--group", "a=x", "y"], "--group names every file read, and y is in no group"),
        (&["compare", "x", "--pairs", "some"], "--pairs some: all, adjacent or vs-best"),
        (&["compare", "x", "--perms", "99"], "--perms, --alpha and --min-effect are --trajectory's"),
        (&["compare", "x", "--trajectory", "--pairs", "all"], "--pairs compares groups and --trajectory scans along them: give one"),
        (&["compare", "x", "--seed", "-1"], "--seed -1: a whole number"),
        (&["compare", "x", "--trajectory", "--alpha", "2"], "--alpha 2: a number between 0 and 1"),
        (&["compare", "x", "--metric"], "--metric takes a value"),
        (&["compare", "x", "--nope"], "unknown option --nope"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism compare: {says}\n\nusage: prism compare [OPTIONS] [PATH...]")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = prism(&["compare", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("usage: prism compare [OPTIONS] [PATH...]"), "{}", text(&out.stdout));
    let out = prism(&["--json", "compare", "x"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: compare comes first and its options after it, as in prism compare --json PATH"), "{}", text(&out.stderr));
}

#[test]
fn compare_without_montauk_or_without_a_path_it_names_is_a_setup_error() {
    let out = prism(&["compare", "/nowhere/run.prom"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  prism compare reads montauk's rows, and montauk is not on PATH"), "{}", text(&out.stderr));
    let path = compare_path("compare-setup", &made().join("big.rows.json"));
    let out = prism_on(&path, &["compare", "/nowhere/run.prom"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  /nowhere/run.prom: no such file or directory"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
}

/// A PATH of `case`'s own for prism old: The box's own git and nothing
/// beside it.
fn old_path(case: &str) -> PathBuf {
    let dir = path_dir(&format!("{case}-path"));
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|dir| dir.join("git")).find(|p| p.is_file()).expect("git is on PATH");
    let link = dir.join("git");
    let _ = fs::remove_file(&link);
    symlink(git, &link).expect("git");
    dir
}

/// A project of a case's own, named for the case's process so its old tree
/// and its kept builds are no one else's: Its folder, where its old tree
/// stands and where its builds are kept. All three go with the case.
struct Project {
    folder: PathBuf,
    at: PathBuf,
    kept: PathBuf,
}

impl Project {
    /// One file committed, one new since and one git ignores.
    fn new(case: &str) -> Project {
        let name = format!("prism-cli-{case}-{}", std::process::id());
        let folder = path_dir(case).join(&name);
        let home = PathBuf::from(std::env::var_os("HOME").expect("the suite's user has a home"));
        let project = Project { folder, at: PathBuf::from(format!("/tmp/{name}-old")), kept: home.join(".cache/prism/old").join(&name) };
        project.clear();
        fs::create_dir_all(project.folder.join("src")).unwrap();
        fs::write(project.folder.join(".gitignore"), "target/\nlocked.lock\n").unwrap();
        fs::write(project.folder.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(project.folder.join("locked.lock"), "locked\n").unwrap();
        git(&project.folder, &["init", "-q"]);
        git(&project.folder, &["add", "-A"]);
        git(&project.folder, &["commit", "-q", "-m", "first"]);
        fs::write(project.folder.join("notes.txt"), "not committed\n").unwrap();
        project
    }

    fn clear(&self) {
        for dir in [&self.folder, &self.at, &self.kept] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    fn folder(&self) -> &str {
        self.folder.to_str().unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The digest on the TREE line of what a make logged.
fn tree_of(log: &str) -> String {
    let line = log.lines().find_map(|l| l.split_once("TREE: ")).expect("a TREE line").1;
    line.split(' ').next().unwrap_or_default().to_string()
}

#[test]
fn old_makes_a_projects_one_old_tree_and_shows_it() {
    as_a_user();
    let path = old_path("old-make");
    let p = Project::new("old-make");
    let out = prism_on(&path, &["old", "make", "--with", "locked.lock", p.folder()]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert!(out.stdout.is_empty());
    assert!(log.contains(&format!("[INFO]   OLD: {}", p.at.display())), "{log}");
    let tree = tree_of(&log);
    assert!(tree.len() == 64 && log.contains(&format!("TREE: {tree} (4 files)")), "{log}");
    // The folder as it stands, its work not committed with it, and of what
    // git ignores only the file that was named.
    assert_eq!(fs::read_to_string(p.at.join("src/main.rs")).unwrap(), "fn main() {}\n");
    assert_eq!(fs::read_to_string(p.at.join("notes.txt")).unwrap(), "not committed\n");
    assert_eq!(fs::read_to_string(p.at.join("locked.lock")).unwrap(), "locked\n");
    // One a project: A second is refused, and the first stands as it was.
    let out = prism_on(&path, &["old", "make", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  {} stands already: One old tree a project, and --replace puts this folder in its place", p.at.display())), "{}", text(&out.stderr));
    let out = prism_on(&path, &["old", "show", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let commit = git(&p.folder, &["rev-parse", "HEAD"]);
    let shown = text(&out.stdout);
    let lines: Vec<&str> = shown.lines().collect();
    let name = p.folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(lines.len(), 7, "{shown}");
    assert_eq!(lines[0].split_whitespace().collect::<Vec<_>>(), ["PROJECT:", name]);
    assert_eq!(lines[1].split_whitespace().collect::<Vec<_>>(), ["OLD", "TREE:", p.at.to_str().unwrap()]);
    assert_eq!(lines[2].split_whitespace().collect::<Vec<_>>(), ["TREE:", tree.as_str()]);
    assert_eq!(lines[3].split_whitespace().collect::<Vec<_>>(), ["FROM:", fs::canonicalize(&p.folder).unwrap().to_str().unwrap()]);
    assert!(lines[4].starts_with("MADE:") && lines[4].contains(" 20"), "{shown}");
    assert_eq!(lines[5].split_once(&commit[..12]).map(|(head, rest)| (head.trim(), rest)), Some(("COMMIT:", ", with work not committed")), "{shown}");
    assert!(lines[6].ends_with("4, each as it was copied"), "{shown}");
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc = text(&out.stdout);
    assert_eq!(doc.lines().count(), 1, "one document: {doc}");
    assert!(doc.starts_with(&format!(r#"{{"project":"{name}","old":{{"at":"{}","tree":"{tree}","from":""#, p.at.display())), "{doc}");
    assert!(doc.trim_end().ends_with(&format!(r#""commit":"{commit}","dirty":true,"files":4,"changed":[]}},"kept":[]}}"#)), "{doc}");
    // A project with no old tree says so, and a folder that is no
    // repository has none.
    let none = Project::new("old-none");
    let out = prism_on(&path, &["old", "show", none.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).ends_with(&format!("none stands at {}\n", none.at.display())), "{}", text(&out.stdout));
    fs::remove_dir_all(none.folder.join(".git")).unwrap();
    let out = prism_on(&path, &["old", "make", none.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  git ls-files exited 128: "), "{}", text(&out.stderr));
    assert!(!none.at.exists());
}

#[test]
fn old_builds_a_tree_in_it_replaces_one_only_as_it_was_copied_and_keeps_its_build_by_its_digest() {
    as_a_user();
    let path = old_path("old-replace");
    let p = Project::new("old-replace");
    // The command after -- runs in the tree, and its end is the form's.
    let builds = "/usr/bin/pwd > where.txt; /usr/bin/mkdir -p target/release; /usr/bin/cp src/main.rs target/release/prog";
    let out = prism_on(&path, &["old", "make", p.folder(), "--", "/bin/sh", "-c", builds]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    let first = tree_of(&log);
    assert_eq!(fs::read_to_string(p.at.join("where.txt")).unwrap().trim(), p.at.to_str().unwrap());
    assert!(p.at.join("target/release/prog").exists());
    // What a build left beside the files is the build's, and a file that
    // was copied is no one's to change: The tree is not removed over it.
    fs::write(p.at.join("src/main.rs"), "fn main() { loop {} }\n").unwrap();
    let out = prism_on(&path, &["old", "make", "--replace", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    let said = format!("[ERROR]  {} no longer holds src/main.rs as copied: Nobody edits an old tree, and PRISM removes none that was edited", p.at.display());
    assert!(text(&out.stderr).contains(&said), "{}", text(&out.stderr));
    assert!(p.at.join("where.txt").exists(), "it stands");
    let out = prism_on(&path, &["old", "show", p.folder()]);
    assert!(text(&out.stdout).trim_end().ends_with("3, 1 no longer as copied: src/main.rs"), "{}", text(&out.stdout));
    fs::write(p.at.join("src/main.rs"), "fn main() {}\n").unwrap();
    // Another folder of the project's name does not take its place.
    let other = path_dir("old-replace").join("elsewhere").join(p.folder.file_name().unwrap());
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("theirs.txt"), "theirs\n").unwrap();
    git(&other, &["init", "-q"]);
    let out = prism_on(&path, &["old", "make", "--replace", other.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    let said = format!("is the old tree of {}, not of {}", fs::canonicalize(&p.folder).unwrap().display(), fs::canonicalize(&other).unwrap().display());
    assert!(text(&out.stderr).contains(&said), "{}", text(&out.stderr));
    // A build that fails is the form's failure, with the tree made.
    fs::write(p.folder.join("notes.txt"), "later\n").unwrap();
    let out = prism_on(&path, &["old", "make", "--replace", "--keep", "target/release/prog", p.folder(), "--", "/bin/sh", "-c", "exit 3"]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{log}");
    let second = tree_of(&log);
    assert_ne!(first, second, "the folder changed");
    assert!(log.contains(&format!("[INFO]   KEPT: {}", p.kept.join(&first).display())), "{log}");
    assert!(log.contains("[INFO]   removed the old tree of 20") && log.contains(&format!(", tree {}", &first[..12])), "{log}");
    assert!(!p.at.join("where.txt").exists(), "the tree that stood went whole");
    assert_eq!(fs::read_to_string(p.at.join("notes.txt")).unwrap(), "later\n");
    assert_eq!(fs::read_to_string(p.kept.join(&first).join("prog")).unwrap(), "fn main() {}\n");
    // The build kept is shown under the tree it came from.
    let out = prism_on(&path, &["old", "show", p.folder()]);
    let shown = text(&out.stdout);
    let kept: Vec<&str> = shown.lines().skip_while(|l| !l.is_empty()).collect();
    assert_eq!(kept.len(), 5, "{shown}");
    assert_eq!(kept[1].split_whitespace().collect::<Vec<_>>(), ["KEPT:", first.as_str()]);
    assert_eq!(kept[4].split_whitespace().collect::<Vec<_>>(), ["PROGRAM:", p.kept.join(&first).join("prog").to_str().unwrap()]);
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert!(text(&out.stdout).contains(&format!(r#""programs":["{}"]"#, p.kept.join(&first).join("prog").display())), "{}", text(&out.stdout));
    // Nothing is kept of a tree that holds no such program, and it stands.
    let out = prism_on(&path, &["old", "make", "--replace", "--keep", "target/release/prog", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  --keep target/release/prog: no file of {}, by its path from there", p.at.display())), "{}", text(&out.stderr));
    assert!(p.at.join("notes.txt").exists());
    // A tree with no record of PRISM's is one PRISM did not make: Shown as
    // that with the builds kept beside it, and no make takes its place.
    let record = fs::read(p.at.join(".prism-old")).unwrap();
    fs::remove_file(p.at.join(".prism-old")).unwrap();
    let out = prism_on(&path, &["old", "show", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines[1].split_once(':').map(|(label, said)| (label, said.trim())), Some(("OLD TREE", format!("{}, which PRISM did not make", p.at.display()).as_str())), "{shown}");
    assert!(lines[2].is_empty() && lines[3].starts_with("KEPT:") && lines.len() == 7, "{shown}");
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!(r#""old":{{"at":"{}","tree":null}},"kept":[{{"at":""#, p.at.display())), "{}", text(&out.stdout));
    let refused = format!("[ERROR]  {} stands already and PRISM did not make it: PRISM removes only a tree it made", p.at.display());
    for words in [&["old", "make"][..], &["old", "make", "--replace"], &["old", "make", "--replace", "--keep", "target/release/prog"]] {
        let out = prism_on(&path, &[words, &[p.folder()]].concat());
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(text(&out.stderr).contains(&refused), "{words:?}: {}", text(&out.stderr));
        assert!(p.at.join("notes.txt").exists(), "{words:?}");
    }
    // A record that does not read as one is named beside it.
    fs::write(p.at.join(".prism-old"), "something else\n").unwrap();
    let out = prism_on(&path, &["old", "show", p.folder()]);
    let said = format!("{}, which PRISM did not make: {} is no record of an old tree\n", p.at.display(), p.at.join(".prism-old").display());
    assert!(text(&out.stdout).contains(&said), "{}", text(&out.stdout));
    fs::write(p.at.join(".prism-old"), record).unwrap();
    // A kept build goes by its digest, or by as much of it as names one.
    let out = prism_on(&path, &["old", "drop", "zz", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  no build is kept under a digest that starts with zz in {}", p.kept.display())), "{}", text(&out.stderr));
    let out = prism_on(&path, &["old", "drop", &first[..8], p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains(&format!("[INFO]   dropped the build kept of tree {}", &first[..12])), "{}", text(&out.stderr));
    assert!(!p.kept.exists(), "and the folder its builds stood in, once it holds none");
}

#[test]
fn old_makes_a_tree_of_a_commit_and_refuses_one_it_cannot_make_while_the_tree_that_stands_still_does() {
    as_a_user();
    let path = old_path("old-commit");
    let p = Project::new("old-commit");
    let commit = git(&p.folder, &["rev-parse", "HEAD"]);
    // The folder as the commit holds it, built where it stands: The work
    // since is not in it, nor a file git ignores that was not named.
    let builds = "/usr/bin/mkdir -p target/release; /usr/bin/cp src/main.rs target/release/prog";
    let out = prism_on(&path, &["old", "make", "--commit", "HEAD", p.folder(), "--", "/bin/sh", "-c", builds]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    let tree = tree_of(&log);
    assert!(log.contains(&format!("TREE: {tree} (2 files)")) && log.contains(&format!("[INFO]   COMMIT: {commit}, and nothing the folder holds since\n")), "{log}");
    assert!(p.at.join("target/release/prog").exists() && !p.at.join("notes.txt").exists() && !p.at.join("locked.lock").exists());
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    let doc = text(&out.stdout);
    assert!(doc.trim_end().ends_with(&format!(r#""commit":"{commit}","dirty":false,"files":2,"changed":[]}},"kept":[]}}"#)), "{doc}");

    // A tree that cannot be made is refused while the one that stands
    // still does: A name that is no commit's, and a file that is not there.
    let folder = fs::canonicalize(&p.folder).unwrap();
    let cases = [
        (["--commit", "nosuch"], format!("--commit nosuch: no commit of the repository {} stands in", folder.display())),
        (["--with", "nosuch.lock"], format!("--with nosuch.lock: no file of {}, by its path from there", folder.display())),
    ];
    for (words, says) in cases {
        let out = prism_on(&path, &["old", "make", "--replace", words[0], words[1], p.folder()]);
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(text(&out.stderr).contains(&format!("[ERROR]  {says}\n")), "{words:?}: {}", text(&out.stderr));
        assert!(p.at.join("target/release/prog").exists(), "{words:?}: it stands");
    }
    // The folder as it stands takes its place, and the commit's build is
    // kept under the commit's tree.
    let out = prism_on(&path, &["old", "make", "--replace", "--keep", "target/release/prog", p.folder()]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert_ne!(tree_of(&log), tree);
    assert_eq!(fs::read_to_string(p.kept.join(&tree).join("prog")).unwrap(), "fn main() {}\n");
    assert!(p.at.join("notes.txt").exists() && !log.contains("COMMIT: "), "{log}");
}

/// An old tree stands in /tmp, where anyone may make a folder: It is
/// PRISM's only while its folder is the user's own and closed to everyone
/// else. One that others can write to is shown as none of PRISM's with
/// why, and no make takes its place. A tree made under a mask that closes
/// nothing is closed to everyone else all the same, so it stands as
/// PRISM's.
#[test]
fn old_reads_a_tree_whose_folder_others_can_write_as_none_of_its_own() {
    as_a_user();
    let path = old_path("old-held");
    let p = Project::new("old-held");
    let shown = |p: &Project| {
        let out = prism_on(&path, &["old", "show", p.folder()]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        let shown = text(&out.stdout);
        shown.lines().nth(1).and_then(|line| line.split_once(':')).map(|(label, said)| (label.to_string(), said.trim().to_string())).unwrap_or_else(|| panic!("no second line: {shown}"))
    };
    let its_own = ("OLD TREE".to_string(), p.at.display().to_string());
    let out = prism_on(&path, &["old", "make", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(shown(&p), its_own);
    // Open to others, its record is anyone's to have written.
    fs::set_permissions(&p.at, fs::Permissions::from_mode(0o777)).unwrap();
    let why = format!("{} can be written by its group or by others", p.at.display());
    assert_eq!(shown(&p), ("OLD TREE".to_string(), format!("{}, which PRISM did not make: {why}", p.at.display())));
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!(r#""old":{{"at":"{}","tree":null}},"kept":[]"#, p.at.display())), "{}", text(&out.stdout));
    let refused = format!("[ERROR]  {} stands already and PRISM did not make it ({why}): PRISM removes only a tree it made", p.at.display());
    for words in [&["old", "make"][..], &["old", "make", "--replace"], &["old", "make", "--replace", "--commit", "HEAD"]] {
        let out = prism_on(&path, &[words, &[p.folder()]].concat());
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(text(&out.stderr).contains(&refused), "{words:?}: {}", text(&out.stderr));
        assert!(p.at.join("notes.txt").exists(), "{words:?}");
    }
    // Closed again it is the tree it was, and one made in its place under
    // a mask that closes nothing is closed all the same.
    fs::set_permissions(&p.at, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(shown(&p), its_own);
    let out = Command::new("/bin/sh")
        .args(["-c", "umask 000; exec \"$@\"", "sh", env!("CARGO_BIN_EXE_prism"), "old", "make", "--replace", p.folder()])
        .env("PATH", &path)
        .env_remove("PRISM_CHILD")
        .env_remove("PRISM_FLOOR")
        .env_remove("PRISM_LOG")
        .output()
        .expect("sh runs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(fs::metadata(&p.at).unwrap().mode() & 0o7777, 0o755);
    assert_eq!(shown(&p), its_own);
}

#[test]
fn old_refuses_a_usage_error_with_its_own_usage() {
    let cases: [(&[&str], &str); 14] = [
        (&["old"], "no form given: make, show or drop"),
        (&["old", "frob"], "no form frob: make, show or drop"),
        (&["old", "drop"], "drop takes the digest of the kept build it removes"),
        (&["old", "make", "a", "b"], "unexpected argument b"),
        (&["old", "show", "--replace"], "--replace goes with make, not show"),
        (&["old", "drop", "ab", "--with", "x"], "--with goes with make, not drop"),
        (&["old", "show", "--", "true"], "a command after -- goes with make, not show"),
        (&["old", "make", "--"], "-- takes the command that builds the tree"),
        (&["old", "make", "--keep", "x"], "--keep goes with --replace: It keeps what the tree it removes built"),
        (&["old", "make", "--json"], "--json goes with show, not make"),
        (&["old", "make", "--with"], "--with takes a value"),
        (&["old", "make", "--commit"], "--commit takes a value"),
        (&["old", "show", "--commit", "HEAD"], "--commit goes with make, not show"),
        (&["old", "make", "--nope"], "unknown option --nope"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism old: {says}\n\nusage: prism old FORM [OPTIONS] [FOLDER] [-- CMD...]")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = prism(&["old", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("usage: prism old FORM [OPTIONS] [FOLDER] [-- CMD...]"), "{}", text(&out.stdout));
    let out = prism(&["--json", "old", "show"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: old comes first and its options after it, as in prism old make --replace"), "{}", text(&out.stderr));
}
