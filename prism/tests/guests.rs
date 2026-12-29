//! prism vm run over a ticket that names a bench, as a user runs it: The
//! binary itself, with the lane's stand-ins for what a ticket builds from
//! and boots. The guest the stand-in QEMU plays does what the guest's first
//! process does in its bench phase: It takes the bench, its words, its
//! scheduler and PRISM's own binary out of the image it was booted with,
//! runs that binary's guest half on them under what the cell's scheduler
//! would have sched_ext run, sends what the pass kept and powers off. So
//! the pass the box reads is one the binary made, from the file the ticket
//! named. PRISM keeps its runs, its builds and the box's lock in folders of
//! the user's, so the case puts folders of its own over them, in a mount
//! namespace nothing else sees.
#[path = "../../lanes/vm/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{MKFS, QEMU, QEMU_IMG, compile, fixture, image_needs, kept, program, stand_in};
use prism_bench::{PASS, Unread};
use prism_core::sha256;
use prism_core::user::User;

/// What puts the case's folders in place, each named with the place it
/// takes, and starts the rest of its words as the user again.
const APART: &str = r#"u=$1; g=$2; shift 2
while [ "$1" != -- ]; do mkdir -p "$1" "$2" && mount --bind "$1" "$2" || exit 99; shift 2; done
shift
exec unshare -U --map-user="$u" --map-group="$g" "$@""#;

/// prism vm for the case in `dir`.
fn vm(dir: &Path, words: &[&str]) -> Output {
    let me = User::invoking().expect("the invoking user");
    let (uid, gid) = (me.uid.to_string(), me.gid.to_string());
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new("unshare");
    cmd.args(["-Urm", "sh", "-c", APART, "sh", &uid, &gid]);
    for (own, place) in [("cache", me.home.join(".cache/prism")), ("tmp", "/tmp/prism".into()), ("build", "/tmp/PRISM-build".into())] {
        cmd.arg(dir.join(own)).arg(place);
    }
    cmd.arg("--").arg(env!("CARGO_BIN_EXE_prism")).arg("vm").args(words);
    cmd.env("PATH", path).env("XDG_RUNTIME_DIR", dir.join("run")).env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env_remove("PRISM_CHILD").env_remove("PRISM_FLOOR").env_remove("PRISM_LOG");
    cmd.output().expect("unshare, of util-linux")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Where the case has what PRISM named `path`, a file of its runs or of
/// its reports.
fn own(dir: &Path, path: &str) -> PathBuf {
    let me = User::invoking().expect("the invoking user");
    let cache = format!("{}/", me.home.join(".cache/prism").display());
    match (path.strip_prefix(&cache), path.strip_prefix("/tmp/prism/")) {
        (Some(rel), _) => dir.join("cache").join(rel),
        (None, Some(rel)) => dir.join("tmp").join(rel),
        (None, None) => panic!("{path} is in neither folder of PRISM's"),
    }
}

/// Each string under `key` in the one document PRISM printed, in order.
fn strings(doc: &str, key: &str) -> Vec<String> {
    let lead = format!("\"{key}\":");
    let mut found = Vec::new();
    for (at, _) in doc.match_indices(&lead) {
        let rest = &doc[at + lead.len()..];
        let (list, rest) = match rest.strip_prefix('[') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let end = if list { rest.find(']').expect("the list's end") } else { rest.find([',', '}']).expect("the value's end") };
        found.extend(rest[..end].split(',').filter_map(|word| word.trim().strip_prefix('"')?.strip_suffix('"')).map(String::from));
    }
    found
}

/// Two cells that run, the second with a trace table and one reading the
/// box's montauk takes of its capture, and one that runs only with a
/// command no guest is given.
const BENCH: &str = r#"name = "t"
title = "T"
iterations = 1

[[draw_reading]]
name = "exits"
label = "EXITS"
query = ["--select", "exit"]
stat = "n"

[[cell]]
name = "plain"
title = "PLAIN"

[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "printf '4\n5\n9\n'"], series = "a" }]

[[cell.reading]]
name = "a_mean"
label = "MEAN"
of = "a"
stat = "mean"

[[cell]]
name = "traced"
title = "TRACED"

[cell.trace]
pattern = "prism-,{scheduler}"
classes = "exec,exit,comm"

[[cell.phase]]
name = "p"
proc = [{ run = ["sh", "-c", "echo 7"], draw = ["sh", "-c", "echo 2"], series = "a" }]

[[cell.reading]]
name = "a_mean"
label = "MEAN"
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

/// montauk --trace as the guest runs it: Writes down what it was given,
/// attaches, writes its events where it was told and ends on SIGINT.
const TRACER: &str = r#"#!/bin/sh
prev= log= out= stream=
for a in "$@"; do
  case "$prev" in --log) log=$a ;; --trace-out) out=$a ;; --stream-out) stream=$a ;; esac
  prev=$a
done
for a in "$@"; do printf '%s\n' "$a"; done > "$log/argv"
printf 'dsq=%s storm=%s\n' "${MONTAUK_SCX_DSQ-}" "${MONTAUK_SCX_STORM-}" > "$log/env"
trap 'exit 0' INT
[ -n "$out" ] && printf events > "$out"
[ -n "$stream" ] && printf events > "$stream"
: > "$log/montauk_2026-12-25_17.prom"
while :; do sleep 0.05; done
"#;

/// The box's montauk as it reads a capture: It keeps what it was asked and
/// answers the counts and the one statistic the case's bench takes, with
/// no row of anything served, each in the shape montauk's --json gives.
const ANALYZER: &str = r#"#!/usr/bin/python3 -I
import json, os, sys
state = "@STATE@"
argv = sys.argv[1:]
with open(os.path.join(state, "montauk.log"), "a") as f:
    f.write(" ".join(argv) + "\n")
if argv[:1] != ["--analyze"] or not os.path.exists(argv[1]):
    sys.stderr.write("montauk: %s is no capture\n" % " ".join(argv[1:2]))
    sys.exit(3)
if "--rows" in argv:
    print(json.dumps({"rows": []}))
elif "--count" in argv:
    print(json.dumps({"columns": ["n"], "rows": [[0 if "--subtract" in argv else 2]]}))
elif "--stats" in argv:
    print(json.dumps({"stats": {"n": 2}}))
else:
    sys.stderr.write("montauk: the stand-in reads no more of a capture\n")
    sys.exit(3)
"#;

/// The guest each cell boots, played inside the stand-in QEMU.
const GUEST: &str = r#"
import subprocess
write(console, "Linux version 7.3.8-test\n")
# Every archive of the image it booted, end to end as the kernel unpacks
# them: A later entry over an earlier, each archive from a fourth byte.
def unpacked(data):
    at, held = 0, {}
    while at < len(data):
        if data[at] == 0:
            at += 1
            continue
        assert at % 4 == 0 and data[at:at + 6] == b"070701", at
        size, named = int(data[at + 54:at + 62], 16), int(data[at + 94:at + 102], 16)
        name = data[at + 110:at + 110 + named - 1].decode()
        body = (at + 110 + named + 3) & ~3
        at = (body + size + 3) & ~3
        if name != "TRAILER!!!":
            held[name] = data[body:body + size]
    return held
with open(argv[argv.index("-initrd") + 1], "rb") as f:
    held = unpacked(f.read())
conf = dict(line.split("=", 1) for line in held["etc/vmm/sched.conf"].decode().splitlines())
own = conf["kind"] == "none"
root = os.path.join(state, "guest-%s-%d" % (cell, os.getpid()))
for folder in ("bin", "run", "sched_ext"):
    os.makedirs(os.path.join(root, folder))
def placed(name, to, mode):
    with open(to, "wb") as f:
        f.write(held[name])
    os.chmod(to, mode)
    return to
prism = placed("bin/prism", os.path.join(root, "bin", "prism"), 0o755)
bench = placed("etc/vmm/bench.toml", os.path.join(root, "bench.toml"), 0o644)
words = held["etc/vmm/bench.words"].decode().splitlines()
kept("words-" + cell, "\x1f".join(words))
# What sched_ext runs is the cell's scheduler, attached and left running.
sched_ext = os.path.join(root, "sched_ext")
with open(os.path.join(sched_ext, "state"), "w") as f:
    f.write("disabled\n" if own else "enabled\n")
scheduler = None
if not own:
    os.makedirs(os.path.join(sched_ext, "root"))
    with open(os.path.join(sched_ext, "root", "ops"), "w") as f:
        f.write(conf["ops"] + "\n")
    binary = conf["binary"].lstrip("/")
    scheduler = subprocess.Popen([placed(binary, os.path.join(root, binary), 0o755)])
passed, log = os.path.join(root, "pass"), os.path.join(root, "phase-bench.log")
under = 'mount --bind "$1" /sys/kernel/sched_ext || exit 99\nu=$2; g=$3; shift 3\nexec unshare -U --map-user="$u" --map-group="$g" "$@"'
run = ["unshare", "-Urm", "sh", "-c", under, "sh", sched_ext, str(os.getuid()), str(os.getgid())]
run += [prism, "vm", "inside", bench, "--into", passed] + words + ["--label", conf["label"]]
if scheduler:
    run += ["--scheduler-pid", str(scheduler.pid)]
draws = files("stream")[1:]
for port in draws:
    run += ["--draw-port", port]
env = {key: value for key, value in os.environ.items() if not key.startswith("PRISM_")}
env["PATH"] = os.path.join(state, "guest-bin") + ":" + env["PATH"]
env["XDG_RUNTIME_DIR"] = os.path.join(root, "run")
rc = 127
if not os.path.exists(os.path.join(state, "keeps-nothing")):
    with open(log, "wb") as f:
        rc = subprocess.run(run, env=env, stdout=f, stderr=f).returncode
if scheduler:
    scheduler.kill()
    scheduler.wait()
# A guest whose kernel let its PRISM read the scheduler's maps, which no
# case's does: The samples of one field, kept as that PRISM keeps them.
if rc == 0 and os.path.exists(os.path.join(state, "reads-maps")):
    import json
    with open(os.path.join(passed, "pass.json")) as f:
        doc = json.load(f)
    for ran in doc["cells"]:
        for run_kept in ran["iterations"]:
            for field in run_kept["mapped"]:
                if field["of"] != "knobs.slice_ns":
                    continue
                name = os.path.join(run_kept["dir"], "maps", field["of"] + ".txt")
                os.makedirs(os.path.dirname(os.path.join(passed, name)))
                with open(os.path.join(passed, name), "w") as f:
                    f.write("0.000 0 0 100\n0.000 0 1 200\n1.000 0 0 200\n1.000 0 1 200\n1.004 0 0 300\n")
                field["file"], field["unread"] = name, None
    with open(os.path.join(passed, "pass.json"), "w") as f:
        json.dump(doc, f)
def record(data):
    with open(ports[1], "ab") as f:
        f.write(data)
def kv(key, value):
    record(("@@KV %s=%s\n" % (key, value)).encode())
def sent(name, path):
    with open(path, "rb") as f:
        body = f.read()
    record(("@@FILE %s %d full\n" % (name, len(body))).encode() + body + b"\n")
kv("phase.attach.result", "skip" if own else "ok")
kv("bench.draw_ports", len(draws))
count = 0
for folder, _, names in sorted(os.walk(passed)):
    for name in sorted(names):
        sent("bench/" + os.path.relpath(os.path.join(folder, name), passed), os.path.join(folder, name))
        count += 1
kv("bench.files", count)
kv("health.bench.state", "disabled" if own else "enabled")
kv("health.bench.ops", "" if own else conf["ops"])
if not own:
    kv("health.bench.alive", "yes")
kv("phase.bench.result", "ok" if rc == 0 else "fail")
kv("phase.bench.detail", "prism rc=%d, %d files" % (rc, count))
if os.path.exists(log):
    sent("phase-bench.log", log)
kv("phase.detach.result", "skip" if own else "ok")
record(b"@@END\n")
shutdown("guest-shutdown")
"#;

/// A directory for the case: The stand-ins, a montauk for the box and one
/// for the guest, the guest the stand-in QEMU plays, an image kernel, a
/// scheduler that is a file, the bench and a ticket of two cells that names
/// no bench of its own.
fn staged(name: &str) -> PathBuf {
    let dir = fixture(&format!("vm-guests-{name}"));
    image_needs(&dir);
    for (tool, body) in [("qemu-system-x86_64", QEMU), ("qemu-img", QEMU_IMG), ("mkfs.ext4", MKFS), ("montauk.py", ANALYZER)] {
        stand_in(&dir, tool, body);
    }
    // An image takes the box's montauk as a program and the libraries it
    // loads, so the box's is one, and its work the script's beside it.
    let script = dir.join("bin/montauk.py");
    compile(&dir.join("bin/montauk"), &format!("#include <unistd.h>\nint main(int c, char **v) {{ (void)c; execv(\"{}\", v); return 127; }}\n", script.display()));
    program(&dir.join("state/guest-bin/montauk"), TRACER);
    fs::write(dir.join("state/guest.py"), GUEST).unwrap();
    fs::create_dir_all(dir.join("boot")).unwrap();
    fs::write(dir.join("boot/vmlinuz"), "an image the stand-in boots\n").unwrap();
    compile(&dir.join("have/sched"), "#include <unistd.h>\nint main(void) { pause(); return 0; }\n");
    fs::write(dir.join("t.toml"), BENCH).unwrap();
    let ticket = format!(
        "[ticket]\nid = \"prism-cli/bench#1\"\n[run]\nsmp = 4\nthreads = 1\nmem = \"1G\"\nphases = [\"attach\", \"detach\"]\n\
         [[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{0}/boot/vmlinuz\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n\
         [[scheduler]]\nlabel = \"new\"\nkind = \"binary\"\nbinary = \"{0}/have/sched\"\nops = \"sched\"\n\
         [[expect]]\nkernels = [\"*\"]\nschedulers = [\"eevdf\"]\nattach = \"skip\"\nphases = \"ok\"\n\
         [[expect]]\nkernels = [\"*\"]\nschedulers = [\"new\"]\nattach = \"ok\"\nphases = \"ok\"\ndetach = \"ok\"\n",
        dir.display()
    );
    fs::write(dir.join("ticket.toml"), ticket).unwrap();
    dir
}

#[test]
fn a_ticket_s_bench_runs_in_each_cell_s_guest_and_the_box_reads_each_kernel_s_passes_as_one_run() {
    let dir = staged("run");
    let (ticket, bench) = (dir.join("ticket.toml").display().to_string(), dir.join("t.toml").display().to_string());
    let out = vm(&dir, &["run", &ticket, "--bench", &bench, "--iterations", "2", "--probes", "storm", "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    assert!(log.contains("[INFO]   BENCH: t, cells plain, traced, built, 2 iterations, 1 draw recorded a boot\n"), "{log}");
    assert!(!log.contains("[WARN]") && !log.contains("[ERROR]"), "{log}");

    // Each cell booted once, on an image that held PRISM's own binary, the
    // bench and the words the ticket's command line gave it.
    assert_eq!(kept(&dir, "qemu.argv").len(), 2);
    for cell in ["stock__eevdf__rep0", "stock__new__rep0"] {
        assert_eq!(kept(&dir, &format!("words-{cell}")), ["--cells\x1fplain,traced,built\x1f--iterations\x1f2\x1f--probes\x1fstorm"]);
    }
    assert_eq!((strings(&doc, "verdict"), strings(&doc, "phases")), (vec!["MATCH".to_string(); 2], vec!["ok".to_string(); 2]), "{doc}");

    // One run a kernel, its schedulers the arms: The document names its
    // report and a .prom an iteration, beside the ticket's own.
    let report_at = strings(&doc, "report").pop().expect("the bench's report");
    let run = Path::new(&report_at).file_stem().and_then(|stem| stem.to_str()).expect("the run's name").to_string();
    assert!(run.starts_with("prism-t-") && run.ends_with("-guest-stock"), "{run}");
    let metrics = strings(&doc, "metrics");
    assert_eq!(metrics, [1, 2].map(|n| report_at.replace(".log", &format!("-{n}.prom"))));
    let bench_said = format!("\"bench\":{{\"name\":\"t\",\"held\":true,\"runs\":[{{\"kernel\":\"stock\",\"report\":\"{report_at}\",\"metrics\":[\"{}\",\"{}\"]}}]}},\"held\":true}}\n", metrics[0], metrics[1]);
    assert!(doc.ends_with(&bench_said), "{doc}");

    // Each pass lies in its arm's folder as a pass of the box's does, under
    // what sched_ext ran in its guest and at the width its guest's kernel
    // showed, which here is this machine's.
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len();
    let arm = |under: &str| dir.join("tmp").join(under).join(&run).join(format!("{online}c"));
    let (eevdf, new) = (arm("eevdf"), arm("sched/new"));
    let (unloaded, loaded) = (Unread::read(&eevdf).expect("the kernel's own pass"), Unread::read(&new).expect("the scheduler's pass"));
    assert_eq!((unloaded.scheduler.as_str(), loaded.scheduler.as_str()), ("eevdf", "sched"));
    assert_eq!(unloaded.machine, loaded.machine);
    assert!(eevdf.join(PASS).is_file() && new.join("plain/2/p-a-0.txt").is_file());
    assert_eq!(fs::read_dir(dir.join("tmp/vm-matrix/passes")).unwrap().count(), 0, "no pass is left where its boot laid it");
    assert_eq!(fs::read_dir(dir.join("tmp/vm-matrix/captures/prism-cli-bench-1")).unwrap().count(), 0, "each run's own image and its draws' files go with the run");

    // A draw recorded under its cell's own trace table with the ticket's
    // probes beside it, the scheduler's process traced by its name, and its
    // capture, which left the guest by a port, put with its recording.
    for (at, traced) in [(&eevdf, "prism-"), (&new, "prism-,sched")] {
        let draw = at.join("traced/draw");
        assert_eq!(fs::read_to_string(draw.join("events.bin")).unwrap(), "events");
        assert!(!at.join("capture-0.bin").exists());
        let argv = fs::read_to_string(draw.join("argv")).unwrap();
        let said: Vec<&str> = argv.lines().collect();
        let after = |flag: &str| said.iter().position(|w| *w == flag).map(|i| said[i + 1]);
        assert_eq!((after("--trace"), after("--trace-classes")), (Some(traced), Some("exec,exit,comm")), "{argv}");
        assert!(after("--stream-out").is_some_and(|port| port.ends_with(".draw0.bin")) && !said.contains(&"--trace-out"), "{argv}");
        assert_eq!(fs::read_to_string(draw.join("env")).unwrap(), "dsq= storm=1\n");
    }
    // The box's montauk read each capture where it was put, and nothing else.
    let asked = kept(&dir, "montauk.log");
    for under in ["eevdf", "sched/new"] {
        let draw = format!("/tmp/prism/{under}/{run}/{online}c/traced/draw");
        for words in ["/events.bin --select exit --count --json", "/events.bin --select exec --subtract exit --on pid=pid --count --json", " --rows --json", "/events.bin --select exit --stats n --json"] {
            assert!(asked.contains(&format!("--analyze {draw}{words}")), "{words}: {asked:#?}");
        }
    }
    assert_eq!(asked.len(), 8, "{asked:#?}");
    assert!(log.contains(&format!("TRACED [sched (new)] {online}C: 2 processes ended in the recording, none that ran an image left running\n")), "{log}");

    // The report is the bench's own, headed by what the ticket asked for
    // and what the guest's kernel showed, each arm's build beside it.
    let binary = sha256::hex_of_file(&dir.join("have/sched")).unwrap();
    let report = fs::read_to_string(own(&dir, &report_at)).unwrap();
    let head = format!(
        "PRISM T\nPRISM:       {}\nTICKET:      prism-cli/bench#1\nKERNEL:      stock\nTOPOLOGY:    1x4x1\nGUEST:       {}\nITERATIONS:  2\nMAX CPUS:    {online}\n\
         BUILD:       sched (new): binary {}\n\n[{online} CORES]\n",
        env!("CARGO_PKG_VERSION"),
        loaded.machine.said(),
        &binary[..12]
    );
    assert!(report.starts_with(&head), "{report}");
    let tables = format!(
        "PLAIN\nSCHEDULER                        STATUS       MEAN\neevdf                                OK          6\nsched (new)                          OK          6\n\n\
         TRACED\nSCHEDULER                        STATUS       MEAN\neevdf                                OK          7\nsched (new)                          OK          7\n\n\
         RECORDED TRACED, {online} CORES (TRACED: NOT COMPARABLE TO THE TIMED CELL)\nLOAD ON {online} CPUS\n\
         READING                           eevdf sched (new)\nMEAN                                  2           2\nEXITS                                 2           2\n\n\
         BUILT\nSCHEDULER                        STATUS\neevdf                           SKIPPED\nsched (new)                     SKIPPED\n"
    );
    assert!(report.contains(&tables), "{report}");
    assert!(log.contains(&tables), "the report is shown as it is written:\n{log}");

    // Every row of its .prom says which kernel and which machine it is of,
    // so no comparison pools a guest's rows with the box's unasked.
    let first = fs::read_to_string(own(&dir, &metrics[0])).unwrap();
    let has = |prom: &str, line: String| assert!(prom.lines().any(|l| l == line), "no {line} in:\n{prom}");
    let row = |family: &str, arm: &str, cell: &str, value: u32| format!("prism_t_{family}{{scheduler=\"{arm}\",cores=\"{online}\",kernel=\"stock\",topology=\"1x4x1\",cell=\"{cell}\"}} {value}");
    for arm in ["eevdf", "sched (new)"] {
        for (family, cell, value) in [("a_mean", "plain", 6), ("a_mean", "traced", 7), ("held", "plain", 1), ("survived", "traced", 1), ("recorded", "traced", 1), ("recorded_a_mean", "traced", 2), ("recorded_exits", "traced", 2)] {
            has(&first, row(family, arm, cell, value));
        }
    }
    let info = |n: u32| {
        format!(
            "prism_t_info{{prism_version=\"{}\",ticket=\"prism-cli/bench#1\",kernel=\"stock\",topology=\"1x4x1\",guest=\"{}\",iteration=\"{n}\",iterations=\"2\"}} 1",
            env!("CARGO_PKG_VERSION"),
            loaded.machine.said()
        )
    };
    has(&first, info(1));
    has(&first, format!("prism_arm{{scheduler=\"sched (new)\",binary=\"{binary}\"}} 1"));
    assert!(!first.contains("prism_arm{scheduler=\"eevdf\"") && !first.contains("cell=\"built\""), "{first}");
    let second = fs::read_to_string(own(&dir, &metrics[1])).unwrap();
    has(&second, info(2));
    has(&second, row("a_mean", "sched (new)", "traced", 7));
    assert!(!second.contains("prism_t_recorded"), "the first .prom alone carries the draws:\n{second}");

    // The fields of the scheduler's maps the ticket names reach each guest
    // with its words, and the box sums up what a guest kept of them: Each
    // field's samples by sublimation, and why one was not read. The guest
    // here is one whose kernel let its PRISM read a field and not another.
    fs::write(dir.join("state/reads-maps"), "").unwrap();
    let out = vm(&dir, &["run", &ticket, "--bench", &bench, "--cells", "plain", "--no-trace", "--maps", "knobs.slice_ns,ring", "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    assert!(!log.contains("guest base: building"), "the images are built once:\n{log}");
    fs::remove_file(dir.join("state/reads-maps")).unwrap();
    for cell in ["stock__eevdf__rep0", "stock__new__rep0"] {
        assert_eq!(kept(&dir, &format!("words-{cell}")).last().map(String::as_str), Some("--cells\x1fplain\x1f--iterations\x1f1\x1f--maps\x1fknobs.slice_ns,ring\x1f--no-trace"));
    }
    let report = fs::read_to_string(own(&dir, &strings(&doc, "report").pop().expect("the bench's report"))).unwrap();
    let lines: Vec<&str> = report.lines().collect();
    let at = lines.iter().position(|l| *l == "MAPS OF sched (new), a sample a second over each timed run").unwrap_or_else(|| panic!("{report}"));
    let words = |line: &str| line.split_whitespace().map(String::from).collect::<Vec<_>>();
    assert_eq!(words(lines[at + 1]), ["FIELD", "N", "MIN", "Q25", "MEDIAN", "Q75", "MAX", "MEAN", "STDEV"], "{report}");
    assert_eq!(words(lines[at + 2]), ["knobs.slice_ns", "5", "100", "200", "200", "200", "300", "200", "70.711"], "{report}");
    assert_eq!(lines[at + 3], "ring: not read: the kernel's BPF links are root's to read", "{report}");
    assert!(!report.contains("MAPS OF eevdf"), "the kernel's own scheduler has no map to read:\n{report}");
    let prom = fs::read_to_string(own(&dir, &strings(&doc, "metrics").pop().expect("the bench's metrics"))).unwrap();
    let gauge = |stat: &str, value: &str| {
        format!("prism_t_map{{scheduler=\"sched (new)\",cores=\"{online}\",kernel=\"stock\",topology=\"1x4x1\",cell=\"plain\",map=\"knobs\",field=\"slice_ns\",stat=\"{stat}\"}} {value}")
    };
    for (stat, value) in [("n", "5"), ("min", "100"), ("q50", "200"), ("max", "300"), ("mean", "200")] {
        has(&prom, gauge(stat, value));
    }
    assert_eq!(prom.lines().filter(|l| l.starts_with("prism_t_map{")).count(), 8, "a field that was not read has no gauge:\n{prom}");
    assert_eq!(kept(&dir, "montauk.log").len(), 8, "a run that records no draw asks the box's montauk nothing");

    // A guest whose PRISM never ran keeps no pass: Its arm is out of the
    // run and said to be, the ticket's cell is no match, and neither holds.
    fs::write(dir.join("state/keeps-nothing"), "").unwrap();
    let out = vm(&dir, &["run", &ticket, "--bench", &bench, "--only-scheduler", "new", "--no-trace", "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(1), "{log}{doc}");
    assert!(!log.contains("guest base: building"), "the images are built once:\n{log}");
    assert_eq!((kept(&dir, "qemu.argv").len(), kept(&dir, "words-stock__new__rep0").last().map(String::as_str)), (5, Some("--cells\x1fplain,traced,built\x1f--iterations\x1f1\x1f--no-trace")));
    assert!(log.contains("[ERROR]  sched (new): its guest kept no pass: ") && log.contains("[ERROR]  the bench t did not hold in every guest: Its reports say where\n"), "{log}");
    assert_eq!(strings(&doc, "verdict"), ["MISMATCH"], "{doc}");
    assert!(doc.contains("\"bench\":{\"name\":\"t\",\"held\":false,\"runs\":[{\"kernel\":\"stock\",\"report\":\"") && doc.ends_with("\"held\":false}\n"), "{doc}");
    let report = fs::read_to_string(own(&dir, &strings(&doc, "report").pop().expect("the bench's report"))).unwrap();
    assert!(report.contains("its guest kept no pass"), "{report}");
    assert_eq!(kept(&dir, "montauk.log").len(), 8, "a pass that is not there is asked nothing of");

    // The case's images are a debug build's binary several times over.
    let _ = fs::remove_dir_all(dir.join("cache/vm-matrix/images"));
}
