#!/usr/bin/env python3
"""Report Markdown links that point to missing files in this repository.

Only links to local files are checked. Web addresses, anchors inside a page and
anything written inside code are ignored.
"""

import pathlib
import re
import subprocess
import sys
import urllib.parse

FENCE = re.compile(r"^ {0,3}(?:> ?)*(?P<mark>`{3,}|~{3,})(?P<info>.*)$")
CODE_SPAN = re.compile(r"(?<!`)(`+)(?!`)(.*?)(?<!`)\1(?!`)")
# [text](target "title") and [text](<target>); the target may contain one level of ().
INLINE = re.compile(r"\]\(\s*(?:<([^>]*)>|((?:[^\s()]|\([^\s()]*\))+))(?:\s+[^)]*)?\)")
# [label]: target
REFERENCE = re.compile(r"^ {0,3}\[[^\]^][^\]]*\]:\s*(?:<([^>]*)>|(\S+))")
SCHEME = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")


def links(text: str) -> list[tuple[int, str]]:
    """Return the line number and target of every link outside code."""
    found = []
    fence = ""
    for number, line in enumerate(text.splitlines(), 1):
        match = FENCE.match(line)
        if fence:
            if match and match["mark"].startswith(fence) and not match["info"].strip():
                fence = ""
            continue
        if match and not (match["mark"][0] == "`" and "`" in match["info"]):
            fence = match["mark"]
            continue
        line = CODE_SPAN.sub("", line)
        for pattern in (INLINE, REFERENCE):
            for link in pattern.finditer(line):
                found.append((number, link[1] if link[1] is not None else link[2]))
    return found


def markdown_files(root: pathlib.Path) -> list[pathlib.Path]:
    """List the Markdown files known to Git, including new ones not yet added."""
    output = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.md"],
        cwd=root,
        check=True,
        capture_output=True,
    ).stdout.decode()
    paths = (root / name for name in output.split("\0") if name)
    return sorted({path for path in paths if path.is_file()})


def broken_links(root: pathlib.Path) -> list[tuple[pathlib.Path, int, str]]:
    """Return the file, line and target of each link to a missing file."""
    broken = []
    for path in markdown_files(root):
        for number, target in links(path.read_text(encoding="utf-8")):
            name = urllib.parse.unquote(re.split(r"[#?]", target, maxsplit=1)[0])
            if not name or SCHEME.match(target) or target.startswith("//"):
                continue
            base = root if name.startswith("/") else path.parent
            if not (base / name.lstrip("/")).exists():
                broken.append((path.relative_to(root), number, target))
    return broken


def main() -> int:
    """Print the broken links and return a failing status if there are any."""
    root = pathlib.Path(__file__).resolve().parent.parent
    broken = broken_links(root)
    for path, number, target in broken:
        print(f"{path}:{number}: missing {target}")
    if broken:
        print(f"{len(broken)} broken links", file=sys.stderr)
    return 1 if broken else 0


if __name__ == "__main__":
    sys.exit(main())
