"""Make a version ready: its number in Cargo.toml, and its part of the changelog.

That part is built from the records of changes. The commit, the push and the tag are not made here.
Run it as `mise run release -- [<version>]`. Without a version the last one is raised by the kinds
of the changes.
"""

import os
import re
import sys
from pathlib import Path

from repository import ROOT, output, run


def numbers(version: str) -> tuple[int, ...]:
    """Read the three numbers of a version."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        sys.exit(f'"{version}" is no version: it has three numbers, such as 0.1.0')
    return tuple(int(number) for number in version.split("."))


def make_ready(version: str) -> None:
    """Write the version wherever it stands."""
    last = output("changie", "latest", "--remove-prefix").strip()
    if numbers(version) <= numbers(last):
        sys.exit(f"{last} is there already: {version} is not above it")

    run("changie", "batch", version, "--allow-no-changes=false")
    cargo = Path("Cargo.toml")
    text = re.sub(
        r'^version = ".*"$', f'version = "{version}"', cargo.read_text(), flags=re.MULTILINE
    )
    cargo.write_text(text, newline="\n")
    run("cargo", "update", "--quiet", "--workspace", "--offline")
    run("mise", "run", "changelog")
    print(f"""
{version} is ready to be committed. When the commit is on main, this checks it on every system, sets
the tag and publishes:
  gh workflow run release.yml""")


if __name__ == "__main__":
    os.chdir(ROOT)
    if output("git", "status", "--porcelain"):
        sys.exit("the working tree has changes: commit them first")
    match sys.argv[1:]:
        case []:
            make_ready(output("changie", "next", "auto").strip().removeprefix("v"))
        case [version]:
            make_ready(version.removeprefix("v"))
        case _:
            sys.exit("name one version, or none")
