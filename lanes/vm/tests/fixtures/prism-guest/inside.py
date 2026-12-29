"""What PRISM's own guest runs: python3 /opt/prism-guest/inside.py STATUS. It
says what a run has to carry in and leaves what a run has to bring back."""

import os
import pwd
import subprocess
import sys
from pathlib import Path

print("provision", Path("/etc/prism-guest").read_text().strip())
print("commit", os.environ.get("PRISM_VM_GIT", ""))
print("who", pwd.getpwuid(os.getuid()).pw_name)
print("here", os.getcwd())
print("vendor", Path("/sys/class/dmi/id/sys_vendor").read_text().strip())
out = Path("/var/tmp/prism-guest")
out.mkdir(parents=True, exist_ok=True)
(out / "kernel").write_text(os.uname().release + "\n")
subprocess.run(["sudo", "tee", "/dev/ttyS1"], input=b"to the second port\n", stdout=subprocess.DEVNULL, check=False)
print("a line on stderr", file=sys.stderr)
sys.stdout.flush()
sys.exit(int(sys.argv[1]) if len(sys.argv) > 1 else 0)
