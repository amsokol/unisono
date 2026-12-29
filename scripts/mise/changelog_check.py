"""Fail when a change has no record, or CHANGELOG.md is not what the records give.

So it is too when Cargo.toml has another version than the last one there, and when a record is not
whole. A change is that of the working tree, or a commit since origin/main.
Run it as `mise run changelog:check`.
"""

import difflib
import os
import re
import tomllib
from collections.abc import Iterator
from pathlib import Path

from repository import ROOT, output, report

# A record, or the text of a version, which a release makes of the records.
RECORD = re.compile(r"\.changes/(unreleased/[^/]+\.yaml|v?[0-9][^/]*\.md)")
REMEDY = 'mise run change -- -k <kind> -b "<text>"'


def of_the_changelog() -> Iterator[str]:
    """Compare CHANGELOG.md with the records, and Cargo.toml with the last version."""
    given = output("changie", "merge", "--dry-run", "--include-unreleased", "## Unreleased")
    kept = Path("CHANGELOG.md").read_text()
    if given != kept:
        yield "".join(
            difflib.unified_diff(
                kept.splitlines(keepends=True),
                given.splitlines(keepends=True),
                "CHANGELOG.md",
                "what the records give",
            )
        )
        yield "CHANGELOG.md is not what the records give: run mise run changelog"

    released = output("changie", "latest", "--remove-prefix").strip()
    version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
    if version != released:
        yield f"the last version is {released}, and Cargo.toml says {version}"


def of_the_records() -> Iterator[str]:
    """Look into each record: changie checks it when it writes it, not when it was edited since."""
    kinds = re.findall(
        r"^  - label: ([A-Z][a-z]+)$", Path(".changie.yaml").read_text(), re.MULTILINE
    )
    for record in sorted(Path(".changes/unreleased").glob("*.yaml")):
        text = record.read_text()
        found = re.search(r"^kind: (.*)$", text, re.MULTILINE)
        kind = found[1] if found else ""
        if kind not in kinds:
            yield f'{record}: .changie.yaml has no kind "{kind}"'
        # A long text is folded over lines, so the words are looked for without the breaks.
        if kind == "Breaking" and "What to do: " not in " ".join(text.split()) + " ":
            yield f'{record}: a Breaking change ends with "What to do: …"'


def of_the_changes() -> Iterator[str]:
    """Look for a record in the working tree when it has a change, and in each new commit."""
    if output("git", "status", "--porcelain"):
        changed = output("git", "diff", "--name-only", "--diff-filter=d", "HEAD")
        new = output("git", "ls-files", "--others", "--exclude-standard")
        if not has_record(changed + new):
            yield f"the change in the working tree has no record: {REMEDY}"

    for commit in output("git", "rev-list", "--no-merges", "origin/main..HEAD").split():
        changed = output(
            *("git", "diff-tree", "--no-commit-id", "--name-only", "-r", "--root"),
            *("--diff-filter=d", commit),
        )
        if not has_record(changed):
            named = output("git", "log", "-1", '--format=%h "%s"', commit).strip()
            yield f"commit {named} has no record: {REMEDY}"


def has_record(changed: str) -> bool:
    """Tell whether a list of files, one on a line, has a record in it."""
    return any(RECORD.fullmatch(name) for name in changed.splitlines())


def problems() -> Iterator[str]:
    """Give all that is wrong. The records come first: with a bad one changie writes nothing."""
    yield from of_the_records()
    yield from of_the_changelog()
    yield from of_the_changes()


if __name__ == "__main__":
    os.chdir(ROOT)
    report(problems())
