//! What the tests of a boot share: Each case runs its test binary again as a
//! helper, the process that boots, with the case's stand-ins ahead of the
//! box's own tools, and reads what the helper printed and what the stand-ins
//! kept.
// Each test's own crate takes what it needs of these.
#![allow(dead_code, unused_imports)]

pub mod booted;
#[path = "../../../../core/tests/common/mod.rs"]
mod shared;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use prism_vm::boot::Places;
use prism_vm::rig::Rig;
use prism_vm::{Ticket, read_ticket, ticket_of};
pub use shared::{as_a_user, fixture, git, git_in, gone, on_its_own, program, role, runs, signal, sweep, wait_for};

/// This test binary run again as the process that boots: The stand-ins
/// ahead of the box's own tools, its journal in the case's directory.
pub fn as_helper(role: &str, dir: &Path) -> Command {
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = shared::as_helper(role);
    cmd.env("PRISM_TEST_DIR", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("PATH", path)
        .env_remove("PRISM_TEST_CMD")
        .env_remove("PRISM_TEST_PUSH");
    cmd
}

/// montauk as every cell's image gives it to the first process: What it
/// prints once its trace has attached, its command line a word a line, and
/// the words it takes where its capture has a port to leave by.
pub const MONTAUK_CONF: &str = "attached=eBPF trace attached\nword=/bin/montauk\nword=--headless\nword=--trace\nword={pattern}\nword=--sched-detail\n\
                                word=--trace-ring-bytes\nword=64M\nword=--log\nword={log}\nword=--log-interval-ms\nword=1000\nstreamed=--stream-out\nstreamed={capture}\n";

/// The ticket at `path`, read and then held to a ticket's rules: The two
/// calls PRISM makes of it.
pub fn load_ticket(path: &Path, home: &Path) -> Result<Ticket, String> {
    ticket_of(&read_ticket(path)?, path, home)
}

/// What a helper printed, its run one that ended on its own.
pub fn printed(mut helper: Command) -> String {
    let out = helper.output().expect("the helper runs");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "the helper {:?}:\n{text}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    text
}

/// The one line a helper printed that opens with `key`, past it.
pub fn said<'a>(text: &'a str, key: &str) -> &'a str {
    let mut found = text.lines().filter_map(|line| line.strip_prefix(key));
    let line = found.next().unwrap_or_else(|| panic!("no {key} line in:\n{text}"));
    assert!(found.next().is_none(), "two {key} lines in:\n{text}");
    line.trim()
}

pub fn kept(dir: &Path, name: &str) -> Vec<String> {
    fs::read_to_string(dir.join("state").join(name)).unwrap_or_default().lines().map(String::from).collect()
}

/// The stand-in QEMU's pid, once it has written it.
pub fn qemu_pid(dir: &Path) -> u32 {
    let file = dir.join("state/qemu.pid");
    let mut pid = None;
    wait_for(Duration::from_secs(20), Duration::from_millis(20), || {
        pid = fs::read_to_string(&file).ok().and_then(|text| text.trim().parse().ok());
        pid.is_some()
    });
    pid.expect("the stand-in QEMU started")
}

pub fn places(dir: &Path) -> Places {
    Places { cache: dir.join("cache"), tmp: dir.join("tmp") }
}

/// A case's rig: Everything it keeps and makes under the case's directory.
pub fn rig(dir: &Path) -> Rig {
    Rig { cache: dir.join("rig/cache"), build: dir.join("rig/build"), logs: dir.join("rig/logs"), programs: Vec::new() }
}

/// Write the stand-in `tool` into the case's bin, its @STATE@ the folder
/// the stand-ins keep what they were asked in.
pub fn stand_in(dir: &Path, tool: &str, body: &str) {
    let state = dir.join("state");
    fs::create_dir_all(&state).unwrap();
    program(&dir.join("bin").join(tool), &body.replace("@STATE@", state.to_str().unwrap()));
}

/// What stands in for stat where PRISM asks what room a folder's file system
/// has and what it is: The first line of the case's `rooms` the folder is
/// under, its GiB and its kind, and more room than anything asks on a disk
/// where the case names none. Every other question goes to the box's own.
pub const STAT: &str = r#"#!/usr/bin/python3 -I
import os, sys
argv = sys.argv[1:]
if argv[:1] != ["-f"]:
    os.execv("/usr/bin/stat", ["stat"] + argv)
try:
    with open("@STATE@/rooms") as f:
        rooms = [line.split() for line in f]
except OSError:
    rooms = []
gib, kind = next(((gib, kind) for under, gib, kind in rooms if argv[-1].startswith(under)), ("1024", "ext2/ext3"))
print(kind if argv[2] == "%T" else f"{int(float(gib) * (1 << 30)) // 4096} 4096")
"#;

/// The rig's two folders on file systems of their own, each with the GiB
/// and of the kind its words name.
pub fn rooms(dir: &Path, build: &str, cache: &str) {
    let rig = rig(dir);
    stand_in(dir, "stat", STAT);
    for folder in [&rig.build, &rig.cache] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(dir.join("state/rooms"), format!("{} {build}\n{} {cache}\n", rig.build.display(), rig.cache.display())).unwrap();
}

/// Every line of the helper's that opens with `key`, past it.
pub fn all_said<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    text.lines().filter_map(|line| line.strip_prefix(key)).map(str::trim).collect()
}

/// One entry as an archive's reader finds it.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub mode: u32,
    pub nlink: u32,
    pub rdev: (u32, u32),
    pub body: Vec<u8>,
}

/// Every entry of the archive at the head of `data` and how many bytes it
/// takes, read as the kernel reads one: A header of fourteen fields, the
/// name and the body each padded to four bytes, to the trailer.
pub fn archive(data: &[u8]) -> (Vec<Entry>, usize) {
    let (mut at, mut entries) = (0, Vec::new());
    loop {
        assert_eq!(at % 4, 0, "each header starts on a fourth byte");
        assert_eq!(&data[at..at + 6], b"070701", "the new ASCII form, at {at}");
        let fields: Vec<u32> = (0..13).map(|i| u32::from_str_radix(std::str::from_utf8(&data[at + 6 + 8 * i..at + 14 + 8 * i]).unwrap(), 16).unwrap()).collect();
        let (ino, mode, nlink, size, named) = (fields[0], fields[1], fields[4], fields[6] as usize, fields[11] as usize);
        assert_eq!([fields[2], fields[3], fields[5], fields[7], fields[8], fields[12]], [0; 6], "root's, with no time, device or check of its own");
        assert_eq!(ino as usize, entries.len() + 1, "numbered in order");
        let name = std::str::from_utf8(&data[at + 110..at + 110 + named - 1]).unwrap().to_string();
        assert_eq!(data[at + 110 + named - 1], 0, "{name}: its name ends on a zero");
        let body_at = (at + 110 + named).next_multiple_of(4);
        at = (body_at + size).next_multiple_of(4);
        if name == "TRAILER!!!" {
            assert_eq!((mode, size), (0, 0));
            return (entries, at);
        }
        entries.push(Entry { name, mode, nlink, rdev: (fields[9], fields[10]), body: data[body_at..body_at + size].to_vec() });
    }
}

/// What stands in for QEMU: It keeps its words, greets on the monitor it
/// was handed, answers what PRISM asks there, and once it is set running
/// plays the end that plays= names in its kernel's words, or the case's
/// state where the words name none: The end it names for the cell the
/// words carry, else for every boot, else the guest the case wrote as
/// guest.py.
pub const QEMU: &str = r#"#!/usr/bin/python3 -I
import json, os, signal, socket, sys, threading, time
state = "@STATE@"
argv = sys.argv[1:]
def kept(name, text):
    with open(os.path.join(state, name), "a") as f:
        f.write(text + "\n")
kept("qemu.argv", "\x1f".join(argv))
with open(os.path.join(state, "qemu.pid"), "w") as f:
    f.write(str(os.getpid()))
append = argv[argv.index("-append") + 1].split()
cell = next((word.split("=", 1)[1] for word in append if word.startswith("vmm.cell=")), "")
plays = next((word.split("=", 1)[1] for word in append if word.startswith("plays=")), None)
for named in ("plays-" + cell, "plays"):
    if plays is None:
        try:
            with open(os.path.join(state, named)) as f:
                plays = f.read().strip()
        except OSError:
            pass
plays = plays or "guest"
if plays == "dies":
    sys.stderr.write("qemu-system-x86_64: the stand-in cannot open its kernel\n")
    sys.exit(1)
fd = next(int(word.rsplit("=", 1)[1]) for word in argv if word.startswith("socket,id=monitor,fd="))
if plays == "lingers":
    # As QEMU ends on an option it refuses: Its monitor closed, its exit a moment after.
    sys.stderr.write("qemu-system-x86_64: the stand-in refuses an option\n")
    sys.stderr.flush()
    os.close(fd)
    time.sleep(0.5)
    os._exit(1)
def stopped(*_):
    kept("qemu.stopped", plays)
    os._exit(0)
signal.signal(signal.SIGTERM, stopped)
monitor = socket.socket(fileno=fd)
def send(document):
    monitor.sendall((json.dumps(document) + "\r\n").encode())
def files(prefix):
    return [word.split("path=", 1)[1] for word in argv if word.startswith("file,id=" + prefix)]
def write(path, text):
    with open(path, "a") as f:
        f.write(text)
console, ports = files("console")[0], files("port") + files("channel")
disks = [word.split("file=", 1)[1].split(",", 1)[0] for word in argv if word.startswith("id=disk")]
kept("disks.seen", " ".join(str(os.path.isfile(disk)) for disk in disks))
cpus = int(argv[argv.index("-smp") + 1].split(",")[0])
tids, born = [0] * cpus, threading.Barrier(cpus + 1)
def vcpu(index):
    tids[index] = threading.get_native_id()
    born.wait()
    threading.Event().wait()
for index in range(cpus):
    threading.Thread(target=vcpu, args=(index,), daemon=True).start()
born.wait()
stamp = {"seconds": 0, "microseconds": 0}
send({"QMP": {"version": {"qemu": {"major": 11, "minor": 1, "micro": 4}, "package": ""}, "capabilities": ["oob"]}})
for line in monitor.makefile("r"):
    command = json.loads(line)["execute"]
    kept("qmp.log", command)
    if plays == "refuses" or command not in ("qmp_capabilities", "query-cpus-fast", "cont"):
        send({"error": {"class": "CommandNotFound", "desc": "The command %s has not been found" % command}})
    elif command == "query-cpus-fast":
        send({"return": [{"cpu-index": index, "thread-id": tids[index], "target": "x86_64"} for index in range(cpus)]})
    elif command == "cont":
        # Where each vCPU may run as the guest is set running.
        kept("vcpus", " ".join(",".join(str(cpu) for cpu in sorted(os.sched_getaffinity(tid))) for tid in tids))
        send({"event": "RESUME", "timestamp": stamp})
        send({"return": {}})
        break
    else:
        send({"return": {}})
def shutdown(reason):
    send({"event": "SHUTDOWN", "data": {"guest": True, "reason": reason}, "timestamp": stamp})
def spoken():
    write(console, "the stand-in's kernel boots\n")
    for port in ports:
        write(port, "said on " + os.path.basename(port) + "\n")
if plays == "poweroff":
    spoken()
    shutdown("guest-shutdown")
elif plays == "reset":
    spoken()
    shutdown("guest-reset")
elif plays == "bare":
    spoken()
elif plays == "exit3":
    spoken()
    sys.exit(3)
elif plays == "killed":
    os.kill(os.getpid(), signal.SIGKILL)
elif plays == "freezes":
    spoken()
    while True:
        signal.pause()
elif plays == "busy":
    # A console that started and said no more, beside a port that goes on.
    write(console, "the stand-in's kernel boots\n")
    for _ in range(8):
        time.sleep(0.3)
        write(ports[0], "a record\n")
    shutdown("guest-shutdown")
elif plays == "streams":
    # A console that started and said no more, beside a stream that goes on
    # for a while and then stops for good.
    write(console, "the stand-in's kernel boots\n")
    for _ in range(8):
        time.sleep(0.3)
        write(files("stream")[0], "a capture's bytes\n")
    while True:
        signal.pause()
elif plays == "wordless":
    # A port written to, and a console that never starts.
    write(ports[0], "a record\n")
    while True:
        signal.pause()
elif plays == "guest":
    with open(os.path.join(state, "guest.py")) as f:
        exec(f.read())
"#;

pub const QEMU_IMG: &str = r#"#!/usr/bin/python3 -I
import os, sys
state = "@STATE@"
argv = sys.argv[1:]
with open(os.path.join(state, "qemu-img.log"), "a") as f:
    f.write(" ".join(argv) + "\n")
if argv[0] == "create":
    made = argv[-1] if argv[-1].endswith(".qcow2") else argv[-2]
    with open(made, "w") as f:
        f.write("a stand-in's disk\n")
"#;

/// mkfs: It keeps its words, and what a rooted guest's disk held is gone.
pub const MKFS: &str = r#"#!/usr/bin/python3 -I
import os, shutil, sys
state = "@STATE@"
with open(os.path.join(state, "mkfs.log"), "a") as f:
    f.write(" ".join([os.path.basename(sys.argv[0])] + sys.argv[1:]) + "\n")
shutil.rmtree(os.path.join(state, "disks", str(os.stat(sys.argv[-1]).st_ino)), ignore_errors=True)
sys.exit(1 if os.path.exists(os.path.join(state, "mkfs-fails")) else 0)
"#;

/// git: A clone is veristat's tree as far as a build reads it, and a
/// repository's head is what the case's state names for it.
pub const GIT: &str = r#"#!/usr/bin/python3 -I
import os, sys
state = "@STATE@"
argv = sys.argv[1:]
with open(os.path.join(state, "git.log"), "a") as f:
    f.write(" ".join(argv) + ("" if os.environ.get("GIT_TERMINAL_PROMPT") == "0" else " PROMPTS") + "\n")
where, words = argv[1], argv[2:]
def named(name, otherwise):
    try:
        with open(os.path.join(state, name)) as f:
            return f.read().strip()
    except OSError:
        return otherwise
if words[0] == "clone":
    dest = words[-1]
    for folder in (".git", "libbpf/src", "src"):
        os.makedirs(os.path.join(dest, folder))
    with open(os.path.join(dest, "libbpf", "src", "Makefile"), "w") as f:
        f.write("all:\n")
    sys.exit(0)
if words[0] == "rev-parse":
    print(named("libbpf-head", "f" * 40) if os.path.basename(where) == "libbpf" else named("veristat-head", "ca3717b165522860a01e01ea67dd0e99c56e0faf"))
    sys.exit(0)
sys.exit(1)
"#;

/// make: veristat's build leaves a small program of the box's own compiler.
pub const MAKE: &str = r#"#!/usr/bin/python3 -I
import os, subprocess, sys
state = "@STATE@"
argv = sys.argv[1:]
with open(os.path.join(state, "make.log"), "a") as f:
    f.write(" ".join(argv) + "\n")
src = argv[argv.index("-C") + 1]
if os.path.exists(os.path.join(state, "make-fails")):
    sys.stderr.write("make: *** [Makefile:1: veristat] Error 1\n")
    sys.exit(2)
if os.path.exists(os.path.join(state, "make-leaves-nothing")):
    sys.exit(0)
tiny = os.path.join(src, "veristat.c")
with open(tiny, "w") as f:
    f.write("int main(void) { return 42; }\n")
sys.exit(subprocess.run(["gcc", "-g", "-o", os.path.join(src, "veristat"), tiny]).returncode)
"#;

/// A small program of the box's own compiler at `to`.
pub fn compile(to: &Path, source: &str) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    let src = to.with_extension("c");
    fs::write(&src, source).unwrap();
    let built = Command::new("gcc").arg("-g").arg("-o").arg(to).arg(&src).status().expect("gcc runs");
    assert!(built.success(), "gcc {}", src.display());
    fs::remove_file(src).unwrap();
}

/// What a guest's image is built from beside PRISM's own sources, in the
/// case's directory: git and make stood in for, and a montauk of the case's
/// own.
pub fn image_needs(dir: &Path) {
    stand_in(dir, "git", GIT);
    stand_in(dir, "make", MAKE);
    compile(&dir.join("bin/montauk"), "int main(void) { return 7; }\n");
}
