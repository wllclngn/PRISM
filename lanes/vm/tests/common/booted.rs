//! What an image's guest is booted with in a test: QEMU, ssh and curl as
//! small programs of the case's own, beside the qemu-img and the stat every
//! case of the lane stands in.

use std::fs;
use std::path::PathBuf;

use super::{MKFS, QEMU_IMG, STAT, fixture, program, stand_in};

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
if "-R" in sys.argv:
    with open(os.path.join(state, "reach.log"), "a") as f:
        f.write(sys.argv[sys.argv.index("-R") + 1] + " " + command.split(" ", 1)[0] + "\n")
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
elif command.startswith("sudo env ") and "exec /var/tmp/prism-montauk/montauk " in command:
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

pub const IMAGE: &[u8] = b"the published image, as the stand-in mirror sends it\n";

/// A directory for one case: The stand-ins, the files they keep and read,
/// PRISM's two places and the guest's file.
pub fn staged(name: &str, guest: &str) -> PathBuf {
    let dir = fixture(&format!("vm-{name}"));
    for (tool, body) in [("qemu-system-x86_64", QEMU), ("ssh", SSH), ("qemu-img", QEMU_IMG), ("mkfs.ext4", MKFS), ("curl", CURL), ("stat", STAT)] {
        stand_in(&dir, tool, body);
    }
    fs::create_dir_all(dir.join("state/guest")).unwrap();
    fs::write(dir.join("state/image"), IMAGE).unwrap();
    fs::write(dir.join("guest.toml"), guest).unwrap();
    dir
}

/// What a run's boot of a rooted guest starts: A root of the guest's own,
/// made afresh, which QEMU's process holds in a mount namespace nothing else
/// sees, and a network of its own that reaches nothing. Of the box it has
/// /usr to read, /proc and /dev/null, so whatever a command removes there is
/// the case's. The disk PRISM keeps things on is a folder that stands for as
/// long as the disk's file does.
const ROOT: &str = r#"#!/bin/sh -e
S=$1; R=$1/root; shift
rm -rf "$R"
for dir in usr proc dev etc root tmp opt own disk var/tmp var/lib; do mkdir -p "$R/$dir"; done
for link in bin:usr/bin sbin:usr/bin lib:usr/lib lib64:usr/lib; do ln -s "${link#*:}" "$R/${link%:*}"; done
printf 'root:x:0:0::/root:/bin/sh\narch:x:0:0::/home/arch:/bin/sh\n' > "$R/etc/passwd"
printf 'root:x:0:\narch:x:0:\n' > "$R/etc/group"
printf '#!/bin/sh\nexec "$@"\n' > "$R/own/sudo"
cat > "$R/own/mount" <<'MOUNT'
#!/bin/sh
case "$*" in *LABEL=*)
  [ ! -e /own/refuses ] || { echo "mount: wrong fs type, bad option, bad superblock" >&2; exit 32; }
  for at; do :; done
  exec /usr/bin/mount --bind /disk "$at" ;;
esac
exec /usr/bin/mount "$@"
MOUNT
chmod 755 "$R/own/sudo" "$R/own/mount"
[ ! -e "$S/disk-refuses" ] || : > "$R/own/refuses"
: > "$R/dev/null"
mount --rbind /usr "$R/usr"
mount -o remount,bind,ro "$R/usr"
mount --rbind /proc "$R/proc"
mount --bind /dev/null "$R/dev/null"
ip link set lo up
rm -f "$S/disk"
for word; do
  case "$word" in file=*.ext4,*)
    file=${word#file=}; file=${file%%,*}; held=$S/disks/$(/usr/bin/stat -c %i "$file")
    mkdir -p "$held"; mount --bind "$held" "$R/disk"; printf '%s' "$file" > "$S/disk" ;;
  esac
done
exec "$S/qemu" "$@"
"#;

const ROOTED_QEMU: &str = r#"#!/bin/sh
case "$*" in */run.qcow2,*) : > '@STATE@/rooted'; exec unshare -Urmn '@STATE@/boot' '@STATE@' "$@" ;; esac
rm -f '@STATE@/rooted'
exec '@STATE@/qemu' "$@"
"#;

/// ssh -R to a rooted guest, as ssh has it: The port is opened in the
/// guest's network ahead of the command, which does not start where it is
/// taken there, and each connection to it is the box's port's to answer.
const ROOTED_REACH: &str = r#"#!/usr/bin/python3 -I
import socket, subprocess, sys, threading
inside, reach, command = sys.argv[1:3], sys.argv[3].split(":"), sys.argv[4:]
OPENS = """import socket, sys
port = socket.socket()
port.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
port.bind((sys.argv[1], int(sys.argv[2])))
port.listen()
socket.send_fds(socket.socket(fileno=int(sys.argv[3])), [b"x"], [port.fileno()])"""
ours, theirs = socket.socketpair()
enters = ["nsenter", "-U", "-n", "--preserve-credentials", *inside]
opened = subprocess.run([*enters, "python3", "-I", "-c", OPENS, *reach[:2], str(theirs.fileno())], pass_fds=[theirs.fileno()], capture_output=True)
if opened.returncode:
    sys.exit("Error: remote port forwarding failed for listen port " + reach[1])
guests = socket.socket(fileno=socket.recv_fds(ours, 1, 1)[1][0])
def passed(one, other):
    while data := one.recv(65536):
        other.sendall(data)
    other.shutdown(socket.SHUT_WR)
def answers():
    while True:
        there = guests.accept()[0]
        try:
            here = socket.create_connection((reach[2], int(reach[3])))
        except OSError:
            there.close()
            continue
        for pair in ((there, here), (here, there)):
            threading.Thread(target=passed, args=pair, daemon=True).start()
threading.Thread(target=answers, daemon=True).start()
sys.exit(subprocess.call(command))
"#;

/// ssh to a rooted guest: What a machine alone answers is as the other
/// stand-in has it, and every other command runs in the guest's root. The
/// guest writes to its disk until it is down.
const ROOTED_SSH: &str = r#"#!/bin/sh
S='@STATE@' reach=
for last; do [ "$before" != -R ] || reach=$last; before=$last; done
[ -e "$S/rooted" ] || exec "$S/ssh" "$@"
[ ! -e "$S/disk" ] || touch "$(cat "$S/disk")"
case "$last" in "python3 -c 'import socket"*|"sudo systemctl poweroff"|"uname -r"|"pacman -Q"|"sudo journalctl "*) exec "$S/ssh" "$@" ;; esac
printf '%s\n' "$(printf '%s' "$last" | tr '\n' ' ')" >> "$S/ssh.log"
pid=$(cat "$S/qemu.pid")
set -- nsenter -U -m -n --preserve-credentials -t "$pid" chroot "$S/root" /usr/bin/env -i PATH=/own:/usr/bin HOME=/root /bin/sh -c "$last"
[ -z "$reach" ] || set -- "$S/reach" -t "$pid" "$reach" "$@"
exec "$@"
"#;

/// The same for a guest that runs what it is told.
pub fn rooted(name: &str, guest: &str) -> PathBuf {
    let dir = staged(name, guest);
    let state = dir.join("state");
    for (file, body) in [("qemu", QEMU), ("ssh", SSH), ("boot", ROOT), ("reach", ROOTED_REACH)] {
        program(&state.join(file), &body.replace("@STATE@", state.to_str().unwrap()));
    }
    stand_in(&dir, "qemu-system-x86_64", ROOTED_QEMU);
    stand_in(&dir, "ssh", ROOTED_SSH);
    dir
}
