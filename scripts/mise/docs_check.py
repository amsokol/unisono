"""Fail when a document does not say how the repository is laid out.

The tree in ARCHITECTURE.md, section "The folders", names every folder at the root and no other. A
skill links only to what an application gets. And there is no script of the shell, which no check
here would look at, and which works on one system and not on the next.
Run it as `mise run docs:check`.
"""

import os
import re
import tempfile
from collections.abc import Iterator
from pathlib import Path

from release_skills import write_skills
from repository import ROOT, files, report

SECTION = 'ARCHITECTURE.md, section "The folders"'


def named_folders() -> set[str]:
    """Read the folders that ARCHITECTURE.md names."""
    named = set()
    here = False
    for line in Path("ARCHITECTURE.md").read_text().splitlines():
        if re.match(r"#+ ", line):
            here = re.fullmatch(r"#+ The folders", line) is not None
        elif here and (folder := re.match(r"([^/ ]+)/ ", line)):
            named.add(folder[1])
    return named


def problems() -> Iterator[str]:
    """Give all that is wrong."""
    named = named_folders()
    for folder in sorted({file.parts[0] for file in files() if len(file.parts) > 1} - named):
        yield f"{SECTION}, does not name {folder}/"
    for folder in sorted(named):
        if not Path(folder).is_dir():
            yield f"{SECTION}, names {folder}/, which is not there"

    for script in files("*.sh"):
        yield f"{script}: a script here is in Python, .claude/rules/repository-layout.md"

    with tempfile.TemporaryDirectory() as folder:
        yield from write_skills(Path(folder), "0.0.0")


if __name__ == "__main__":
    os.chdir(ROOT)
    report(problems())
