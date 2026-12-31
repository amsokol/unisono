"""Run the tests that know only the address of a program, with the programs of the example in Go.

Those in Rust have them in `mise run test:rust`. Run it as `mise run test:outside`.
"""

import os
from pathlib import Path

from repository import ROOT, run

PROGRAMS = Path("target/programs/go")

if __name__ == "__main__":
    os.chdir(ROOT)
    PROGRAMS.mkdir(parents=True, exist_ok=True)
    run("go", "build", "-o", PROGRAMS, "./example/library/go/programs/...")
    # The whole workspace, as `test:rust` has it: for one package Cargo would compile much anew.
    tests = ["cargo", "test", "--workspace", "--test", "outside", "--locked"]
    run(*tests, env=os.environ | {"PROGRAMS": str(PROGRAMS.resolve())})
