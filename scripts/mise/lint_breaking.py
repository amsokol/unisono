"""Fail when a contract breaks those who call it as it was in the last release.

Another commit to compare with may be named: `mise run lint:breaking -- [<commit>]`.
"""

import os
import shutil
import sys
import tempfile
from pathlib import Path

from repository import ROOT, output, run, succeeds


def check(was: str) -> None:
    """Hold the contracts against those of a commit."""
    print(f"The contracts against {was}", file=sys.stderr)
    with tempfile.TemporaryDirectory() as folder:
        archive, before = Path(folder, "before.tar"), Path(folder, "before")
        run("git", "archive", "--output", archive, was)
        shutil.unpack_archive(archive, before, filter="data")
        shutil.copytree(".cache/proto", before / ".cache/proto")

        # With an exception in buf.yaml it wants the same folders on both sides. A new one breaks
        # nobody.
        settings = before / "buf.yaml"
        for contracts in output("buf", "config", "ls-modules").split():
            if not (before / contracts).exists():
                shutil.copytree(contracts, before / contracts)
                added = f"modules:\n  - path: {contracts}\n"
                settings.write_text(settings.read_text().replace("modules:\n", added, 1))

        # buf compares each folder of contracts by itself. Without this, a file of another folder
        # that a contract no longer imports would be one that has gone.
        if not succeeds("buf", "breaking", "--exclude-imports", "--against", before):
            sys.exit(
                "A change that callers do not feel stays in the package; any other goes into a "
                "new one, v2 beside v1."
            )


if __name__ == "__main__":
    os.chdir(ROOT)
    match sys.argv[1:]:
        case []:
            check(output("git", "describe", "--tags", "--abbrev=0", "--match", "v*").strip())
        case [commit]:
            check(commit)
        case _:
            sys.exit("name one commit, or none")
