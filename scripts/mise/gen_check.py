"""Fail when a generated file is not what the current tools write.

So it is too when one is left over that they write no more. Run it as `mise run gen:check`.
"""

import filecmp
import os
import tempfile
from collections.abc import Iterator
from pathlib import Path

from gen import generate
from repository import ROOT, files, report, succeeds


def problems() -> Iterator[str]:
    """Give all that is wrong."""
    with tempfile.TemporaryDirectory() as folder:
        fresh = Path(folder)
        generate(fresh)
        written = {file.relative_to(fresh) for file in fresh.rglob("*") if file.is_file()}
        kept = set(files("*/generated/*"))
        stale = False
        for file in sorted(kept - written):
            stale = True
            yield f"{file} is left over: nothing writes it any more"
        for file in sorted(written - kept):
            stale = True
            yield f"{file} is missing, or git ignores it"
        for file in sorted(written & kept):
            if not filecmp.cmp(file, fresh / file, shallow=False):
                stale = True
                # It is there to show the difference: that there is one is known.
                succeeds("git", "--no-pager", "diff", "--no-index", "--", file, fresh / file)
        if stale:
            yield "generated files are out of date: run mise run gen"


if __name__ == "__main__":
    os.chdir(ROOT)
    report(problems())
