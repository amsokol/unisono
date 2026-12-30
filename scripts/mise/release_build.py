"""Build what a release gives out, an archive for each system in target/release-files/.

bin/       our plugins of protoc and buf, and `unisono`, which puts the skills into an application
           and holds the borders between its components
licenses/  those of Go and of the modules that are in the programs
proto/     the options of the framework, which the contracts of an application import
skills/    what the agents of an application read before they write with the framework

Go builds for every system on one machine. It has to be Linux, the only one where this was tried.
The same commit gives the same archive each time. The one for this machine is unpacked and tried.
Run it as `mise run release:build`.
"""

import gzip
import hashlib
import os
import platform
import re
import shutil
import sys
import tarfile
import tempfile
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from release_programs import build_programs
from release_skills import write_skills
from release_try import try_archive
from repository import ROOT, output

OUT = Path("target/release-files")
# How we name each system, and how Go does.
SYSTEMS = {
    "linux-x64": ("linux", "amd64"),
    "linux-arm64": ("linux", "arm64"),
    "macos-arm64": ("darwin", "arm64"),
    "windows-x64": ("windows", "amd64"),
    "windows-arm64": ("windows", "arm64"),
}
LICENSE = re.compile(r"licen[sc]e|notice|copying|patents", re.IGNORECASE)


def write_licenses(programs: Path, into: Path) -> None:
    """Copy the license of Go, and those of every module that is in the programs."""
    (into / "go").mkdir(parents=True)
    shutil.copyfile(Path(output("go", "env", "GOROOT").strip(), "LICENSE"), into / "go/LICENSE")

    said = output("go", "version", "-m", programs)
    modules = sorted(set(re.findall(r"^\tdep\t(\S+)", said, re.MULTILINE)))
    for line in output("go", "list", "-m", "-f", "{{.Path}} {{.Dir}}", *modules).splitlines():
        module, folder = line.split(" ", 1)
        inside = Path(folder).iterdir()
        licenses = [file for file in inside if file.is_file() and LICENSE.match(file.name)]
        if not licenses:
            sys.exit(f"{module} has no license")
        (into / module).mkdir(parents=True, exist_ok=True)
        for file in licenses:
            shutil.copyfile(file, into / module / file.name)


def write_archive(folder: Path, archive: Path, time: int) -> None:
    """Pack a folder so that the same files always give the same bytes."""

    def plain(entry: tarfile.TarInfo) -> tarfile.TarInfo:
        """Take out what belongs to this machine: owner, time, and rights beyond the usual."""
        program = entry.isdir() or entry.name.startswith("bin/")
        entry.mode = 0o755 if program else 0o644
        entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        entry.mtime = time
        return entry

    with (
        gzip.GzipFile(archive, "wb", compresslevel=9, mtime=0) as packed,
        tarfile.open(fileobj=packed, mode="w", format=tarfile.GNU_FORMAT) as tar,
    ):
        for entry in sorted(folder.iterdir()):
            # It takes what is in a folder in the order of the names.
            tar.add(entry, entry.name, filter=plain)


def build(system: str, version: str, time: int) -> Path:
    """Build the archive for one system."""
    archive = OUT / f"unisono-v{version}-{system}.tar.gz"
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        name, processor = SYSTEMS[system]
        build_programs(folder / "bin", {"GOOS": name, "GOARCH": processor})
        shutil.copytree("proto", folder / "proto")
        shutil.copyfile("LICENSE", folder / "LICENSE")
        if wrong := list(write_skills(folder / "skills", version)):
            sys.exit("\n".join(wrong))
        write_licenses(folder / "bin", folder / "licenses")
        write_archive(folder, archive, time)
    return archive


def main() -> None:
    """Build all archives, write their checksums, and try the one for this machine."""
    here = {"x86_64": "linux-x64", "aarch64": "linux-arm64"}.get(platform.machine())
    if platform.system() != "Linux" or here is None:
        sys.exit(f"a release is not built on {platform.system()} on {platform.machine()}")

    version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
    tag = output("git", "tag", "--points-at", "HEAD", "v[0-9]*").strip()
    if tag not in {"", f"v{version}"}:
        sys.exit(f"the tag says {tag}, and Cargo.toml {version}")
    time = int(output("git", "log", "-1", "--format=%ct"))

    if OUT.exists():
        shutil.rmtree(OUT)
    OUT.mkdir(parents=True)
    with ThreadPoolExecutor() as pool:
        archives = list(pool.map(lambda system: build(system, version, time), SYSTEMS))
    sums = [
        f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {archive.name}\n"
        for archive in sorted(archives)
    ]
    (OUT / "SHA256SUMS").write_text("".join(sums), newline="\n")

    try_archive(OUT / f"unisono-v{version}-{here}.tar.gz", version, tag)
    for file in sorted(OUT.iterdir()):
        print(f"{file.stat().st_size:>10}  {file}")


if __name__ == "__main__":
    os.chdir(ROOT)
    main()
