"""What PRISM's open guest runs: python3 inside.py. It says what the file's
other keys have to give a run: Root, the tree at its host path, a variable, a
topology, a package, a disk that outlives the run and a network that answers."""

import os
import pwd
import socket
import subprocess
from pathlib import Path

print("who", pwd.getpwuid(os.getuid()).pw_name)
print("here", os.getcwd())
print("word", os.environ.get("PRISM_GUEST_WORD", ""))
print("commit", os.environ.get("PRISM_VM_GIT", ""))
cpus = Path("/proc/cpuinfo").read_text().splitlines()
print("sockets", len({line for line in cpus if line.startswith("physical id")}))
print("cpus", os.cpu_count())
print("hostname", subprocess.run(["hostname"], capture_output=True, text=True, check=False).stdout.strip())
root = os.statvfs("/")
print("root GiB", round(root.f_blocks * root.f_frsize / 2**30))
mark = Path("/kept/runs")
runs = int(mark.read_text()) if mark.exists() else 0
print("kept runs", runs)
mark.write_text(f"{runs + 1}\n")
try:
    socket.create_connection(("geo.mirror.pkgbuild.com", 443), timeout=10).close()
    print("network open")
except OSError as e:
    print("network", e)
out = Path("/var/tmp/prism-guest-open")
out.mkdir(parents=True, exist_ok=True)
(out / "kernel").write_text(os.uname().release + "\n")
