//! prism vm inside, as a ticket's guest runs it: The binary itself, on this
//! machine, with a stand-in for montauk where a draw records. What sched_ext
//! runs is the case's own word, a folder in the kernel's place that the pass
//! alone sees, so a case holds whatever scheduler the box runs.
#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::{fixture, program};
use prism_bench::{KeptMap, PASS, Unread, Value, parse, take};
use prism_core::user::User;

/// What puts the folder it is given in sched_ext's place, in a mount
/// namespace nothing else sees, and starts the rest of its words as the
/// user again.
const UNDER: &str = r#"mount --bind "$1" /sys/kernel/sched_ext || exit 99
u=$2; g=$3; shift 3
exec unshare -U --map-user="$u" --map-group="$g" "$@""#;

/// prism vm inside for the case in `dir`, on a machine whose sched_ext runs
/// `ops`, the kernel's own where it names none: Its PATH led by the case's
/// own programs and its runtime folder the case's.
fn inside(dir: &Path, ops: Option<&str>, words: &[&str]) -> Output {
    let sched_ext = dir.join("sched_ext");
    let _ = fs::remove_dir_all(&sched_ext);
    fs::create_dir_all(&sched_ext).unwrap();
    fs::write(sched_ext.join("state"), if ops.is_some() { "enabled\n" } else { "disabled\n" }).unwrap();
    if let Some(ops) = ops {
        fs::create_dir_all(sched_ext.join("root")).unwrap();
        fs::write(sched_ext.join("root/ops"), format!("{ops}\n")).unwrap();
    }
    let me = User::invoking().expect("the invoking user");
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new("unshare");
    cmd.args(["-Urm", "sh", "-c", UNDER, "sh"]).arg(&sched_ext).arg(me.uid.to_string()).arg(me.gid.to_string());
    cmd.arg(env!("CARGO_BIN_EXE_prism")).arg("vm").arg("inside").args(words).env("PATH", path).env("XDG_RUNTIME_DIR", dir);
    cmd.env_remove("PRISM_CHILD").env_remove("PRISM_FLOOR").env_remove("PRISM_LOG");
    cmd.output().expect("unshare, of util-linux")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn number(readings: &[(String, Value)], name: &str) -> f64 {
    readings.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.num()).unwrap_or_else(|| panic!("no number under {name}: {readings:?}"))
}

/// Two cells that run, the second with a trace table, and one that runs
/// only with a command no guest is given.
const BENCH: &str = r#"name = "t"
title = "T"
iterations = 1

[[cell]]
name = "plain"
title = "PLAIN"

[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "printf '4\n5\n9\n'"], series = "a" }, { run = ["sh", "-c", "exit 3"], status = "st" }]

[[cell.reading]]
name = "a_mean"
of = "a"
stat = "mean"

[[cell]]
name = "traced"
title = "TRACED"

[cell.trace]
pattern = "prism-,{scheduler}"
classes = "sched,comm"
sched_detail = true
probes = ["dsq"]

[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "echo 7"], draw = ["sh", "-c", "echo 2"], series = "a" }]

[[cell.reading]]
name = "a_mean"
of = "a"
stat = "mean"

[[cell]]
name = "built"
title = "BUILT"
needs = "cmd"

[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "{cmd}"], span = "wall_s" }]
"#;

/// montauk --trace as it runs: Writes down what it was given, attaches and
/// ends on SIGINT.
const TRACER: &str = r#"#!/bin/sh
prev= log= out= stream=
for a in "$@"; do
  case "$prev" in --log) log=$a ;; --trace-out) out=$a ;; --stream-out) stream=$a ;; esac
  prev=$a
done
for a in "$@"; do printf '%s\n' "$a"; done > "$log/argv"
printf 'dsq=%s storm=%s placed=%s\n' "${MONTAUK_SCX_DSQ-}" "${MONTAUK_SCX_STORM-}" "${MONTAUK_SCX_PLACED-}" > "$log/env"
trap 'exit 0' INT
[ -n "$out" ] && printf events > "$out"
[ -n "$stream" ] && printf events > "$stream"
: > "$log/montauk_2026-12-25_17.prom"
while :; do sleep 0.05; done
"#;

#[test]
fn a_pass_runs_each_cell_as_its_file_spells_it_and_keeps_what_it_left_unread() {
    let dir = fixture("inside");
    let file = dir.join("t.toml");
    fs::write(&file, BENCH).unwrap();
    let into = dir.join("pass");
    let out = inside(&dir, None, &[file.to_str().unwrap(), "--into", into.to_str().unwrap(), "--no-trace", "--iterations", "2", "--label", "old"]);
    let log = text(&out.stdout) + &text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert!(log.contains("MACHINE: Linux ") && log.contains("ARM: old, sched_ext runs eevdf\n"), "{log}");

    let pass = Unread::read(&into).unwrap();
    assert_eq!(pass.scheduler, "eevdf", "the arm is what sched_ext ran, whatever the pass was labelled");
    let online = fs::read_to_string("/sys/devices/system/cpu/online").unwrap();
    assert_eq!(pass.machine.cpus, prism_host::parse_list(&online).len());
    assert_eq!(pass.machine.release, fs::read_to_string("/proc/sys/kernel/osrelease").unwrap().trim());
    assert!(pass.machine.threads >= 1 && pass.machine.nodes >= 1, "{:?}", pass.machine);
    assert_eq!(pass.ejected, None);
    let names: Vec<&str> = pass.cells.iter().map(|c| c.cell.as_str()).collect();
    assert_eq!(names, ["plain", "traced", "built"], "every cell it came to, in the bench's order");
    assert_eq!(pass.cells[2].skipped.as_deref(), Some("no --cmd given"));
    assert!(pass.cells[2].iterations.is_empty() && pass.cells[2].draws.is_empty());

    let bench = parse(BENCH).unwrap();
    let plain = &pass.cells[0];
    assert!(plain.draws.is_empty() && pass.cells[1].draws.is_empty(), "--no-trace takes every draw away");
    assert_eq!(plain.iterations.iter().map(|k| k.dir.as_str()).collect::<Vec<_>>(), ["plain/1", "plain/2"]);
    for kept in &plain.iterations {
        let run = kept.run(&into).unwrap();
        assert!(run.failures.is_empty() && kept.gone.is_none(), "{:?}", run.failures);
        assert_eq!(run.statuses["st"], [3]);
        assert_eq!(number(&take(&bench.cells[0], &run.series, &[]).unwrap().readings, "a_mean"), 6.0);
    }
    assert_eq!(pass.cells[1].iterations.len(), 2);
    assert!(!into.join("plain").join("primed").exists());
}

#[test]
fn a_draw_records_under_its_cell_s_trace_table_and_its_events_leave_by_the_port_it_is_given() {
    let dir = fixture("inside-draw");
    program(&dir.join("bin").join("montauk"), TRACER);
    let file = dir.join("t.toml");
    fs::write(&file, BENCH).unwrap();
    let (into, port) = (dir.join("pass"), dir.join("port0"));
    let me = std::process::id().to_string();
    let words = [file.to_str().unwrap(), "--into", into.to_str().unwrap(), "--cells", "traced", "--probes", "storm", "--scheduler-pid", &me, "--draw-port", port.to_str().unwrap()];
    let out = inside(&dir, Some("prism_test"), &words);
    let log = text(&out.stdout) + &text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");

    let pass = Unread::read(&into).unwrap();
    assert_eq!(pass.scheduler, "prism_test");
    let cell = &pass.cells[0];
    assert_eq!((cell.cell.as_str(), cell.draws.len(), cell.iterations.len()), ("traced", 1, 1));
    let draw = &cell.draws[0];
    assert_eq!((draw.stream, draw.not_recorded.as_deref(), draw.montauk.as_deref()), (Some(0), None, None), "{log}");
    assert_eq!(draw.load, pass.machine.cpus, "no CPU is montauk's alone where the table asks for none");
    assert!(!draw.beside.is_empty(), "the threads that ran beside PRISM as it began");
    assert_eq!(draw.ran.dir, "traced/draw");
    let at = into.join("traced").join("draw");
    assert_eq!(fs::read_to_string(&port).unwrap(), "events", "the events left by the port");
    assert!(!at.join("events.bin").exists(), "and none is kept in the draw's folder");
    assert!(at.join("montauk_2026-12-25_17.prom").is_file() && at.join("montauk.log").is_file(), "montauk's scrapes and what it printed are");

    let argv = fs::read_to_string(at.join("argv")).unwrap();
    let said: Vec<&str> = argv.lines().collect();
    let after = |flag: &str| said.iter().position(|w| *w == flag).map(|i| said[i + 1]);
    let comm = fs::read_to_string(format!("/proc/{me}/comm")).unwrap();
    assert_eq!(after("--trace"), Some(format!("prism-,{}", comm.trim()).as_str()), "the scheduler's process is traced by its name");
    assert_eq!(after("--trace-classes"), Some("sched,comm"));
    assert_eq!(after("--stream-out"), port.to_str());
    assert!(said.contains(&"--sched-detail") && !said.contains(&"--trace-out"), "{argv}");
    assert_eq!(fs::read_to_string(at.join("env")).unwrap(), "dsq=1 storm=1 placed=\n", "the cell's own probes and the command line's beside them");

    // The draw ran the cell's drawn words and the timed run its own.
    let bench = parse(BENCH).unwrap();
    let drawn = take(&bench.cells[1], &draw.ran.run(&into).unwrap().series, &[]).unwrap();
    let timed = take(&bench.cells[1], &cell.iterations[0].run(&into).unwrap().series, &[]).unwrap();
    assert_eq!((number(&drawn.readings, "a_mean"), number(&timed.readings, "a_mean")), (2.0, 7.0));
    assert!(fs::read_to_string(into.join(PASS)).unwrap().contains("\"traced/draw/p-a-0.txt\""));
}

#[test]
fn a_pass_reads_its_scheduler_s_maps_where_the_kernel_lets_it_and_keeps_why_where_it_does_not() {
    let dir = fixture("inside-maps");
    let file = dir.join("t.toml");
    // The plain cell names a field of its own, and the command line two,
    // one of them the cell's.
    fs::write(&file, BENCH.replacen("title = \"PLAIN\"\n", "title = \"PLAIN\"\nmaps = [\"knobs.slice_ns\"]\n", 1)).unwrap();
    let bench = file.to_str().unwrap();
    let pass_of = |into: &Path, ops: Option<&str>| {
        let words = [bench, "--into", into.to_str().unwrap(), "--no-trace", "--cells", "plain,traced", "--maps", "ring,knobs.slice_ns"];
        let out = inside(&dir, ops, &words);
        let log = text(&out.stdout) + &text(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{log}");
        (Unread::read(into).unwrap(), log)
    };
    // Under a scheduler each run asks the kernel for its maps. A case is
    // not root, so the kernel refuses: The run goes on, and what it kept
    // says why nothing was read of each field.
    let (pass, log) = pass_of(&dir.join("loaded"), Some("prism_test"));
    let why = "the kernel's BPF links are root's to read";
    assert!(log.contains(&format!("C: no map is read: {why}\n")), "{log}");
    let unread = |of: &str| KeptMap { of: of.into(), file: None, unread: Some(why.into()) };
    let (plain, traced) = (&pass.cells[0].iterations[0], &pass.cells[1].iterations[0]);
    assert_eq!(plain.mapped, [unread("knobs.slice_ns"), unread("ring")], "the cell's own, then the command line's it does not name");
    assert_eq!(traced.mapped, [unread("ring"), unread("knobs.slice_ns")], "a cell that names none reads the command line's");
    assert!(plain.failures.is_empty() && plain.gone.is_none(), "a field that is not read fails no run: {:?}", plain.failures);
    assert!(!dir.join("loaded").join("plain").join("1").join("maps").exists(), "no file is made for a field that is not read");
    // The kernel's own scheduler has no map: Nothing is asked, and nothing
    // is said or kept of one.
    let (pass, log) = pass_of(&dir.join("own"), None);
    assert!(pass.cells.iter().all(|c| c.iterations.iter().all(|k| k.mapped.is_empty())), "{pass:?}");
    assert!(!log.contains("no map is read") && !log.contains("is not read"), "{log}");
    // A word that is no field of a map is refused before a cell runs.
    let refused = dir.join("refused");
    for (given, why) in [
        ("knobs.slice-ns", "--maps: 'knobs.slice-ns': a map's field is MAP or MAP.FIELD, as the scheduler's source names them"),
        ("ring,ring", "--maps: 'ring' is named twice"),
        (",", "--maps: it names no field of a map, as in MAP.FIELD"),
    ] {
        let out = inside(&dir, Some("prism_test"), &[bench, "--into", refused.to_str().unwrap(), "--no-trace", "--maps", given]);
        let said = text(&out.stdout) + &text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{given}: {said}");
        assert!(said.contains(why), "{given}: {said}");
    }
    assert!(!refused.exists(), "nothing is kept of a pass that did not start");
}

#[test]
fn a_pass_that_cannot_start_says_why_and_keeps_nothing() {
    let dir = fixture("inside-refused");
    let file = dir.join("t.toml");
    fs::write(&file, BENCH).unwrap();
    let (bench, into) = (file.to_str().unwrap(), dir.join("pass"));
    let into = into.to_str().unwrap();
    let me = std::process::id().to_string();
    let cases: [(&[&str], &str); 9] = [
        (&[], "inside takes a bench file"),
        (&[bench], "inside takes --into DIR, the folder the pass is kept in"),
        (&[bench, "--into", into, "--cells", "none"], "--cells: t has no cell none (plain, traced, built)"),
        (&[bench, "--into", into, "--iterations", "0"], "--iterations 0: a whole number, 1 or more"),
        (&[bench, "--into", into, "--probes", "kicks"], "--probes: no probe set kicks: storm, resched, dsq, placed"),
        (&[bench, "--into", into, "--probes", "dsq", "--no-trace"], "--probes arms the recorded draws, which --no-trace takes away"),
        (&["/nowhere/t.toml", "--into", into], "/nowhere/t.toml: No such file or directory"),
        (&[bench, "--into", into, "--scheduler-pid", "first"], "--scheduler-pid first: a process's number"),
        // A scheduler that left before its pass began would be timed as
        // itself: The pass is the kernel's own, and is refused under a
        // scheduler's name.
        (&[bench, "--into", into, "--no-trace", "--scheduler-pid", &me], "is named and sched_ext runs no scheduler: The pass would time the kernel's own under its name"),
    ];
    for (words, why) in cases {
        let out = inside(&dir, None, words);
        let said = text(&out.stdout) + &text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{words:?}: {said}");
        assert!(said.contains(why), "{words:?}: {said}");
    }
    // A bench whose run does more around its arms than a guest's first
    // process leaves room for is the box's alone.
    let own = dir.join("own.toml");
    fs::write(&own, format!("install_montauk = true\n{BENCH}")).unwrap();
    let out = inside(&dir, None, &[own.to_str().unwrap(), "--into", into, "--no-trace"]);
    let said = text(&out.stdout) + &text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("t installs a montauk of its own, which a pass in a guest does not: It runs on the box"), "{said}");
    assert!(!Path::new(into).exists(), "nothing is kept of a pass that did not start");
    // A draw with no montauk to record it is refused before a cell runs.
    let bare = inside(&dir, None, &[bench, "--into", into]);
    let path_without = std::env::var("PATH").unwrap_or_default().split(':').any(|d| Path::new(d).join("montauk").is_file());
    if !path_without {
        assert!(text(&bare.stdout).contains("the recorded draws need montauk"), "{}", text(&bare.stdout));
    }
}
