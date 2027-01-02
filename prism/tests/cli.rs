//! The binary as a user runs it. Only what needs no root runs here: help,
//! usage errors and the read-only state. Every case returns before PRISM
//! would ask sudo for root, and PRISM's PATH holds no sudo, so one that
//! reaches for root by mistake fails closed. The one sudo a case puts there
//! is a stand-in that runs nothing.

mod common;

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{GUEST, PLANNED, PRISM, Spinner, as_a_user, beside, drop_log, fixture, guest_file, link, listing_montauk, on_its_own, open_log, path_dir, prism, prism_on, prism_with, program, signal, text, ticket_file, wait_for};
use prism_core::user::User;
use prism_host::{Cpus, parse_list};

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
    let mut cmd = Command::new("unshare");
    cmd.args(["-Urm", "sh", "-c", UNDER, "sh"]).args([over, Path::new("/tmp/prism")]).args([me.uid.to_string(), me.gid.to_string()]).arg(path_dir("empty")).arg(PRISM).args(args);
    on_its_own(cmd.env("XDG_RUNTIME_DIR", runtime)).output().expect("unshare, of util-linux")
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
    on_its_own(Command::new(setarch).arg("--uname-2.6").arg(PRISM).args(args).env("PATH", path_dir("empty"))).output().expect("setarch runs prism")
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
        (&["arm", "--attach", "x", "--duration", "5", "--scratch"], "--attach records its command as a bench records a draw, the box held, and takes no --no-lock, --scratch, --freeze or --builds"),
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
        (vec!["bench", "workload", "--only", "eevdf", "--arm", "a=/bin/true"], "every cell of the run runs only with --cmd, and none is given".into()),
        (vec!["bench", "workload", "--arm", "a=nonesuch_cmd_q --flag"], "--arm a runs nonesuch_cmd_q, and ".into()),
        (vec!["bench", "workload", "--arm", "a=A=1 B=2"], "--arm a names no program to run".into()),
        (vec!["bench", "workload", "--arm", "a=true", "--arm", "a=true"], "--arm a: the mode is given twice".into()),
        (
            vec!["bench", "scale", "--cells", "compile", "--arm", "a=true", "--cores", "2"],
            "--cores takes CPUs offline, and each --arm here is a build of the cells' program, run on the box as it stands".into(),
        ),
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
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
        ),
        (vec!["bench", "coldwake", "--cells", "nope"], "--cells: coldwake has no cell nope (cold, starve)".into()),
        (
            vec!["bench", "coldwake"],
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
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
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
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
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
        ),
        (vec!["bench", "fork_thread", "--cells", "nope"], "--cells: fork_thread has no cell nope (thread_g24, proc_g24)".into()),
        (
            vec!["bench", "fork_thread"],
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
        ),
        (vec!["bench", "fork_thread", "--no-trace"], "montauk is not on PATH: The cells' counters need it, so install it".into()),
        (vec!["bench", "power", "--no-trace"], "montauk is not on PATH: The cells' counters need it, so install it".into()),
        (
            vec!["bench", "migration", "--cells", "nope"],
            "--cells: migration has no cell nope (price, room_16k_50us, room_256k_50us, room_4m_50us, room_16k_2ms, room_256k_2ms, room_4m_2ms, full_16k, full_256k, full_4m, turn)"
                .into(),
        ),
        (
            vec!["bench", "migration"],
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
        ),
        (vec!["bench", "migration", "--no-trace"], "montauk is not on PATH: The cells' counters need it, so install it".into()),
        (vec!["bench", "power", "--cells", "schbench"], "--cells: power has no cell schbench (idle_floor, messaging, paced".into()),
        (vec!["arm", "--trace", "nonesuch_cmd_q", "--flag"], "arm runs nonesuch_cmd_q, and ".into()),
        (vec!["arm", "--trace", "--no-trace", "true"], "every cell of the run runs as its recorded draw alone, which --no-trace takes away".into()),
        (vec!["arm", "--trace", "true"], "montauk is not on PATH: The recorded draws need it, so install it".into()),
        (vec!["arm", "--attach", "nonesuch_name_q", "--duration", "5"], "montauk is not on PATH: The recorded draws need it, so install it".into()),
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
            "montauk is not on PATH: --rounds reads its rounds with it, so install it".into(),
        ),
        (vec!["bench", "scale", "--cores", "x"], "--cores x: comma-separated widths, each a count or SxN, N CPUs of each of S sockets".into()),
        (vec!["bench", "scale", "--cores", "4,2x"], "--cores 4,2x: comma-separated widths, each a count or SxN, N CPUs of each of S sockets".into()),
        (vec!["bench", "scale", "--cores", "0x4"], "--cores 0x4: comma-separated widths, each a count or SxN, N CPUs of each of S sockets".into()),
        (vec!["bench", "scale", "--cores", "4,2x2"], "--cores 4,2x2: 4 CPUs twice, laid two ways: A run holds one width of a count".into()),
        (vec!["bench", "scale", "--only", "a", "--schedulers", "b"], "--only and --schedulers each name the field".into()),
        (vec!["bench", "scale", "--arm", "eevdf=/bin/true"], "--arm eevdf=/bin/true: EEVDF is the kernel's own arm and takes no command: --arm eevdf alone names it".into()),
        (vec!["bench", "scale", "--arm", "x=/nonexistent/sched"], "--arm x: /nonexistent/sched is not an executable".into()),
        (vec!["bench", "scale", "--arm", "a=/bin/true", "--arm", "a=/bin/true"], "--arm a: the mode is given twice".into()),
        (vec!["bench", "scale", "--only", "nonesuch_sched_q"], "the field holds no arm: none of nonesuch_sched_q is on PATH".into()),
        (vec!["bench", "scale", "--info", "version"], "--info version: write KEY=VALUE, as in version=1.2.0".into()),
        (vec!["bench", "scale", "--info", "iteration=3"], "--info iteration: PRISM writes that label itself".into()),
        (vec!["bench", "scale", "--info", "kernel=7.3.11"], "--info kernel: PRISM writes that label itself".into()),
        (vec!["bench", "scale", "--info=version=1", "--info", "version=2"], "--info version: the label is given twice".into()),
        (vec!["bench", "scale", "--arm", "a=/bin/true", "--info", "a:tree=x"], "--info a:tree: PRISM writes that label itself".into()),
        (vec!["bench", "scale", "--arm", "a=/bin/true", "--info", "b:note=x"], "--info b:note: b is no arm of this run with a program of its own (a)".into()),
        (vec!["bench", "scale", "--only", "eevdf", "--info", "eevdf:note=x"], "--info eevdf:note: eevdf is no arm of this run with a program of its own".into()),
        (
            vec!["bench", "scale", "--cells", "burst,latency"],
            "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into(),
        ),
        (vec!["bench", &probed], "t: no montauk probe set kicks (storm, resched, dsq, placed)".into()),
        // A plan is refused what its run is.
        (vec!["bench", "scale", "--cells", "nope", "--plan"], "--cells: scale has no cell nope (latency, compile,".into()),
        (vec!["bench", "scale", "--plan"], "montauk is not on PATH: The recorded draws need it, so install it or run with --no-trace".into()),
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
    let rows = "\"runs\":[{\"cores\":2,\"arm\":\"eevdf\",\"loads\":0,\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":47,\"most_s\":127,\"about_s\":null},\
                {\"cores\":2,\"arm\":\"true (a)\",\"loads\":1,\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":52,\"most_s\":132,\"about_s\":null}],\
                \"least_s\":99,\"most_s\":259,\"about_s\":null,";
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
    // A pass in rounds turns the kernel's own among its arms, where its line
    // names it.
    let out = prism_on(&path, &["bench", &bench, "--rounds", "2", "--arm", "a=/bin/true", "--arm", "eevdf", "--no-trace", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("\nARMS:        true (a), eevdf\n"), "{said}");
    assert!(said.contains("\x20   2  true (a)      2       0      0      2           32s        1m 12s\n\x20   2  eevdf         0       0      0      2           22s        1m 02s\n"), "{said}");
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
    // A bench that says whose work it stands on has the sentence under
    // its plan's heading.
    let credited = dir.join("credited.toml");
    fs::write(&credited, PLANNED.replace("title = \"T\"\n", "title = \"T\"\ncredit = \"After the work of others.\"\n")).expect("a bench");
    let credited = credited.to_string_lossy().into_owned();
    let out = prism_on(&path, &["bench", &credited, "--only", "eevdf", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.starts_with("PRISM T: THE PLAN\nAfter the work of others.\nCOMMAND:     prism bench "), "{said}");
    assert!(!ran.exists(), "a plan ran its montauk");
    let _ = fs::remove_dir_all(&dir);
}

/// A width written SxN is N CPUs of each of S sockets. A plan says how it
/// lies, as one document too, and a width the box has not the sockets for
/// is refused before anything is planned or run.
#[test]
fn a_width_across_sockets_is_planned_as_it_lies_and_refused_where_the_box_lacks_it() {
    let bench = path_dir("across").join("planned.toml");
    fs::write(&bench, PLANNED).expect("a bench");
    let bench = bench.to_string_lossy().into_owned();
    let plan = |cores: &str, form: &[&str]| prism(&[&["bench", &bench, "--only", "eevdf", "--no-trace", "--plan", "--cores", cores], form].concat());
    let sockets = Cpus::system().sockets().expect("the box's sockets").len();
    let max = parse_list(&fs::read_to_string("/sys/devices/system/cpu/present").expect("the present CPUs")).len();
    // A width this box can lay: One CPU of each socket it has, or two of
    // its one.
    let (form, count, lies) = match sockets {
        1 => ("1x2".to_string(), 2, "all of one socket".to_string()),
        n => (format!("{n}x1"), n, format!("1 of each of {n} sockets")),
    };
    let out = plan(&form, &[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("\nCORES:       {count} ({lies})\n")), "{}", text(&out.stdout));
    let out = plan(&form, &["--json"]);
    let across = format!("\"widths\":[{count}],\"across\":[{{\"cores\":{count},\"sockets\":{sockets}}}],");
    assert!(text(&out.stdout).contains(&across), "{}", text(&out.stdout));
    // A plain width is laid across nothing, and it alone is run.
    assert!(text(&plan("2", &["--json"]).stdout).contains("\"widths\":[2],\"across\":[],"));
    // One the box cannot be is left out and said, and a line that names no
    // other runs nothing.
    let out = plan(&format!("2,{}", max + 1), &[]);
    assert!(text(&out.stdout).contains("\nCORES:       2\n"), "{}", text(&out.stdout));
    assert!(text(&out.stderr).contains(&format!("--cores: {} left out: A width is from 2 to the box's {max} CPUs\n", max + 1)), "{}", text(&out.stderr));
    let out = plan(&(max + 1).to_string(), &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stderr).contains(&format!("no width of t fits this box's {max} CPUs")), "{}", text(&out.stderr));
    // One socket more than the box has.
    let out = plan(&format!("{}x1", sockets + 1), &[]);
    let shows = format!("this box shows {sockets} socket{}", if sockets == 1 { "" } else { "s" });
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert_eq!(text(&out.stderr), format!("prism: --cores {}x1: {shows}\n", sockets + 1));
    assert!(out.stdout.is_empty(), "nothing is planned: {}", text(&out.stdout));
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
    let mut run = prism_with(&dir)
        .args(["load", "fake_cmd"])
        .env("XDG_RUNTIME_DIR", &runtime)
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
    let arm = format!("/usr/bin/env -i PATH=/usr/bin:/bin XDG_RUNTIME_DIR='{}' '{PRISM}' arm --no-lock /bin/sh -c '{says}'", runtime.display());
    for (how, script) in [("its child", format!("#!/bin/sh\n{arm}\nexit $?\n")), ("in its place", format!("#!/bin/sh\nexec {arm}\n"))] {
        program(&dir.join("sudo"), &script);
        // The run is asked again while its stand-in is still open to write
        // in a child another case's thread forked a moment ago, which the
        // kernel refuses to start as a busy text file.
        let t0 = Instant::now();
        let (pid, out) = loop {
            let run = prism_with(&dir)
                .args(["arm", "--scheduler", "fake_cmd", "fake_cmd"])
                .env("XDG_RUNTIME_DIR", &runtime)
                .env("HOME", &home)
                .env("OWN", "kept")
                .env("WAYLAND_DISPLAY", "wayland-test")
                .env_remove("SUDO_USER")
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
    let mut run = prism_with(path_dir("empty"))
        .args(["arm", "--no-lock", "--scratch", "/bin/sh", "-c", script])
        .env("XDG_RUNTIME_DIR", &runtime)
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
    let out = prism_with(path_dir("empty")).args(arm).env("XDG_RUNTIME_DIR", &runtime).output().expect("prism runs");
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
    let mut run = prism_with(path_dir("empty"))
        .args(["arm", "--no-lock", "/bin/sh", "-c", "echo UP; exec /usr/bin/sleep 1.3"])
        .env("XDG_RUNTIME_DIR", &runtime)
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
        let out = prism_with(path_dir("empty")).args(["arm", "--no-lock", "--json", "--mode", "bpf"]).args(command).env("XDG_RUNTIME_DIR", &runtime).output().expect("prism runs");
        drop_log(&out);
        assert_eq!(out.status.code(), Some(code), "{command:?}: {}", text(&out.stderr));
        let words: Vec<String> = command.iter().map(|w| format!("\"{w}\"")).collect();
        let doc = format!(
            "{{\"arm\":\"{}\",\"mode\":\"bpf\",\"command\":[{}],\"exit\":{exit},\"background\":[],\"built\":[],\"ejected\":null,\"unloaded\":null,\"set_aside\":null,\"kernel_crash\":null,\"other_work_pct\":",
            kernel_arm(),
            words.join(",")
        );
        // What ran beside the command is the box's own: A share, and no
        // program where the case's PATH holds no sublimation to name one.
        let stdout = text(&out.stdout);
        let beside = stdout.strip_prefix(&doc).and_then(|rest| rest.split_once(",\"beside\":[],\"left\":null,\"added\":["));
        assert!(beside.is_some_and(|(share, _)| share.parse::<f64>().is_ok()) && stdout.ends_with("}\n"), "{command:?}: {stdout}");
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

/// An arm that records a running program goes on to ask for root only where
/// montauk lists a process under a name that holds the one it was given, a
/// part of it in either case: This test's own runs, and the montauk here
/// does not list it.
#[test]
fn an_arm_attaches_to_what_montauk_lists_alone() {
    let path = path_dir("arm-attach");
    let me = fs::read_to_string("/proc/self/comm").expect("this test's name").trim().to_string();
    for (name, why) in [("BAS", "sudo did not run"), (me.as_str(), "no process runs under a name that holds it")] {
        listing_montauk(&path, "");
        let out = prism_on(&path, &["arm", "--attach", name, "--duration", "5"]);
        let said = text(&out.stdout) + &text(&out.stderr);
        assert!(out.status.code() == Some(2) && said.contains(why), "{name}: {said}");
    }
}

/// An arm says what other work took the CPUs beside its command as the
/// command ends, its share of one CPU with the programs behind it, and its
/// document holds the same.
#[test]
fn an_arm_names_a_program_that_spins_beside_its_command() {
    let path = path_dir("arm-beside");
    link(&path, "sublimation");
    let runtime = path.join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let _spins = Spinner::start(&path, "spins-for-arm");
    let arm = |more: &[&str]| {
        let out = prism_with(&path).args(["arm", "--no-lock"]).args(more).args(["/usr/bin/sleep", "0.5"]).env("XDG_RUNTIME_DIR", &runtime).output().expect("prism runs");
        drop_log(&out);
        out
    };
    let out = arm(&[]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().filter_map(|line| line.get(20..)).collect();
    let at = lines.iter().position(|line| line.starts_with("OTHER WORK: ")).unwrap_or_else(|| panic!("{stdout}"));
    assert_eq!(lines[at - 1], "COMMAND: exited 0", "it is said as the command ends: {stdout}");
    let (all, spun) = beside(&lines[at]["OTHER WORK: ".len()..], "spins-for-arm");
    assert!(spun >= 10.0 && all >= 10.0, "it spins beside a command that sleeps: {stdout}");
    let doc = text(&arm(&["--json"]).stdout);
    assert!(doc.contains(",\"kernel_crash\":null,\"other_work_pct\":") && doc.contains("{\"comm\":\"spins-for-arm\",\"cpu_pct\":") && doc.contains("}],\"left\":null,\"added\":["), "{doc}");
}

/// An arm says what its command left behind as the command ends: What
/// montauk reads alive then and did not as the command began, under no
/// program that started it, with what stands below it. It fails no command,
/// the document holds the same, and a box whose montauk lists nothing says
/// so once and names nothing.
#[test]
fn an_arm_names_what_its_command_left_behind() {
    let path = path_dir("arm-left");
    let runtime = path.join("runtime");
    fs::create_dir_all(&runtime).expect("a runtime directory");
    let arm = |path: &Path, more: &[&str]| {
        let out = prism_with(path).args(["arm", "--no-lock"]).args(more).arg("/usr/bin/true").env("XDG_RUNTIME_DIR", &runtime).output().expect("prism runs");
        drop_log(&out);
        out
    };
    let said = |out: &Output| text(&out.stdout).lines().filter_map(|line| line.get(11..)).map(String::from).collect::<Vec<_>>();
    let began = concat!(
        r#",{"pid":4242,"ppid":1,"state":"R","age_s":12.5,"user":"mod","name":"spins-for-left","cmd":"/bin/sh /tmp/spins-for-left"}"#,
        r#",{"pid":4243,"ppid":4242,"state":"S","age_s":12.0,"user":"mod","name":"sleep","cmd":"sleep 600"}"#,
        r#",{"pid":4300,"ppid":50,"state":"S","age_s":3.0,"user":"mod","name":"worker","cmd":"worker"}"#
    );
    listing_montauk(&path, began);
    let out = arm(&path, &[]);
    assert_eq!(out.status.code(), Some(0), "what is left fails no command: {}", text(&out.stdout));
    let lines = said(&out);
    let at = lines.iter().position(|line| line.contains("LEFT BEHIND: ")).unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!(lines[at], "[WARN]   LEFT BEHIND: spins-for-left (pid 4242), running under systemd for 12.5s, with 1 under it");
    assert!(lines[..at].contains(&"[INFO]   COMMAND: exited 0".to_string()), "it is said as the command ends: {lines:#?}");
    listing_montauk(&path, began);
    let doc = text(&arm(&path, &["--json"]).stdout);
    let left = ",\"left\":[{\"pid\":4242,\"name\":\"spins-for-left\",\"cmd\":\"/bin/sh /tmp/spins-for-left\",\"state\":\"R\",\"age_s\":12.5,\"under\":\"systemd\",\"below\":1}],\"added\":[";
    assert!(doc.contains(left), "{doc}");
    // A command that left nothing.
    listing_montauk(&path, "");
    assert!(said(&arm(&path, &[])).contains(&"[INFO]   LEFT BEHIND: none".to_string()));
    listing_montauk(&path, "");
    let doc = text(&arm(&path, &["--json"]).stdout);
    assert!(doc.contains(",\"left\":[],\"added\":["), "{doc}");
    // A montauk that lists nothing, and a box without one.
    program(&path.join("montauk"), "#!/bin/sh\necho \"[18:47:49] [ERROR]  unrecognized argument '$1' (see --help)\" >&2; exit 2\n");
    let (old, none) = (arm(&path, &[]), arm(&path_dir("empty"), &[]));
    for (out, why) in [
        (&old, "montauk --processes exited 2: [18:47:49] [ERROR]  unrecognized argument '--processes' (see --help)"),
        (&none, "montauk is not on PATH: It says what is alive"),
    ] {
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
        let lines = said(out);
        let unread = format!("[WARN]   what the run left behind is unread, which takes montauk 9.2.0 or later: {why}");
        assert_eq!(lines.iter().filter(|line| **line == unread).count(), 1, "{lines:#?}");
        assert!(!lines.iter().any(|line| line.contains("LEFT BEHIND")), "{lines:#?}");
    }
    let doc = text(&arm(&path, &["--json"]).stdout);
    assert!(doc.contains(",\"left\":null,\"added\":["), "{doc}");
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
        let out = prism_with(path_dir("empty")).args(["arm", "--json", "--background", load]).args(command).env("XDG_RUNTIME_DIR", &runtime).output().expect("prism runs");
        drop_log(&out);
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let ended = |code: i32, load: &str, held: bool, exit: &str| {
        format!("\"exit\":{{\"code\":{code},\"signal\":null,\"sent\":null}},\"background\":[{{\"load\":\"{load}\",\"held\":{held},\"exit\":{exit}}}],\"built\":[],\"ejected\":null,")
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
    // So does an arm's that is a build of what the cells run.
    let out = prism_on(&dir, &["bench", "workload", "-v", "--no-trace", "--arm", "a=FOO=1 fake_cmd --x && fake_cmd", "--arm=b=cd /tmp && fake_cmd"]);
    let log = text(&out.stdout);
    let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}"));
    assert!(elevating.ends_with(&format!("--arm a=FOO=1 {} --x && fake_cmd --arm=b=cd /tmp && fake_cmd", found("fake_cmd"))), "{elevating}");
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

/// --probes and --maps each read their value as the next word, so the word
/// after that value is the program a recording arm runs, named as the user's
/// PATH finds it. Each value here is a program on that PATH too, and goes as
/// it was given.
#[test]
fn an_elevated_run_names_its_program_past_a_probe_set_and_a_map() {
    as_a_user();
    let dir = path_dir("valued");
    for name in ["fake_cmd", "montauk", "dsq", "stats"] {
        let link = dir.join(name);
        let _ = fs::remove_file(&link);
        symlink("/usr/bin/true", &link).expect("a program on PATH");
    }
    let found = |name: &str| dir.join(name).display().to_string();
    for [option, value] in [["--probes", "dsq"], ["--maps", "stats"]] {
        let out = prism_on(&dir, &["arm", "-v", "--trace", option, value, "fake_cmd", "--json"]);
        let log = text(&out.stdout);
        let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{log}{}", text(&out.stderr)));
        assert!(elevating.ends_with(&format!("arm -v --trace {option} {value} {} --json", found("fake_cmd"))), "{elevating}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Each option the main command's usage lists, by its long name, with
/// whether its line gives it a value.
fn options_listed() -> Vec<(String, bool)> {
    let usage = text(&prism(&["--help"]).stdout);
    let long = |line: &str| line.strip_prefix("      --").or_else(|| line.strip_prefix("  -")?.split_once(", --").map(|(_, long)| long)).map(String::from);
    usage
        .lines()
        .filter_map(long)
        .map(|rest| {
            let name = rest.split(' ').next().unwrap_or_default();
            let after = &rest[name.len()..];
            (format!("--{name}"), after.starts_with(' ') && !after.starts_with("  "))
        })
        .collect()
}

/// A value each option that reads one takes.
const VALUES: [(&str, &str); 22] = [
    ("--after", "job"),
    ("--job", "job"),
    ("--mode", "bpf"),
    ("--scheduler", "eevdf"),
    ("--settle", "1"),
    ("--freeze", "."),
    ("--background", "fake_cmd x"),
    ("--attach", "name"),
    ("--schedulers", "a"),
    ("--only", "a"),
    ("--arm", "a=/bin/true"),
    ("--cells", "c"),
    ("--cores", "2"),
    ("--iterations", "2"),
    ("--rounds", "2"),
    ("--cmd", "true"),
    ("--clean-cmd", "true"),
    ("--duration", "5"),
    ("--info", "k=v"),
    ("--builds", "x"),
    ("--probes", "dsq"),
    ("--maps", "stats"),
];

fn value_of(option: &str) -> &'static str {
    VALUES.iter().find(|(name, _)| *name == option).map(|(_, value)| *value).unwrap_or_else(|| panic!("{option} reads a value, and no case here gives it one"))
}

/// An option stands in one table, which the usage text, the parser and the
/// refusals all read: Each one the usage lists is read where it is given,
/// with its value where its line shows one, and a command that does not
/// take it refuses it by its name.
#[test]
fn each_option_the_usage_lists_is_read_and_refused_by_its_name() {
    let listed = options_listed();
    assert!(listed.len() > 25, "{listed:?}");
    for (option, valued) in &listed {
        // --help prints the usage, and --version is read alone.
        if option == "--help" || option == "--version" {
            continue;
        }
        let mut words = vec!["state", option.as_str()];
        words.extend(valued.then(|| value_of(option)));
        let out = prism(&words);
        let said = text(&out.stderr);
        let first = said.lines().next().unwrap_or_default();
        match ["--json", "--quiet", "--verbose"].contains(&option.as_str()) {
            true => assert_eq!(out.status.code(), Some(0), "{option}: {said}"),
            false => assert!(first.starts_with(&format!("prism: {option} goes with ")) && first.contains(", not state"), "{option}: {first}"),
        }
    }
    let unread: Vec<&str> = VALUES.iter().map(|(name, _)| *name).filter(|name| !listed.contains(&(name.to_string(), true))).collect();
    assert!(unread.is_empty(), "the usage lists none of these with a value: {unread:?}");
}

/// The run that elevates reads the same table: The value of each option
/// that reads one is passed over, so the word after it is the program, named
/// as the user's PATH finds it. An option no command with a program takes
/// has no program after it.
#[test]
fn an_elevated_run_names_its_program_past_each_option_s_value() {
    as_a_user();
    let dir = path_dir("each-valued");
    for name in ["fake_cmd", "montauk"] {
        let link = dir.join(name);
        let _ = fs::remove_file(&link);
        symlink("/usr/bin/true", &link).expect("a program on PATH");
    }
    let found = dir.join("fake_cmd").display().to_string();
    let shapes: [(&[&str], &[&str]); 4] = [
        (&["load", "-v"], &["--after", "--job", "--mode", "--settle"]),
        (&["arm", "-v", "--trace"], &["--background", "--duration", "--info", "--probes", "--maps"]),
        (&["arm", "-v"], &["--scheduler"]),
        (&["arm", "-v", "--scheduler", "eevdf"], &["--freeze", "--builds"]),
    ];
    let alone = ["--attach", "--schedulers", "--only", "--arm", "--cells", "--cores", "--iterations", "--rounds", "--cmd", "--clean-cmd"];
    for (shape, options) in shapes {
        for option in options {
            let value = value_of(option);
            let words: Vec<&str> = shape.iter().copied().chain([*option, value, "fake_cmd", "--json"]).collect();
            let out = prism_on(&dir, &words);
            let log = text(&out.stdout);
            let elevating = log.lines().find(|l| l.contains("elevating: sudo ")).unwrap_or_else(|| panic!("{option}: {log}{}", text(&out.stderr)));
            let value = value.replace("fake_cmd", &found);
            assert!(elevating.ends_with(&format!(" {option} {value} {found} --json")), "{option}: {elevating}");
        }
    }
    let placed: Vec<&str> = shapes.iter().flat_map(|(_, options)| options.iter().copied()).chain(alone).collect();
    for (option, _) in options_listed().iter().filter(|(_, valued)| *valued) {
        assert!(placed.contains(&option.as_str()), "{option} reads a value, and no case here says what follows it");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// An option's lines of a usage text are written in its row of a table and
/// nowhere else in the binary's source, and every usage text prints its
/// options from those rows: All but --version, which main reads alone.
#[test]
fn an_option_s_usage_lines_stand_in_its_row_alone() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let opens = |line: &str| {
        let long = line.strip_prefix("      --").or_else(|| line.strip_prefix("  -")?.split_once(", --").map(|(_, long)| long));
        long.is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_lowercase()))
    };
    let mut rows = 0;
    for entry in fs::read_dir(&src).expect("the binary's source") {
        let path = entry.expect("a file of it").path();
        let text = fs::read_to_string(&path).expect("its text");
        for (n, line) in text.lines().enumerate() {
            assert!(!opens(line), "{}:{}: an option's usage line outside a table's row: {line}", path.display(), n + 1);
            rows += usize::from(line.trim_start().starts_with("Flag::") && line.rsplit_once(", \"").is_some_and(|(_, help)| opens(help)));
        }
    }
    let helps: [&[&str]; 6] = [&["--help"], &["vm", "--help"], &["vm", "inside", "--help"], &["compare", "--help"], &["suite", "--help"], &["old", "--help"]];
    let printed: usize = helps.iter().map(|help| text(&prism(help).stdout).lines().filter(|line| opens(line)).count()).sum();
    assert_eq!(rows + 1, printed, "the rows that say their usage lines, and the option lines the six usage texts print");
}
