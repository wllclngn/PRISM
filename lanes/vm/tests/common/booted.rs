//! What an image's guest is booted with in a test: QEMU, ssh, qemu-img and
//! curl as small programs of the case's own, and stat where PRISM asks a
//! folder's room.

use std::fs;
use std::path::PathBuf;

use super::{fixture, stand_in};

/// What stands in for QEMU: It keeps its words, reads cloud-init's seed
/// where it is given one, says the guest is up on the descriptor it was
/// handed and runs until the stand-in ssh powers it off or PRISM stops it.
pub const QEMU: &str = r#"#!/usr/bin/python3 -I
import os, signal, sys, time, urllib.error, urllib.request
state = "@STATE@"
argv = sys.argv[1:]
with open(os.path.join(state, "qemu.argv"), "a") as f:
    f.write("\x1f".join(argv) + "\n")
if os.path.exists(os.path.join(state, "qemu-dies")):
    sys.stderr.write("qemu-system-x86_64: the stand-in cannot open its disk\n")
    sys.exit(1)
fd = next(int(word.rsplit("=", 1)[1]) for word in argv if word.startswith("socket,id=ready,fd="))
if os.path.exists(os.path.join(state, "qemu-lingers")):
    # As QEMU ends on an option it refuses: Its port closed, its exit a moment after.
    sys.stderr.write("qemu-system-x86_64: the stand-in refuses an option\n")
    sys.stderr.flush()
    os.close(fd)
    time.sleep(0.5)
    os._exit(1)
seed = next((word.split(";s=", 1)[1] for word in argv if word.startswith("type=1,serial=ds=nocloud;")), None)
if seed:
    # What QEMU's own network makes of the host's address, from inside.
    seed = seed.replace("10.0.2.2", "127.0.0.1")
    direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    for name in ("meta-data", "user-data", "vendor-data", "network-config"):
        try:
            status, body = 200, direct.open(seed + name, timeout=5).read()
        except urllib.error.HTTPError as e:
            status, body = e.code, b""
        with open(os.path.join(state, "seed." + name), "wb") as f:
            f.write(b"%d\n" % status + body)
for word in argv:
    if word.startswith("file,id=console,path="):
        with open(word.split("path=", 1)[1], "w") as f:
            f.write("the stand-in's console\n")
signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
signal.signal(signal.SIGUSR1, lambda *_: os._exit(0))
with open(os.path.join(state, "qemu.pid"), "w") as f:
    f.write(str(os.getpid()))
if not os.path.exists(os.path.join(state, "never-up")):
    os.write(fd, b"up\n")
while True:
    signal.pause()
"#;

/// What stands in for ssh: It keeps the command it was handed and answers
/// as the guest would, out of the files of the test's own.
pub const SSH: &str = r#"#!/usr/bin/python3 -I
import os, signal, subprocess, sys, time
state = "@STATE@"
command = sys.argv[-1]
def said(name, default=""):
    try:
        with open(os.path.join(state, name)) as f:
            return f.read().strip()
    except OSError:
        return default
with open(os.path.join(state, "ssh.log"), "a") as f:
    f.write(command.replace("\n", "\\n") + "\n")
inside = os.path.join(state, "guest")
if said("fail-step") and said("fail-step") in command:
    print("the step's own complaint", file=sys.stderr)
    sys.exit(7)
if command.startswith("python3 -c 'import socket"):
    print(said("probe", "errno 1"))
elif command == "sudo systemctl poweroff":
    os.kill(int(said("qemu.pid")), signal.SIGUSR1)
elif command == "uname -r":
    print("9.9.9-stub")
elif command == "pacman -Q":
    print(said("packages", "git 2.52.0-1\nlinux 9.9.9.stub-1"))
elif command.startswith("sudo journalctl "):
    text = said("journal", "Dec 22 01:00:00.000001 ran seatd[311]: Could not bind socket: Read-only file system")
    if text:
        print(text, flush=True)
    sys.exit(int(said("journal-exit", "0")))
elif command.startswith("sudo test -e "):
    sys.exit(0 if os.path.exists(inside + command[len("sudo test -e "):]) else 1)
elif command.startswith("sudo tar -C "):
    words = command.split()
    code = subprocess.call(["tar", "-C", inside + words[3], "-cf", "-", words[6]])
    sys.exit(int(said("pack-exit", str(code))))
elif command.startswith("sudo env XDG_RUNTIME_DIR="):
    # montauk's own session: It attaches, runs until it is told to stop and
    # writes its capture then, or ends as the case has it.
    plays = said("montauk", "attaches")
    if plays == "refuses":
        print("[ERROR]  the stand-in cannot trace here", file=sys.stderr)
        sys.exit(1)
    os.makedirs(inside + "/var/tmp/prism-montauk", exist_ok=True)
    def written(*_):
        with open(inside + "/var/tmp/prism-montauk/events.bin", "a") as f:
            f.write("a capture\n")
        os._exit({"ends": 1, "cut": 2}.get(plays, 0))
    signal.signal(signal.SIGUSR2, written)
    print("the stand-in traces", flush=True)
    with open(os.path.join(state, "montauk.pid.part"), "w") as f:
        f.write(str(os.getpid()))
    os.rename(os.path.join(state, "montauk.pid.part"), os.path.join(state, "montauk.pid"))
    # The line montauk prints as its trace attaches, in two writes, as a
    # line may reach the file it is kept in.
    sys.stderr.write("[01:00:00] [INFO]   eBPF trace ")
    sys.stderr.flush()
    time.sleep(0.05)
    print("attached (pattern: make)", file=sys.stderr, flush=True)
    while True:
        signal.pause()
elif command.startswith("sudo kill -INT $(cat "):
    os.kill(int(said("montauk.pid")), signal.SIGUSR2)
elif command.startswith("sudo mkdir -p "):
    taken = len([name for name in os.listdir(state) if name.startswith("pushed.")])
    with open(os.path.join(state, "pushed.%d.tar" % taken), "wb") as f:
        f.write(sys.stdin.buffer.read())
elif command.startswith(("cd ", "env ", "sudo env ")):
    if said("montauk") == "ends":
        os.kill(int(said("montauk.pid")), signal.SIGUSR2)
    print("line one from the guest", flush=True)
    print("line two, on its stderr", file=sys.stderr, flush=True)
    time.sleep(float(said("sleep", "0")))
    sys.exit(int(said("exit", "0")))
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

/// What stands in for curl: The mirror is two files of the test's own.
pub const CURL: &str = r#"#!/usr/bin/python3 -I
import hashlib, os, sys
state = "@STATE@"
argv = sys.argv[1:]
url, out = argv[-1], argv[argv.index("-o") + 1]
with open(os.path.join(state, "curl.log"), "a") as f:
    f.write(url + "\n")
with open(os.path.join(state, "image"), "rb") as f:
    image = f.read()
sums = os.path.join(state, "sums")
if url.endswith(".SHA256"):
    if os.path.exists(sums):
        with open(sums) as f:
            text = f.read()
    else:
        text = hashlib.sha256(image).hexdigest() + "  Arch-Linux-x86_64-cloudimg.qcow2\n"
    with open(out, "w") as f:
        f.write(text)
else:
    with open(out, "wb") as f:
        f.write(image)
"#;

/// What stands in for stat where PRISM asks how much room a folder has: The
/// GiB the case's state names, or more than any guest asks. Every other
/// question goes to the box's own stat.
pub const STAT: &str = r#"#!/usr/bin/python3 -I
import os, sys
state = "@STATE@"
argv = sys.argv[1:]
if argv[:1] != ["-f"]:
    os.execv("/usr/bin/stat", ["stat"] + argv)
try:
    with open(os.path.join(state, "free-gib")) as f:
        gib = float(f.read())
except OSError:
    gib = 1024.0
print(int(gib * (1 << 30)) // 4096, 4096)
"#;

pub const IMAGE: &[u8] = b"the published image, as the stand-in mirror sends it\n";

/// A directory for one case: The stand-ins, the files they keep and read,
/// PRISM's two places and the guest's file.
pub fn staged(name: &str, guest: &str) -> PathBuf {
    let dir = fixture(&format!("vm-{name}"));
    for (tool, body) in [("qemu-system-x86_64", QEMU), ("ssh", SSH), ("qemu-img", QEMU_IMG), ("curl", CURL), ("stat", STAT)] {
        stand_in(&dir, tool, body);
    }
    fs::create_dir_all(dir.join("state/guest")).unwrap();
    fs::write(dir.join("state/image"), IMAGE).unwrap();
    fs::write(dir.join("guest.toml"), guest).unwrap();
    dir
}
