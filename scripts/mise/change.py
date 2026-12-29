"""Record a change, then rebuild CHANGELOG.md with it.

Run it as `mise run change -- -k <kind> -b <text>`.
"""

import os
import sys

from repository import ROOT, run

if __name__ == "__main__":
    os.chdir(ROOT)
    run("changie", "new", *sys.argv[1:])
    run("mise", "run", "changelog")
