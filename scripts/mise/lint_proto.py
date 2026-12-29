"""Check the contracts: their form, the rules of buf and our own.

And that nothing here lets buf ask the Buf Schema Registry. Run it as `mise run lint:proto`.
"""

import os
import re
from collections.abc import Iterator

from repository import ROOT, files, report, succeeds

ASKS_THE_REGISTRY = re.compile(r"\s*(-\s*)?(deps|remote|module|git_repo)\s*:")


def problems() -> Iterator[str]:
    """Give all that is wrong."""
    if not succeeds("buf", "lint"):
        yield "buf lint finds fault with the contracts"

    for file in files("*.proto"):
        if not succeeds("buf", "format", "--diff", "--exit-code", file):
            yield f'{file}: buf format -w "{file}" sets it right'
        if 'edition = "2024";' not in file.read_text().splitlines():
            yield f"{file}: a contract is written in edition 2024"

    for file in files("*buf.yaml", "*buf.gen.yaml"):
        for number, line in enumerate(file.read_text().splitlines(), start=1):
            if ASKS_THE_REGISTRY.match(line):
                yield (
                    f"{file}:{number}: {line.strip()}: mise brings what a contract needs, and buf "
                    "nothing: scripts/mise/protos.py"
                )
    for file in files("*buf.lock"):
        yield f"{file} says that buf takes something from the Buf Schema Registry"


if __name__ == "__main__":
    os.chdir(ROOT)
    report(problems())
