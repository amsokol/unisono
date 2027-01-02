"""Fail when the code, the tests too, does not compile for Windows. It needs no Windows.

Nothing is linked, so what aws-lc-sys has in C is not needed: this script is also the compiler and
the archiver that its build asks for, and compiles nothing. Run it as `mise run lint:windows`.
"""

import os
import sys
from pathlib import Path

from repository import ROOT, run

TARGET = "x86_64-pc-windows-msvc"
# How the archiver of Windows is told which file to write. The build looks whether it is there.
ARCHIVE = "-out:"


def compile_nothing(arguments: list[str]) -> None:
    """Do what a build asks a compiler or an archiver for, with an empty archive."""
    for argument in arguments:
        if argument.startswith(ARCHIVE):
            Path(argument.removeprefix(ARCHIVE)).touch()


def check() -> None:
    """Check the code in Rust, then that in Go."""
    os.chdir(ROOT)
    # By its name and not by its path, which would be cut at a space.
    nothing = f"python -m {Path(__file__).stem}"
    compilers = {
        f"CC_{TARGET}": nothing,
        f"AR_{TARGET}": nothing,
        "PYTHONPATH": str(Path(__file__).parent),
    }
    rust = ["cargo", "check", "--workspace", "--all-targets", "--locked", "--target", TARGET]
    run(*rust, env=os.environ | compilers)
    run("go", "vet", "./...", env=os.environ | {"GOOS": "windows"})


if __name__ == "__main__":
    if sys.argv[1:]:
        compile_nothing(sys.argv[1:])
    else:
        check()
