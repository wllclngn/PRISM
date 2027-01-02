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
//!
//! One case runs the box's own pass beside a ticket's, with no root and
//! nothing loaded: In a user and mount namespace of its own, over a root of
//! its own, PRISM is root, a stand-in scheduler loads by writing sched_ext's
//! files into a folder bound in their place, and a stand-in montauk records.
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{MKFS, PRISM, QEMU, QEMU_IMG, TRACER, compile, fixture, git, image_needs, kept, program, stand_in, text, vm};
use prism_bench::{PASS, Unread};
use prism_core::sha256;
use prism_core::user::User;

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

/// The date a report's head gives, held to the stamp in the name of the
/// file at `path`: The same second, with how far it stood from UTC.
fn dated(report: &str, path: &str) -> String {
    let date = report.lines().find_map(|line| line.strip_prefix("DATE:        ")).unwrap_or_else(|| panic!("no date in:\n{report}"));
    let (second, offset) = date.split_at(date.len().min(19));
    let stamp = second.replace(['-', ':'], "").replace(' ', "-");
    assert!(stamp.len() == 15 && path.contains(&format!("-{stamp}")), "{date} is not the stamp of {path}");
    let zone = offset.as_bytes();
    assert!(zone.len() == 6 && zone[0] == b' ' && (zone[1] == b'+' || zone[1] == b'-') && zone[2..].iter().all(u8::is_ascii_digit), "{date}");
    date.to_string()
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
settle = 0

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

/// What gives a pass of the box's own a root of its own: A tmpfs where every
/// folder on the way to the case's scheduler is the case's, the box's /usr,
/// /etc, /proc, /sys and /dev beside it, and folders of the case's in the
/// place of sched_ext's, of PRISM's runs and of root's home. PRISM runs
/// there from the case's folder, as root.
const ROOTED: &str = r#"R="$1/root"
mount -t tmpfs -o mode=755 none "$R" || exit 99
mkdir "$R/usr" "$R/etc" "$R/proc" "$R/sys" "$R/dev" "$R/tmp" "$R/tmp/prism" "$R/run" "$R/root" "$R/w" "$R/b" "$R/var" || exit 99
ln -s usr/bin "$R/bin" && ln -s usr/bin "$R/sbin" && ln -s usr/lib "$R/lib" && ln -s usr/lib "$R/lib64" || exit 99
for d in usr etc proc sys dev; do mount --rbind "/$d" "$R/$d" || exit 99; done
mount --bind "$1/home" "$R/root" && mount --bind "$1/tmp" "$R/tmp/prism" && mount --bind "$1" "$R/w" && mount --bind "$2" "$R/b" || exit 99
mount --bind "$1/sched_ext" "$R/sys/kernel/sched_ext" || exit 99
shift 2
exec chroot "$R" /usr/bin/env -i PATH=/w/bin:/usr/bin HOME=/root sh -c 'cd /w && exec /b/prism "$@"' sh "$@""#;

/// A scheduler as the box's pass loads one: sched_ext's own word, in the
/// folder that stands in its place, names it until it is told to stop. A
/// wait for it looks as the kernel sends a uevent, and a link renamed in a
/// network namespace sends one there.
const SCHEDULER: &str = r#"#!/bin/sh
@VERSION@
r=/sys/kernel/sched_ext
trap 'rm -f $r/root/ops; echo disabled > $r/state; exit 0' TERM INT
mkdir -p $r/root
echo enabled > $r/state
echo "${0##*/}" > $r/root/ops
ip link set lo name said && ip link set said name lo
while :; do sleep 0.05; done
"#;

/// The box's montauk for a pass of its own: The guest's recorder and the
/// box's reader in one, on a box that tells no temperature and ranks no
/// process, as a guest tells neither.
const BOTH: &str = r#"#!/bin/sh
case "$1" in
  --json) echo '{}' ;;
  --anomalies) echo '{"anomalies":[]}' ;;
  --trace) exec /w/bin/tracer "$@" ;;
  *) exec /w/bin/analyzer "$@" ;;
esac
"#;

/// The case's folder for a pass of the box's own, at /w under its root: The
/// bench, a scheduler that is a script, the one montauk and the sublimation
/// PATH finds, which that root's PATH would not.
fn rooted(dir: &Path) -> PathBuf {
    let host = dir.join("host");
    for folder in ["bin", "home", "tmp", "sched_ext", "state", "root"] {
        fs::create_dir_all(host.join(folder)).unwrap();
    }
    fs::write(host.join("sched_ext/state"), "disabled\n").unwrap();
    fs::write(host.join("t.toml"), BENCH).unwrap();
    // Three schedulers: One that says its version, one that answers the
    // word with nothing and one that takes it for none and loads.
    let scheduler = |asked: &str| SCHEDULER.replace("@VERSION@", asked);
    let schedulers = [("sched", scheduler("[ \"$1\" = --version ] && { echo 'sched 1.2.3'; exit 0; }")), ("mute", scheduler("[ \"$1\" = --version ] && exit 0")), ("deaf", scheduler(":"))];
    let tools = [("montauk", BOTH.to_string()), ("tracer", TRACER.to_string()), ("analyzer", ANALYZER.replace("@STATE@", "/w/state"))];
    for (tool, body) in schedulers.into_iter().chain(tools) {
        program(&host.join("bin").join(tool), &body);
    }
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|folder| folder.join("sublimation")).find(|path| path.is_file());
    fs::copy(found.expect("sublimation on PATH"), host.join("bin/sublimation")).unwrap();
    host
}

/// The machine's own montauk in the place of the stand-in that reads in
/// `host`.
fn read_by_the_machines_montauk(host: &Path) {
    let montauk = prism_core::tools::on_path("montauk").expect("montauk on PATH");
    fs::remove_file(host.join("bin/analyzer")).unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(montauk).unwrap(), host.join("bin/analyzer")).unwrap();
}

/// prism for the case in `host`, as root over a root of its own.
fn boxed(host: &Path, words: &[&str]) -> Output {
    let own = Path::new(PRISM).parent().expect("the folder the binary stands in");
    let mut cmd = Command::new("unshare");
    cmd.args(["-Urmn", "sh", "-c", ROOTED, "sh"]).arg(host).arg(own).args(words);
    cmd.output().expect("unshare, of util-linux")
}

/// A directory for the case: The stand-ins, a montauk for the box and one
/// for the guest, the guest the stand-in QEMU plays, an image kernel, a
/// scheduler that is a file, the bench and a ticket of two cells that names
/// no bench of its own.
fn staged(name: &str) -> PathBuf {
    let dir = fixture(&format!("vm-guests-{name}"));
    image_needs(&dir);
    // Each image holds PRISM's own binary and is digested whole, and two
    // thirds of a debug build's are a debugger's records.
    fs::create_dir_all(dir.join("have")).unwrap();
    let stripped = Command::new("strip").arg("-o").arg(dir.join("have/prism")).arg(PRISM).status();
    assert!(stripped.expect("strip, of binutils").success());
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
    compile(
        &dir.join("have/sched"),
        "#include <stdio.h>\n#include <string.h>\n#include <unistd.h>\n\
         int main(int c, char **v) { if (c > 1 && !strcmp(v[1], \"--version\")) { puts(\"sched 1.2.3\"); return 0; } pause(); return 0; }\n",
    );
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
    assert_eq!(fs::read_dir(dir.join("tmp/vm/passes")).unwrap().count(), 0, "no pass is left where its boot laid it");
    assert_eq!(fs::read_dir(dir.join("tmp/vm/captures/prism-cli-bench-1")).unwrap().count(), 0, "each run's own image and its draws' files go with the run");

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
        assert_eq!(fs::read_to_string(draw.join("env")).unwrap(), "dsq= storm=1 placed=\n");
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
        "PRISM T\nPRISM:       {}\nDATE:        {}\nKERNEL:      stock\nTICKET:      prism-cli/bench#1\nTOPOLOGY:    1x4x1\nGUEST:       {}\nITERATIONS:  2\nMAX CPUS:    {online}\n\
         BUILD:       sched (new): sched 1.2.3, binary {}\n\n[{online} CORES]\n",
        env!("CARGO_PKG_VERSION"),
        dated(&report, &report_at),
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
            "prism_t_info{{prism_version=\"{}\",kernel=\"{}\",ticket=\"prism-cli/bench#1\",topology=\"1x4x1\",guest=\"{}\",iteration=\"{n}\",iterations=\"2\"}} 1",
            env!("CARGO_PKG_VERSION"),
            loaded.machine.release,
            loaded.machine.said()
        )
    };
    has(&first, info(1));
    has(&first, format!("prism_arm{{scheduler=\"sched (new)\",binary=\"{binary}\",version=\"sched 1.2.3\"}} 1"));
    assert!(!first.contains("prism_arm{scheduler=\"eevdf\"") && !first.contains("cell=\"built\""), "{first}");
    let second = fs::read_to_string(own(&dir, &metrics[1])).unwrap();
    has(&second, info(2));
    has(&second, row("a_mean", "sched (new)", "traced", 7));
    assert!(!second.contains("prism_t_recorded"), "the first .prom alone carries the draws:\n{second}");

    // A guest whose PRISM never ran keeps no pass: Its arm is out of the
    // run and said to be, the ticket's cell is no match, and neither holds.
    fs::write(dir.join("state/keeps-nothing"), "").unwrap();
    let out = vm(&dir, &["run", &ticket, "--bench", &bench, "--only-scheduler", "new", "--no-trace", "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(1), "{log}{doc}");
    assert!(!log.contains("guest base: building"), "the images are built once:\n{log}");
    assert_eq!((kept(&dir, "qemu.argv").len(), kept(&dir, "words-stock__new__rep0").last().map(String::as_str)), (3, Some("--cells\x1fplain,traced,built\x1f--iterations\x1f1\x1f--no-trace")));
    assert!(log.contains("[ERROR]  sched (new): its guest kept no pass: ") && log.contains("[ERROR]  the bench t did not hold in every guest: Its reports say where\n"), "{log}");
    assert_eq!(strings(&doc, "verdict"), ["MISMATCH"], "{doc}");
    assert!(doc.contains("\"bench\":{\"name\":\"t\",\"held\":false,\"runs\":[{\"kernel\":\"stock\",\"report\":\"") && doc.ends_with("\"held\":false}\n"), "{doc}");
    let report = fs::read_to_string(own(&dir, &strings(&doc, "report").pop().expect("the bench's report"))).unwrap();
    assert!(report.contains("its guest kept no pass"), "{report}");
    assert_eq!(kept(&dir, "montauk.log").len(), 8, "a pass that is not there is asked nothing of");

    // The case's images are a debug build's binary several times over.
    let _ = fs::remove_dir_all(dir.join("cache/vm/images"));
}

/// The fields of the scheduler's maps the ticket names reach each guest with
/// its words, and the box sums up what a guest kept of them: Each field's
/// samples by sublimation, and why one was not read. The guest here is one
/// whose kernel let its PRISM read a field and not another.
#[test]
fn a_guest_s_samples_of_a_scheduler_s_maps_are_summed_up_by_the_box() {
    let dir = staged("maps");
    let (ticket, bench) = (dir.join("ticket.toml").display().to_string(), dir.join("t.toml").display().to_string());
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len();
    fs::write(dir.join("state/reads-maps"), "").unwrap();
    let out = vm(&dir, &["run", &ticket, "--bench", &bench, "--cells", "plain", "--no-trace", "--maps", "knobs.slice_ns,ring", "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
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
        assert!(prom.lines().any(|line| line == gauge(stat, value)), "{stat} is not {value} in:\n{prom}");
    }
    assert_eq!(prom.lines().filter(|l| l.starts_with("prism_t_map{")).count(), 8, "a field that was not read has no gauge:\n{prom}");
    assert!(kept(&dir, "montauk.log").is_empty(), "a run that records no draw asks the box's montauk nothing");

    let _ = fs::remove_dir_all(dir.join("cache/vm/images"));
}

#[test]
fn a_draw_the_box_recorded_and_one_a_guest_kept_read_one_record_alike() {
    let dir = staged("alike");
    let (ticket, bench) = (dir.join("ticket.toml").display().to_string(), dir.join("t.toml").display().to_string());
    // The box's own pass over the same file goes on beside the guests', under
    // the same two arms at the width the guests' kernel showed, which here is
    // this machine's.
    let host = rooted(&dir);
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len().to_string();
    let (out, the_box) = std::thread::scope(|both| {
        let the_box = both.spawn(|| boxed(&host, &["bench", "t.toml", "--schedulers", "eevdf", "--arm", "new=/w/bin/sched", "--cores", &online, "--json"]));
        (vm(&dir, &["run", &ticket, "--bench", &bench, "--json"]), the_box.join().expect("the box's pass"))
    });
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    let guests = fs::read_to_string(own(&dir, &strings(&doc, "report").pop().expect("the guests' report"))).unwrap();
    let guests_rows = fs::read_to_string(own(&dir, &strings(&doc, "metrics")[0])).unwrap();

    let (doc, log) = (text(&the_box.stdout), text(&the_box.stderr));
    assert_eq!(the_box.status.code(), Some(0), "{log}{doc}");
    assert!(log.contains("[INFO]   Schedulers: eevdf, sched (new)\n") && log.contains("[INFO]   Recorded draws: traced (/w/bin/montauk)\n"), "{log}");
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let boxes = fs::read_to_string(under(&strings(&doc, "report")[0])).unwrap();
    let boxes_rows = fs::read_to_string(under(&strings(&doc, "proms")[0])).unwrap();

    // The draw's table in each report, from its heading to the blank line
    // that ends it: The cell's reading and the one montauk took of the
    // capture, a column an arm.
    let table = |report: &str| {
        let from = report.find("RECORDED TRACED, ").unwrap_or_else(|| panic!("no draw's table in:\n{report}"));
        report[from..].split("\n\n").next().unwrap_or_default().to_string()
    };
    assert!(table(&boxes).ends_with("\nMEAN                                  2           2\nEXITS                                 2           2"), "{boxes}");
    assert_eq!(table(&boxes), table(&guests));

    // Every row of the draw in each .prom, a guest's apart from the box's by
    // the kernel and the machine its rows name and by how long each took.
    let rows = |prom: &str| {
        let own = |l: &str| l.replace("kernel=\"stock\",topology=\"1x4x1\",", "");
        let timeless = |l: String| if l.starts_with("prism_t_recorded_took_s{") { l.rsplit_once(' ').expect("a value").0.to_string() } else { l };
        prom.lines().filter(|l| l.starts_with("prism_t_recorded")).map(|l| timeless(own(l))).collect::<Vec<_>>()
    };
    assert_eq!(rows(&boxes_rows).len(), 8, "{boxes_rows}");
    assert_eq!(rows(&boxes_rows), rows(&guests_rows));
    for prom in [&boxes_rows, &guests_rows] {
        assert_eq!(prom.lines().filter(|l| l.starts_with("prism_t_took_s{")).count(), 4, "each cell's timed run under each arm:\n{prom}");
    }

    // Each read its capture by the same words to montauk, the folder aside.
    let asked = |log: Vec<String>| log.iter().filter_map(|line| line.split_once("/traced/draw").map(|(_, words)| words.to_string())).collect::<Vec<_>>();
    let by_the_box = fs::read_to_string(host.join("state/montauk.log")).unwrap().lines().map(String::from).collect();
    assert_eq!(asked(by_the_box), asked(kept(&dir, "montauk.log")));

    let _ = fs::remove_dir_all(dir.join("cache/vm/images"));
}

/// A run of the box's own says when it began, with how far that stood from
/// UTC, and names the machine it ran on as a guest's run names its guest's:
/// In its report's head, and its kernel on each .prom's _info, which no row
/// repeats.
#[test]
fn a_run_of_the_box_s_own_names_its_moment_its_machine_and_its_kernel() {
    let dir = fixture("box-machine");
    let host = rooted(&dir);
    // The one width a root of a namespace's own can run at takes no CPU away.
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len().to_string();
    let out = boxed(&host, &["bench", "t.toml", "--schedulers", "eevdf", "--cells", "plain", "--cores", &online, "--no-trace", "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let at = strings(&doc, "report").remove(0);
    let report = fs::read_to_string(under(&at)).unwrap();
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap().trim().to_string();
    let model = prism_host::cpu_model(&fs::read_to_string("/proc/cpuinfo").unwrap());
    let mut head = format!("PRISM T\nPRISM:       {}\nDATE:        {}\nMACHINE:     Linux {release}, ", env!("CARGO_PKG_VERSION"), dated(&report, &at));
    assert!(report.starts_with(&head), "{report}");
    head = report.lines().skip(4).take(2).collect::<Vec<_>>().join("\n");
    let want = match &model {
        Some(model) => format!("CPU:         {model}\nITERATIONS:  1"),
        None => "ITERATIONS:  1\nMAX CPUS:    ".to_string(),
    };
    assert!(head.starts_with(&want), "{report}");
    let prom = fs::read_to_string(under(&strings(&doc, "proms")[0])).unwrap();
    let info = format!("prism_t_info{{prism_version=\"{}\",kernel=\"{release}\",iteration=\"1\",iterations=\"1\"}} 1", env!("CARGO_PKG_VERSION"));
    assert!(prom.lines().any(|line| line == info), "no {info} in:\n{prom}");
    assert_eq!(prom.lines().filter(|line| line.contains("kernel=")).count(), 1, "{prom}");
}

/// Builds of a program that is no scheduler take turns under the one the box
/// runs, which nothing loads, stops or sets aside. What the cells run under
/// each is its arm's command, named in the plan and the report with the
/// build it read of it, and no build is asked its version: A program may
/// take the word for none and do its work.
#[test]
fn builds_of_any_program_take_turns_under_the_scheduler_the_box_runs() {
    let dir = fixture("box-builds");
    let host = rooted(&dir);
    fs::create_dir_all(host.join("sched_ext/root")).unwrap();
    fs::write(host.join("sched_ext/state"), "enabled\n").unwrap();
    fs::write(host.join("sched_ext/root/ops"), "own\n").unwrap();
    for (build, exit) in [("one", 3), ("two", 0)] {
        program(&host.join("bin").join(build), &format!("#!/bin/sh\necho \"${{0##*/}} $1, $2\" >> /w/state/ran\nexit {exit}\n"));
    }
    let words = ["bench", "workload", "--no-trace", "--iterations", "2", "--arm", "old=one open 'two words'", "--arm", "new=/w/bin/two open 'two words'"];
    let out = boxed(&host, &[&words[..], &["--plan"]].concat());
    let plan = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{plan}{}", text(&out.stderr));
    let commands = "CMD:         own (old): one open 'two words'\nCMD:         own (new): /w/bin/two open 'two words'\n";
    assert!(plan.contains("\nARMS:        own (old), own (new)\n") && plan.contains(commands) && !plan.contains("not run"), "{plan}");
    assert!(!host.join("state/ran").exists(), "a plan runs nothing");

    let out = boxed(&host, &[&words[..], &["--json"]].concat());
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    let turns = "one open, two words\ntwo open, two words\ntwo open, two words\none open, two words\n";
    assert_eq!(fs::read_to_string(host.join("state/ran")).unwrap(), turns, "the order turns by one an iteration");
    assert!(!log.contains("rows name no") && !log.contains("[ERROR]"), "{log}");
    assert_eq!((fs::read_to_string(host.join("sched_ext/state")).unwrap(), fs::read_to_string(host.join("sched_ext/root/ops")).unwrap()), ("enabled\n".into(), "own\n".into()));
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let digest = |build: &str| sha256::hex_of_file(&host.join("bin").join(build)).unwrap();
    let report = fs::read_to_string(under(&strings(&doc, "report").remove(0))).unwrap();
    let builds = format!("{commands}BUILD:       own (old): binary {}\nBUILD:       own (new): binary {}\n", &digest("one")[..12], &digest("two")[..12]);
    assert!(report.contains(&builds), "{report}");
    let prom = fs::read_to_string(under(&strings(&doc, "proms")[0])).unwrap();
    for (arm, exit) in [("old", 3), ("new", 0)] {
        assert!(prom.lines().any(|line| line.starts_with(&format!("prism_workload_exit_status{{scheduler=\"own ({arm})\",")) && line.ends_with(&format!(" {exit}"))), "{arm}:\n{prom}");
    }
}

/// A pass in rounds of an old tree's build against the folder's own names
/// the tree of each in every round: The old one's by the tree it stands in,
/// and the new one's by its build, which PRISM ran. A label the command line
/// gives one arm is on that arm's sample alone. The montauk that reads the
/// rounds is the machine's own.
#[test]
fn a_pass_of_an_old_build_against_a_new_one_names_the_tree_of_each() {
    let dir = fixture("box-trees");
    let host = rooted(&dir);
    fs::create_dir_all(host.join("sched_ext/root")).unwrap();
    fs::write(host.join("sched_ext/state"), "enabled\n").unwrap();
    fs::write(host.join("sched_ext/root/ops"), "own\n").unwrap();
    read_by_the_machines_montauk(&host);
    let project = host.join("project");
    fs::create_dir_all(&project).unwrap();
    let build = "mkdir -p out\n(echo '#!/bin/sh'; cat src) > out/new\nchmod 755 out/new\nmv out/new out/prog\n";
    for (file, text) in [(".gitignore", "out/\n"), ("src", "exit 3\n"), ("build.sh", build)] {
        fs::write(project.join(file), text).unwrap();
    }
    for words in [&["init", "-q"][..], &["add", "-A"], &["commit", "-q", "-m", "first"]] {
        git(&project, words);
    }
    let commit = git(&project, &["rev-parse", "HEAD"]);
    let pass = "set -e\ncd /w/project\n\
        /b/prism old make -- sh build.sh > /w/old.log 2>&1\n\
        echo 'exit 0' > src\n\
        /b/prism arm --builds out/prog sh build.sh > /w/new.log 2>&1\n\
        cp /tmp/project-old/out/prog /w/old.prog\n\
        /b/prism bench workload --no-trace --rounds 2 --info new:note=mended --info night=1 --arm old=/tmp/project-old/out/prog --arm new=out/prog --json > /w/doc.json 2> /w/bench.log\n";
    fs::write(host.join("pass.sh"), pass).unwrap();
    let out = boxed(&host, &["arm", "--no-lock", "sh", "/w/pass.sh"]);
    let read = |name: &str| fs::read_to_string(host.join(name)).unwrap_or_default();
    let logs = ["old.log", "new.log", "bench.log"].map(|log| format!("{log}:\n{}", read(log))).join("\n");
    assert_eq!(out.status.code(), Some(0), "{}{}\n{logs}", text(&out.stdout), text(&out.stderr));
    assert!(!logs.contains("rows name no"), "{logs}");

    let doc = read("doc.json");
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let proms: Vec<String> = strings(&doc, "proms").iter().map(|prom| fs::read_to_string(under(prom)).unwrap()).collect();
    let named = |prom: &str| prom.lines().filter(|line| line.starts_with("prism_arm{")).map(String::from).collect::<Vec<_>>();
    assert!(proms.len() == 2 && named(&proms[0]) == named(&proms[1]), "{proms:#?}");
    let prom = &proms[0];
    let sample = |arm: &str| prom.lines().find(|line| line.starts_with(&format!("prism_arm{{scheduler=\"own ({arm})\","))).unwrap_or_else(|| panic!("no sample of {arm}:\n{prom}"));
    let tree = |arm: &str| sample(arm).split_once(",tree=\"").and_then(|(_, rest)| rest.split_once('"')).map(|(tree, _)| tree.to_string()).unwrap_or_else(|| panic!("{arm} names no tree:\n{prom}"));
    let (old, new) = (tree("old"), tree("new"));
    assert!(read("old.log").contains(&format!("TREE: {old} (3 files)")), "{logs}");
    assert!(new.len() == 64 && new != old, "{prom}");
    let digest = |program: PathBuf| sha256::hex_of_file(&program).unwrap();
    let (old_program, new_program) = (digest(host.join("old.prog")), digest(project.join("out/prog")));
    assert_eq!(sample("old"), format!("prism_arm{{scheduler=\"own (old)\",binary=\"{old_program}\",tree=\"{old}\",commit=\"{commit}\",dirty=\"0\"}} 1"));
    assert_eq!(sample("new"), format!("prism_arm{{scheduler=\"own (new)\",binary=\"{new_program}\",tree=\"{new}\",commit=\"{commit}\",dirty=\"1\",note=\"mended\"}} 1"));
    assert!(prom.lines().any(|line| line.starts_with("prism_workload_info{") && line.contains(",night=\"1\",") && !line.contains("note=")), "{prom}");
    let report = fs::read_to_string(under(&strings(&doc, "report").remove(0))).unwrap();
    let line = format!("BUILD:       own (new): binary {}, of the tree {} at {}, with work not committed, note=mended\n", &new_program[..12], &new[..12], &commit[..12]);
    assert!(report.contains(&line), "{report}");
}

/// EEVDF takes its turn each round where a pass in rounds names it as an arm:
/// Its cells run with no scheduler up, which each run reads for itself, and
/// the rounds are read between it and the loaded arm.
#[test]
fn a_pass_in_rounds_turns_the_kernels_own_scheduler_among_its_arms() {
    let dir = fixture("box-own-arm");
    let host = rooted(&dir);
    read_by_the_machines_montauk(&host);
    let bench = BENCH.replacen(r"printf '4\n5\n9\n'", "read s < /sys/kernel/sched_ext/state; [ $s = enabled ]; echo $?", 1);
    fs::write(host.join("t.toml"), bench).unwrap();
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len().to_string();
    let out = boxed(&host, &["bench", "t.toml", "--cells", "plain", "--no-trace", "--rounds", "2", "--arm", "new=/w/bin/sched", "--arm", "eevdf", "--cores", &online, "--json"]);
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let proms = strings(&doc, "proms");
    assert_eq!(proms.len(), 2, "{doc}");
    for prom in &proms {
        let prom = fs::read_to_string(under(prom)).unwrap();
        for (arm, up) in [("sched (new)", 0), ("eevdf", 1)] {
            assert!(prom.lines().any(|line| line.starts_with(&format!("prism_t_a_mean{{scheduler=\"{arm}\",")) && line.ends_with(&format!(" {up}"))), "{arm}:\n{prom}");
        }
    }
    let rounds = doc.split_once("\"rounds\":\"").and_then(|(_, rest)| rest.split_once('"')).unwrap_or_else(|| panic!("no rounds in {doc}")).0;
    let read = fs::read_to_string(under(rounds).join("report.txt")).unwrap();
    for (round, order) in ["sched (new) then eevdf", "eevdf then sched (new)"].iter().enumerate() {
        assert!(read.contains(&format!("\n  round {}: {order}: ", round + 1)), "{read}");
    }
    let paired = read.split_once("\n  sched (new) against eevdf: ").unwrap_or_else(|| panic!("no pair of the two in:\n{read}")).1;
    let row = paired.lines().find(|line| line.contains(" prism_t_a_mean ")).unwrap_or_else(|| panic!("no reading paired in:\n{read}"));
    assert_eq!(row.split_whitespace().take(5).collect::<Vec<_>>(), ["2", "0", "0", "0", "0"], "{read}");
}

/// A plan says about how long its run lasts once a run of its cells is on
/// disk: Each run the median of what the last one's took, over its arms and
/// iterations. What no run on disk did is not known.
#[test]
fn a_plan_says_about_how_long_a_run_lasts_once_its_cells_have_run() {
    let dir = fixture("box-about");
    let host = rooted(&dir);
    read_by_the_machines_montauk(&host);
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len().to_string();
    let run = |cells: &str, form: &[&str]| {
        let words = ["bench", "t.toml", "--schedulers", "eevdf", "--arm", "new=/w/bin/sched", "--cells", cells, "--iterations", "3", "--no-trace", "--cores", &online];
        let out = boxed(&host, &[&words[..], form].concat());
        assert_eq!(out.status.code(), Some(0), "{}{}", text(&out.stderr), text(&out.stdout));
        text(&out.stdout)
    };
    assert!(!run("plain", &["--plan"]).contains("ABOUT"), "nothing has run");

    let doc = run("plain", &["--json"]);
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let rows: Vec<String> = strings(&doc, "proms").iter().flat_map(|prom| fs::read_to_string(under(prom)).unwrap().lines().map(String::from).collect::<Vec<_>>()).collect();
    let mut took: Vec<f64> = rows.iter().filter(|row| row.starts_with("prism_t_took_s{")).map(|row| row.rsplit(' ').next().unwrap().parse().unwrap()).collect();
    took.sort_by(f64::total_cmp);
    assert!(took.len() == 6 && took[0] > 0.0, "a row an arm in each iteration: {took:?}");

    let plan = run("plain", &["--plan"]);
    assert!(plan.contains("ONE RUN:     as long as its work takes, about ") && plan.contains(" as it last ran\n"), "{plan}");
    assert!(plan.contains("  TIMED         ABOUT      AT LEAST       AT MOST\n") && plan.contains("\nABOUT:       each run as long as its cell last took"), "{plan}");
    let plan = run("plain", &["--plan", "--json"]);
    let about: f64 = plan.rsplit("\"about_s\":").next().and_then(|rest| rest.split(',').next()).and_then(|about| about.parse().ok()).unwrap_or_else(|| panic!("{plan}"));
    assert!((about - 6.0 * (took[2] + took[3]) / 2.0).abs() < 1e-6, "{about} of {took:?}");

    // The traced cell has not run, so how long the two take is not known.
    let plan = run("plain,traced", &["--plan"]);
    assert!(plan.contains(" as it last ran\n") && !plan.contains("ABOUT"), "{plan}");
}

#[test]
fn a_run_names_the_version_each_scheduler_answers_and_goes_on_where_one_gives_none() {
    let dir = fixture("box-versions");
    let host = rooted(&dir);
    let online = prism_host::parse_list(&fs::read_to_string("/sys/devices/system/cpu/online").unwrap()).len().to_string();
    let arms = ["--arm", "a=/w/bin/sched", "--arm", "b=/w/bin/mute", "--arm", "c=/w/bin/deaf"];
    let out = boxed(&host, &[&["bench", "t.toml"][..], &arms, &["--cells", "plain", "--cores", &online, "--no-trace", "--json"]].concat());
    let (doc, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}{doc}");
    // What it wrote of itself is among what it added.
    let (ahead, disk) = log.split_once("ON DISK: ").unwrap_or_else(|| panic!("{log}"));
    assert!(ahead.contains(".prom") && disk.lines().next().is_some_and(|line| line.starts_with('+') && line.contains("KiB in ~/.cache/prism")), "{log}");
    // Each was asked once, ahead of the run, and the two that gave no
    // version are each said once: The one that loaded when asked was
    // stopped at its bound, and left the box as it found it.
    let said: Vec<&str> = log.lines().filter_map(|line| line.split_once("its rows name no version: ").map(|(_, why)| why)).collect();
    assert_eq!(said, ["it printed nothing", "it gave no answer within 2 s and was stopped"], "{log}");
    for (program, times) in [("sched", 0), ("mute", 1), ("deaf", 1)] {
        assert_eq!(log.matches(&format!("[WARN]   /w/bin/{program}: its rows name no version: ")).count(), times, "{program}: {log}");
    }
    let first_arm = log.find("sched (a): ").unwrap_or_else(|| panic!("no arm ran: {log}"));
    assert!(log.find("it gave no answer within").is_some_and(|asked| asked < first_arm), "{log}");
    assert_eq!(fs::read_to_string(host.join("sched_ext/state")).unwrap(), "disabled\n");
    let under = |path: &str| host.join("home").join(path.strip_prefix("/root/").unwrap_or_else(|| panic!("{path} is not under root's home")));
    let digest = |program: &str| sha256::hex_of_file(&host.join("bin").join(program)).unwrap();
    // The report's BUILD lines: The version where one was answered.
    let report = fs::read_to_string(under(&strings(&doc, "report").remove(0))).unwrap();
    let builds: Vec<&str> = report.lines().filter(|line| line.starts_with("BUILD:")).collect();
    let want = [
        format!("BUILD:       sched (a): sched 1.2.3, binary {}", &digest("sched")[..12]),
        format!("BUILD:       mute (b): binary {}", &digest("mute")[..12]),
        format!("BUILD:       deaf (c): binary {}", &digest("deaf")[..12]),
    ];
    assert_eq!(builds, want, "{report}");
    // The .prom's build rows, and a reading of every arm: The run went on.
    let prom = fs::read_to_string(under(&strings(&doc, "proms")[0])).unwrap();
    let rows: Vec<&str> = prom.lines().filter(|line| line.starts_with("prism_arm{")).collect();
    let want = [
        format!("prism_arm{{scheduler=\"sched (a)\",binary=\"{}\",version=\"sched 1.2.3\"}} 1", digest("sched")),
        format!("prism_arm{{scheduler=\"mute (b)\",binary=\"{}\"}} 1", digest("mute")),
        format!("prism_arm{{scheduler=\"deaf (c)\",binary=\"{}\"}} 1", digest("deaf")),
    ];
    assert_eq!(rows, want, "{prom}");
    for arm in ["sched (a)", "mute (b)", "deaf (c)"] {
        assert!(prom.lines().any(|line| line.starts_with(&format!("prism_t_a_mean{{scheduler=\"{arm}\","))), "no reading of {arm}:\n{prom}");
    }
    // What --json gives of each arm's build.
    assert_eq!(doc.matches("\"version\":\"sched 1.2.3\"").count(), 1, "{doc}");
    assert_eq!(doc.matches("\"version\":null").count(), 2, "{doc}");
}
