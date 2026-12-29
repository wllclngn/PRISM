#!/usr/bin/env python3
"""PRISM's install for a root run, the one copy every root entry runs ahead of PRISM.

Under sudo, pandemonium.py's prism entry and panda.py's prism and measure
entries run this with `/usr/bin/python3 -I` before they start PRISM. It copies PRISM's release build
over the root-owned binary at /usr/local/bin/prism when the two differ, and
only when no one but the invoking user or root could have written the build.

Exit 0 when the binary is current, was installed, or this ran without root or
with no build to install. Exit 1 when the build is refused, which the entry
logs and goes on past with whatever is installed.
"""

import filecmp
import os
import shutil
import stat
import sys
import time
from datetime import datetime
from pathlib import Path

BUILD = Path("/tmp/prism-build/release/prism")
BINARY = Path("/usr/local/bin/prism")


def build_owned(uid: int, build: Path = BUILD) -> bool:
    """Whether no one but uid or root could have written the build: The file and every folder
    above it, a root-owned sticky folder like /tmp aside, owned by one of the two and writable
    by no one else."""
    try:
        if not stat.S_ISREG(build.lstat().st_mode):
            return False
        for path in (build, *build.parents):
            st = path.lstat()
            sticky = st.st_uid == 0 and st.st_mode & stat.S_ISVTX
            if st.st_uid not in (uid, 0) or (st.st_mode & 0o022 and not sticky):
                return False
    except OSError:
        return False
    return True


def install(build: Path = BUILD, binary: Path = BINARY) -> tuple[str, str] | None:
    """As root, put the build at the binary, root-owned, when the two differ and build_owned
    holds for the invoking user (SUDO_UID, root without one): The level and line it logs, or
    None when there was nothing to do."""
    if os.geteuid() != 0 or not build.exists():
        return None
    if not build_owned(int(os.environ.get("SUDO_UID", "0")), build):
        return "WARN", f"{build} or a folder above it is writable by another user; it is not installed"
    if binary.exists() and filecmp.cmp(build, binary, shallow=False):
        return None
    staged = binary.with_name(".prism.new")
    shutil.copyfile(build, staged)
    os.chmod(staged, 0o755)
    os.replace(staged, binary)
    built = datetime.fromtimestamp(build.stat().st_mtime)
    return "INFO", f"Installed PRISM's build of {built:%Y-%m-%d %H:%M:%S} at {binary}"


def main() -> int:
    said = install()
    if said is None:
        return 0
    level, line = said
    print(f"[{time.strftime('%H:%M:%S')}] [{level}]   {line}", flush=True)
    return 1 if level == "WARN" else 0


if __name__ == "__main__":
    sys.exit(main())
