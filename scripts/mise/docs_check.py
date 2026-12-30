"""Fail when a document does not say how the repository is laid out.

The tree in ARCHITECTURE.md, section "The folders", names every folder at the root and no other. A
skill links only to what an application gets, and comes there whole. And there is no script of the
shell, which no check here would look at, and which works on one system and not on the next.
Run it as `mise run docs:check`.
"""

import os
import re
import shutil
import subprocess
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


def lacking(skill: Path) -> Iterator[str]:
    """Let the tools of each language say what is missing in a skill as an application gets it.

    They find by themselves what a file names, and do not trust the script that has brought it.
    """
    for file in skill.rglob("*.txt"):
        file.rename(file.with_suffix(""))
    commands: list[list[str | Path]] = []
    if code := sorted(skill.rglob("*.rs")):
        # It follows each module, also when it only writes to where nobody reads.
        commands.append(["rustfmt", "--edition", "2024", "--emit", "stdout", *code])
    if any(skill.rglob("*.proto")):
        shutil.copytree(".cache/proto", skill / "of-others/proto")
        folders = sorted({file.relative_to(skill).as_posix() for file in skill.rglob("proto")})
        modules = "".join(f"  - path: {folder}\n" for folder in folders)
        (skill / "buf.yaml").write_text(f"version: v2\nmodules:\n{modules}", newline="\n")
        commands.append(["buf", "build", skill])
    for command in commands:
        done = subprocess.run(command, check=False, capture_output=True, text=True)
        if done.returncode != 0:
            yield f"skills/{skill.name} does not come whole, says {command[0]}:\n{done.stderr}"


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
        for skill in sorted(Path(folder).iterdir()):
            yield from lacking(skill)


if __name__ == "__main__":
    os.chdir(ROOT)
    report(problems())
