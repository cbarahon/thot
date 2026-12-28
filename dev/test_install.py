"""Tests of the parts of deploy/install.sh that work without administrator permissions."""

import re
import subprocess
import tempfile
import unittest
from pathlib import Path

INSTALLER = Path(__file__).resolve().parent.parent / "deploy/install.sh"


class ActiveRunWarning(unittest.TestCase):
    def warning(self, *programs):
        """Return what the installer prints when only `programs` are running."""
        function = re.search(
            r"^warn_active_run\(\)\{\n.*?^\}$", INSTALLER.read_text(), re.S | re.M
        ).group()
        with tempfile.TemporaryDirectory() as processes:
            for number, program in enumerate(programs, 1):
                folder = Path(processes, str(number))
                folder.mkdir()
                (folder / "comm").write_text(f"{program}\n")
            result = subprocess.run(
                ["bash", "-euc", f'{function}\nwarn_active_run "$1"', "bash", processes],
                capture_output=True,
                text=True,
                check=True,
            )
        return result.stderr

    def test_installer_warns_during_an_active_run(self):
        self.assertIn("a Thot run is active", self.warning("bash", "thot-engine"))

    def test_installer_says_nothing_without_a_run(self):
        self.assertEqual(self.warning("bash", "thot"), "")
        self.assertEqual(self.warning(), "")

    def test_the_warning_comes_before_the_first_replaced_program(self):
        text = INSTALLER.read_text()
        self.assertLess(text.index("\nwarn_active_run\n"), text.index("\ninstall -"))


if __name__ == "__main__":
    unittest.main()
