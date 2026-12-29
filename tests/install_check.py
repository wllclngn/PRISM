#!/usr/bin/env python3
"""prism_install.py from outside, as the invoking user: Its ownership check on every refusal and
its install, which copies nothing without root."""

import importlib.util
import io
import os
import shutil
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location("prism_install", ROOT / "prism_install.py")
prism_install = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(prism_install)


class BuildOwned(unittest.TestCase):
    def setUp(self):
        self.top = Path(tempfile.mkdtemp(prefix="prism-install-"))
        self.addCleanup(shutil.rmtree, self.top)
        self.folder = self.top / "release"
        self.folder.mkdir(mode=0o755)
        self.build = self.folder / "prism"
        self.build.write_bytes(b"\x7fELF")
        self.build.chmod(0o755)
        self.me = os.getuid()

    def test_a_build_only_its_user_could_write_is_owned(self):
        self.assertTrue(prism_install.build_owned(self.me, self.build))

    def test_a_folder_above_another_could_write_refuses_it(self):
        for mode in (0o775, 0o757, 0o1777):
            self.folder.chmod(mode)
            self.assertFalse(prism_install.build_owned(self.me, self.build), oct(mode))
        self.folder.chmod(0o755)

    def test_a_build_another_could_write_refuses_it(self):
        self.build.chmod(0o775)
        self.assertFalse(prism_install.build_owned(self.me, self.build))

    def test_a_build_of_another_user_refuses_it(self):
        self.assertNotEqual(self.me, 0, "the check runs as the invoking user")
        self.assertFalse(prism_install.build_owned(self.me + 1, self.build))

    def test_a_link_or_nothing_in_the_build_s_place_refuses_it(self):
        link = self.folder / "link"
        link.symlink_to(self.build)
        self.assertFalse(prism_install.build_owned(self.me, link))
        self.assertFalse(prism_install.build_owned(self.me, self.folder / "none"))


class Install(unittest.TestCase):
    def test_without_root_it_copies_nothing_and_says_nothing(self):
        top = Path(tempfile.mkdtemp(prefix="prism-install-"))
        self.addCleanup(shutil.rmtree, top)
        build, binary = top / "prism", top / "bin" / "prism"
        build.write_bytes(b"\x7fELF")
        self.assertNotEqual(os.geteuid(), 0, "the check runs as the invoking user")
        self.assertIsNone(prism_install.install(build, binary))
        self.assertFalse(binary.exists())
        said = io.StringIO()
        with redirect_stdout(said):
            self.assertEqual(prism_install.main(), 0)
        self.assertEqual(said.getvalue(), "")


if __name__ == "__main__":
    unittest.main(verbosity=2)
