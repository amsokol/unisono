"""Run the tests in Go, on Linux with the race detector.

It needs a compiler of C, which not every other system has. Run it as `mise run test:go`.
"""

import os
import sys

from repository import ROOT, run

if __name__ == "__main__":
    os.chdir(ROOT)
    race = ["-race"] if sys.platform == "linux" else []
    # Nothing from the cache: Go does not see that a program has changed that a test runs.
    run("go", "test", "-count=1", *race, "./...")
