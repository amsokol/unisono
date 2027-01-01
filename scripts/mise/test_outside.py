"""Run the tests that know only the address of a program, with the programs of the example in Go.

Then with the books in one language and the others, which call them and listen to them, in the
other, both ways round. With all of them in Rust they run in `mise run test:rust`. Run it as
`mise run test:outside`.
"""

import os
import shutil
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from repository import ROOT, run

BUILT = Path("target/programs")
# Cargo puts them there when it compiles the tests.
IN_RUST = Path("target/debug")
IN_GO = BUILT / "go"
# Each folder with the language of each program.
MIXED = {
    "books-in-go": {"books": IN_GO, "loans": IN_RUST, "notices": IN_RUST, "library": IN_GO},
    "loans-in-go": {"books": IN_RUST, "loans": IN_GO, "notices": IN_GO, "library": IN_RUST},
}


def test(folder: Path) -> None:
    """Run them with the programs in this folder."""
    # The whole workspace, as `test:rust` has it: for one package Cargo would compile much anew.
    tests = ["cargo", "test", "--workspace", "--test", "outside", "--locked"]
    run(*tests, env=os.environ | {"PROGRAMS": str(folder.resolve())})


if __name__ == "__main__":
    os.chdir(ROOT)
    IN_GO.mkdir(parents=True, exist_ok=True)
    run("go", "build", "-o", IN_GO, "./example/library/go/programs/...")
    test(IN_GO)
    end = ".exe" if os.name == "nt" else ""
    for name, programs in MIXED.items():
        shutil.rmtree(BUILT / name, ignore_errors=True)
        (BUILT / name).mkdir()
        for program, language in programs.items():
            (BUILT / name / f"{program}{end}").hardlink_to(language / f"{program}{end}")
    with ThreadPoolExecutor() as both:
        list(both.map(test, [BUILT / name for name in MIXED]))
