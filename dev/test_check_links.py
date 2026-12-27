"""Tests for check_links.py. Run with: python3 -m unittest discover dev"""

import pathlib
import subprocess
import tempfile
import unittest

import check_links


class BrokenLinksTest(unittest.TestCase):
    def check(self, text: str) -> list[tuple[int, str]]:
        """Return the broken links of a page saved next to an existing file."""
        with tempfile.TemporaryDirectory() as name:
            root = pathlib.Path(name)
            subprocess.run(["git", "init", "-q", name], check=True)
            (root / "docs").mkdir()
            (root / "docs/exists (1).md").touch()
            (root / "docs/page.md").write_text(text, encoding="utf-8")
            return [(line, target) for _, line, target in check_links.broken_links(root)]

    def test_reports_links_to_missing_files(self):
        text = "ok\n[a](missing.md#part) and [b](../no.md 'title')\n\n[ref]: gone.md\n"
        self.assertEqual(
            self.check(text), [(2, "missing.md#part"), (2, "../no.md"), (4, "gone.md")]
        )

    def test_accepts_existing_files_web_addresses_and_anchors(self):
        text = (
            "[a](exists%20(1).md#x) [b](<exists (1).md>) [c](/docs/page.md) [d](#here)\n"
            "[e](https://example.org/no.md) [f](mailto:a@example.org)\n"
        )
        self.assertEqual(self.check(text), [])

    def test_ignores_links_inside_code(self):
        text = "`[a](no.md)`\n```md\n[b](no.md)\n~~~\n[c](no.md)\n```\n[d](no.md)\n"
        self.assertEqual(self.check(text), [(7, "no.md")])


if __name__ == "__main__":
    unittest.main()
