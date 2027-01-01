"""Set up an application on this system as the README says, and see that it has all it needs.

What the README shows is taken from it word for word: the tools, the tasks, the rules of buf and the
settings for Go. The application has the contracts and the components of the example, in other
folders. In Rust they lie in crates of other names, which nobody compiles. In Go they are a module
of its own, which takes the framework from this repository as it would by its version, writes the
code of the contracts and is compiled. The tools are those of this repository, and the framework is
what a release would give out for this system, so nothing is downloaded but modules of Go, where
this system has them not yet.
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
from collections.abc import Callable
from pathlib import Path

from release_programs import build_programs
from release_skills import write_skills
from repository import ROOT, output

# To run a program in the application: one whose end is looked at, and one that has to end well.
type Tell = Callable[..., subprocess.CompletedProcess[str]]
type Must = Callable[..., None]

CONTRACT = "contracts/library/books/v1/books.proto"
# Each crate by its folder: its name, what it takes, and what of the example lies in it.
CRATES = {
    "framework": ("unisono", [], ""),
    "written/books": ("books-contract", ["framework"], "books/api/generated/rust"),
    "written/letters": ("letters-contract", ["framework"], "letters/api/generated/rust"),
    "written/loans": ("loans-contract", ["framework"], "loans/api/generated/rust"),
    "parts/shelf": ("shelf", ["written/books"], "books/rust/src"),
    "parts/desk": ("desk", ["written/books", "written/loans"], "loans/rust/src"),
    "parts/letters": (
        "letters",
        ["written/books", "written/loans", "written/letters"],
        "letters/rust/src",
    ),
    "server": ("server", ["parts/shelf", "parts/desk", "parts/letters"], "library/rust/src"),
}
FRAMEWORK = "github.com/amsokol/unisono"
# The settings by which buf writes the code in Go, and the code itself. In the application all of it
# lies where it lies in the example.
JOURNAL = "journal/go/buf.gen.yaml"
SETTINGS = [*(f"{name}/api/buf.gen.yaml" for name in ["books", "letters", "loans"]), JOURNAL]
CODE = [
    "books/go/books",
    "journal/go/journal",
    "letters/go/letters",
    "library/go/programs",
    "loans/go/loans",
]
DESK = "loans/go/loans/loans.go"


def shown(kind: str, word: str) -> str:
    """Give what the README shows of this kind with this word in it."""
    block = re.compile(rf"^ *```{kind}\n(.*?)^ *```$", re.MULTILINE | re.DOTALL)
    blocks = block.findall(Path("README.md").read_text())
    return "\n".join(textwrap.dedent(block) for block in blocks if word in block)


def write_application(folder: Path, version: str) -> None:
    """Write its files: what the README shows, and contracts."""
    for contracts in ["books/api", "letters/api", "loans/api", "journal"]:
        shutil.copytree(f"example/{contracts}/proto", folder / "contracts", dirs_exist_ok=True)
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


def write_go(folder: Path) -> None:
    """Write the components in Go, and how the code of the contracts is written that they take."""
    for name in SETTINGS:
        # What is written in Rust stands last.
        text = Path("example", name).read_text().partition("  # The code in Rust")[0]
        text = re.sub(r"target/plugins/(protoc-gen-(?:connect-)?go)", r"[go, tool, \1]", text)
        text = text.replace("target/plugins/", "").replace(f"{FRAMEWORK}/example", "library.test")
        text = re.sub(r"example/(\w+)/(?:api/)?proto/library", r"contracts/library/\1", text)
        (folder / name).parent.mkdir(parents=True)
        (folder / name).write_text(text.replace("example/", ""), newline="\n")
    for name in CODE:
        shutil.copytree(Path("example", name), folder / name)
        for file in (folder / name).rglob("*.go"):
            text = file.read_text().replace(f"{FRAMEWORK}/example", "library.test")
            file.write_text(text, newline="\n")
    # So nothing is taken but what this repository takes too.
    shutil.copyfile("go.sum", folder / "go.sum")
    (folder / ".golangci.yaml").write_text(shown("yaml", "exhaustive"), newline="\n")


def try_go(folder: Path, version: str, tell: Tell, must: Must) -> None:
    """Take the framework in Go, compile the components, and see that our checks look at them."""
    write_go(folder)
    must("go", "mod", "init", "library.test")
    # The version is out only after this.
    from_here = f"-replace={FRAMEWORK}={ROOT.as_posix()}"
    must("go", "mod", "edit", f"-require={FRAMEWORK}@v{version}", from_here)
    for line in shown("bash", "-tool=").splitlines()[1:]:
        must(*line.split())
    must("mise", "run", "gen")
    must("mise", "exec", "--", "buf", "generate", "--template", JOURNAL)
    must("go", "mod", "tidy")
    # It compiles the tests too.
    must("go", "vet", "./...")

    otel = "go.opentelemetry.io/otel"
    sends = (f"{otel}/sdk", f"{otel}/exporters", "google.golang.org/grpc/")
    for name, does in {"./library/...": True, "./loans/...": False}.items():
        taken = tell("go", "list", "-deps", "-test", name).stdout.split()
        if does != any(package.startswith(sends) for package in taken):
            sys.exit(f"an application as the README has it: whether {name} sends to a collector")

    must("mise", "run", "lint:borders")
    crossed = folder / "loans/go/loans/takes.go"
    crossed.write_text('package loans\n\nimport _ "library.test/books/go/books"\n', newline="\n")
    done = tell("mise", "run", "lint:borders")
    if done.returncode == 0 or "loans takes library.test/books/go/books" not in done.stdout:
        sys.exit(f"an application as the README has it has no borders in Go:\n{done.stdout}")
    crossed.unlink()

    # Another one may run beside it, that of this repository.
    lint = ["golangci-lint", "run", "--allow-parallel-runners", "./loans/go/loans"]
    must(*lint)
    text = (folder / DESK).read_text()
    forgotten = ", booksv1.CopiesServiceTakeCopyProblem_NO_COPY_LEFT:"
    (folder / DESK).write_text(text.replace(forgotten, ":"), newline="\n")
    done = tell(*lint)
    if done.returncode == 0 or "CopiesServiceTakeCopyProblem_NO_COPY_LEFT" not in done.stdout:
        sys.exit(f"an application as the README has it may forget an error:\n{done.stdout}")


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
            ".cache/proto/unisono/auth/v1/auth.proto",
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
        must("cargo", "generate-lockfile", "--offline")
        try_go(folder, version, tell, must)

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
        print("An application as the README has it gets the protos, the skills, our checks and Go")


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
