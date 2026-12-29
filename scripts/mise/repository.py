"""The repository that the tasks work on, and how they run the programs that they need.

It is no task itself: the scripts beside it import it.
"""

import subprocess
import sys
from collections.abc import Iterable
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parents[2]


def succeeds(*command: str | Path) -> bool:
    """Run a program, which says by itself what is wrong, and tell whether all was well."""
    return subprocess.run(command, check=False).returncode == 0


def run(*command: str | Path, env: dict[str, str] | None = None) -> None:
    """Run a program, and end the task as it ends when it fails."""
    code = subprocess.run(command, check=False, env=env).returncode
    if code != 0:
        sys.exit(code)


def output(*command: str | Path) -> str:
    """Give what a program writes, and end the task as it ends when it fails."""
    done = subprocess.run(command, check=False, stdout=subprocess.PIPE, text=True)
    if done.returncode != 0:
        sys.exit(done.returncode)
    return done.stdout


def files(*patterns: str) -> list[Path]:
    """List the files of the working tree but those that git ignores.

    New ones count before they are added to git, and one that was deleted counts no more.
    """
    listed = output(
        "git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", *patterns
    )
    return sorted({Path(name) for name in listed.split("\0") if name and Path(name).exists()})


def report(problems: Iterable[str]) -> NoReturn:
    """Say each problem as it is found, and end the task: it fails when there is one."""
    failed = False
    for problem in problems:
        print(problem, file=sys.stderr)
        failed = True
    sys.exit(1 if failed else 0)
