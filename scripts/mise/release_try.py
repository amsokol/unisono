"""Look whether an archive of a release is whole, and whether it does what it is for.

Each program in it has to run, and an application has to get from it what the README promises.
It has to be the one for this system. On a tag each program has to say the version of the tag.
It is no task itself: `mise run release:build` imports it.
"""

import shutil
import sys
import tempfile
from pathlib import Path

from repository import output
from test_application import try_application

PROGRAMS = [
    "buf-plugin-unisono",
    "protoc-gen-unisono",
    "protoc-gen-unisono-go",
    "protoc-gen-unisono-rust",
    "unisono",
]


def try_archive(archive: Path, version: str, tag: str) -> None:
    """Unpack it and run what is in it. The tag is that of the commit, or empty."""
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        shutil.unpack_archive(archive, work, filter="data")
        for file, what in [
            ("proto/unisono/signin/v1/sign_in.proto", "protos"),
            ("skills/unisono-component/example/loans/rust/src/lib.rs.txt", "skills"),
            ("licenses/google.golang.org/protobuf/LICENSE", "licenses of others"),
        ]:
            if not (work / file).is_file():
                sys.exit(f"{archive} has no {what}")

        for program in PROGRAMS:
            said = output(work / "bin" / program, "--version").rstrip("\n")
            print(said)
            if not said.startswith(f"{program} v") or (tag and said != f"{program} {tag}"):
                sys.exit(f'{program} of {archive} should say "{program} {tag or "v…"}"')
        try_application(work, version)
