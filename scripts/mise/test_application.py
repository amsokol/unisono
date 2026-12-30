"""Set up an application on this system as the README says, and see that it has all it needs.

What the README shows is taken from it word for word: the tools, the tasks and the rules of buf.
The application has the contracts and the components of the example, in other folders and in crates
of other names, which nobody compiles. Nothing is downloaded: the tools are those of this
repository, and the framework is what a release would give out for this system.
Run it as `mise run test:application`. `mise run release:build` does the same with its archive.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import tomllib
from pathlib import Path

from release_programs import build_programs
from release_skills import write_skills
from repository import ROOT, output

CONTRACT = "contracts/library/books/v1/books.proto"
# Each crate by its folder: its name, what it takes, and what of the example lies in it.
CRATES = {
    "framework": ("unisono", [], ""),
    "written/books": ("books-contract", ["framework"], "books/api/generated/rust"),
    "written/loans": ("loans-contract", ["framework"], "loans/api/generated/rust"),
    "parts/shelf": ("shelf", ["written/books"], "books/rust/src"),
    "parts/desk": ("desk", ["written/books", "written/loans"], "loans/rust/src"),
    "server": ("server", ["parts/shelf", "parts/desk"], "library/rust/src"),
}


def shown(kind: str, word: str) -> str:
    """Give what the README shows of this kind with this word in it."""
    block = re.compile(rf"^ *```{kind}\n(.*?)^ *```$", re.MULTILINE | re.DOTALL)
    blocks = block.findall(Path("README.md").read_text())
    return "\n".join(textwrap.dedent(block) for block in blocks if word in block)


def write_application(folder: Path, version: str) -> None:
    """Write its files: what the README shows, and contracts."""
    for contracts in ["example/books/api/proto", "example/journal/proto"]:
        shutil.copytree(contracts, folder / "contracts", dirs_exist_ok=True)
    tasks = shown("toml", "[tasks.").replace("<version>", version)
    modules = "version: v2\nmodules: [{ path: contracts }, { path: .cache/proto }]\n"
    for name, text in {
        "mise.toml": tasks,
        "buf.yaml": modules + shown("yaml", "UNISONO_BREAKING"),
        ".gitignore": ".cache/\n",
    }.items():
        (folder / name).write_text(text, newline="\n")


def write_crate(folder: Path, crate: str, *more: str) -> None:
    """Write its Cargo.toml, with what it takes and more than that."""
    name, takes, _ = CRATES[crate]
    lines = [
        f'[package]\nname = "{name}"\nedition = "2024"\n[lib]\npath = "lib.rs"\n[dependencies]'
    ]
    up = "../" * (crate.count("/") + 1)
    lines += [f'{CRATES[other][0]} = {{ path = "{up}{other}" }}' for other in [*takes, *more]]
    if (folder / crate / "bin").is_dir():
        lines += [f'[[bin]]\nname = "{name}"\npath = "bin/library.rs"']
    (folder / crate / "Cargo.toml").write_text("\n".join(lines) + "\n", newline="\n")


def write_crates(folder: Path) -> None:
    """Write a workspace of Cargo that keeps to the borders between its components."""
    for crate, (_, _, code) in CRATES.items():
        if code:
            shutil.copytree(Path("example", code), folder / crate)
        else:
            (folder / crate).mkdir()
            (folder / crate / "lib.rs").touch()
        write_crate(folder, crate)
    members = f'[workspace]\nresolver = "3"\nmembers = {json.dumps(list(CRATES))}\n'
    (folder / "Cargo.toml").write_text(members, newline="\n")


def try_application(framework: Path, version: str) -> None:
    """Set it up with the framework in this folder, and end the task when something is wrong."""
    protovalidate = Path(output("mise", "where", "http:protovalidate").strip())
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work, "application")
        write_application(folder, version)
        # A mise that knows nothing of this machine and asks nobody. Buf, Cargo and Python are
        # those with which this task itself runs: they stand in PATH.
        env = {name: said for name, said in os.environ.items() if "MISE_" not in name}
        env |= {
            f"MISE_{name}_DIR": f"{work}/{name}" for name in ["CACHE", "CONFIG", "DATA", "STATE"]
        }
        env |= {
            "MISE_TRUSTED_CONFIG_PATHS": str(folder),
            "MISE_OFFLINE": "1",
            "MISE_DISABLE_TOOLS": "buf,python",
        }

        def tell(*command: str) -> subprocess.CompletedProcess[str]:
            """Run a program in the application, and give what it says."""
            return subprocess.run(
                command,
                check=False,
                cwd=folder,
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
            )

        def must(*command: str) -> None:
            """Run a program that has to end well."""
            if (done := tell(*command)).returncode != 0:
                sys.exit(f"an application as the README has it: {' '.join(command)}\n{done.stdout}")

        for tool, where in {
            f"http:protovalidate@{protovalidate.name}": protovalidate,
            f"github:amsokol/unisono@{version}": framework,
        }.items():
            must("mise", "link", tool, str(where))
        must("mise", "run", "protos")
        must("mise", "run", "skills")
        for file in [
            ".cache/proto/unisono/signin/v1/sign_in.proto",
            ".claude/skills/unisono-contract/SKILL.md",
        ]:
            if not (folder / file).is_file():
                sys.exit(f"an application as the README has it does not get {file}")
        must("mise", "exec", "--", "buf", "lint")

        write_crates(folder)
        must("cargo", "generate-lockfile", "--offline")
        must("mise", "run", "lint:borders")
        write_crate(folder, "parts/desk", "parts/shelf")
        must("cargo", "generate-lockfile", "--offline")
        done = tell("mise", "run", "lint:borders")
        if done.returncode == 0 or "desk takes shelf" not in done.stdout:
            sys.exit(f"an application as the README has it has no borders:\n{done.stdout}")
        write_crate(folder, "parts/desk")

        must("git", "init", "--quiet")
        must("git", "add", ".")
        who = ["-c", "user.name=test", "-c", "user.email=test@library.test"]
        must("git", *who, "commit", "--quiet", "--message", "first")
        must("git", *who, "tag", "--annotate", "v1.0.0", "--message", "first")
        must("mise", "run", "lint:breaking")
        contract = folder / CONTRACT
        contract.write_text(contract.read_text().replace("GetBook", "FetchBook"), newline="\n")
        done = tell("mise", "run", "lint:breaking")
        if done.returncode == 0 or "GetBook" not in done.stdout:
            sys.exit(f"an application as the README has it may break its callers:\n{done.stdout}")
        print("An application as the README has it gets the protos, the skills and our checks")


if __name__ == "__main__":
    os.chdir(ROOT)
    number = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
    with tempfile.TemporaryDirectory() as given:
        out = Path(given)
        build_programs(out / "bin", {})
        shutil.copytree("proto", out / "proto")
        if wrong := list(write_skills(out / "skills", number)):
            sys.exit("\n".join(wrong))
        try_application(out, number)
