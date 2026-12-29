"""Fail when a word stands where it must not. Run it as `mise run lint:words`.

Everywhere, in every commit too: the word that would make of a framework more than it is, and the
names of private programs that use it. Those stand one on a line in .private-words, which git
ignores: this repository is public, so not even this check may say them.
In the logic of the example: how a call travels.
"""

import os
import re
import subprocess
import sys
from collections.abc import Iterator
from pathlib import Path

from repository import ROOT, report


def forbidden() -> str:
    """Give the words that stand nowhere, as one pattern."""
    # The brackets keep this file itself out of what is found.
    words = ["kerne[l]"]
    private = Path(".private-words")
    if private.exists():
        # An editor on Windows may put a mark before the first word, and nobody sees a space.
        lines = private.read_text(encoding="utf-8-sig").splitlines()
        words += [line.strip() for line in lines if line.strip()]
    return "|".join(words)


def in_the_files(words: str, *where: str) -> bool:
    """Tell whether the words stand in the files, also in those that git does not know yet."""
    code = subprocess.run(
        ["git", "--no-pager", "grep", "--untracked", "-nIiwE", "-e", words, "--", *where],
        check=False,
        stdout=sys.stderr,
    ).returncode
    # That the search itself has failed, or was stopped, is no answer.
    if code not in {0, 1}:
        sys.exit(code)
    return code == 0


def in_the_history(words: str) -> bool:
    """Tell whether the words stand in a commit: in its message, its author or its change."""
    word = re.compile(rf"(?<!\w)(?:{words})(?!\w)", re.IGNORECASE)
    log = ["git", "log", "--all", "--format=%h %an%n%B", "--patch", "--unified=0", "--no-color"]
    found = False
    with subprocess.Popen(log, stdout=subprocess.PIPE, text=True, errors="replace") as history:
        for line in history.stdout or ():
            if word.search(line):
                print(line, end="", file=sys.stderr)
                found = True
    if history.returncode != 0:
        sys.exit(history.returncode)
    return found


def problems() -> Iterator[str]:
    """Give all that is wrong."""
    words = forbidden()
    if in_the_files(words):
        yield "these words must not stand in this repository"
    if in_the_history(words):
        yield "these words must not stand in its history"
    if in_the_files("http|mcp", "example/books/rust/src/*.rs", "example/loans/rust/src/*.rs"):
        yield "the logic of a component knows how a call travels"


if __name__ == "__main__":
    os.chdir(ROOT)
    report(problems())
