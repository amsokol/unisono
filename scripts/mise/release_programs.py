"""Build our programs, three plugins of protoc, one of buf and `unisono`, as a release has them.

They are for the system that GOOS and GOARCH name, or for this one.
Run it as `mise run release:programs -- <folder>`.
"""

import os
import sys
from pathlib import Path

from repository import ROOT, run


def build_programs(folder: Path, system: dict[str, str]) -> None:
    """Build them into a folder. The system is named by the variables of Go, or not at all."""
    folder.mkdir(parents=True, exist_ok=True)
    run(
        *("go", "build", "-trimpath", "-ldflags=-s -w", "-o", f"{folder}{os.sep}"),
        *("./buf/...", "./protoc/...", "./skills/..."),
        env={**os.environ, **system, "CGO_ENABLED": "0"},
    )


if __name__ == "__main__":
    os.chdir(ROOT)
    match sys.argv[1:]:
        case [folder]:
            build_programs(Path(folder), {})
        case _:
            sys.exit("say a folder: mise run release:programs -- <folder>")
