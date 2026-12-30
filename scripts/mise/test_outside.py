"""Run the tests that know only the address of a program, with the programs of the example in Go.

Those in Rust have them in `mise run test:rust`. Run it as `mise run test:outside`.
"""

import os
from pathlib import Path

from repository import ROOT, run

PROGRAMS = Path("target/programs/go")
# What the programs in Go do not have yet, by the stage of ROADMAP.md that brings it.
LATER = {
    "Go 8": [
        "agent::an_agent_hears_that_a_field_is_not_there",
        "events::",
        "orders::a_task_that_is_not_there_is_not_known",
        "orders::an_agent_hears_by_itself_how_its_order_ends",
        "orders::how_an_order_stands_is_told_at_once",
        "orders::nobody_else_can_follow_an_order",
        "orders::who_waits_no_longer_changes_nothing",
    ],
    "Go 9": ["telemetry::"],
}

if __name__ == "__main__":
    os.chdir(ROOT)
    PROGRAMS.mkdir(parents=True, exist_ok=True)
    run("go", "build", "-o", PROGRAMS, "./example/library/go/programs/...")
    left_out = [word for names in LATER.values() for name in names for word in ("--skip", name)]
    # The whole workspace, as `test:rust` has it: for one package Cargo would compile much anew.
    tests = ["cargo", "test", "--workspace", "--test", "outside", "--locked"]
    run(*tests, "--", *left_out, env=os.environ | {"PROGRAMS": str(PROGRAMS.resolve())})
