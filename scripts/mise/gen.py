"""Write the generated files. Run it as `mise run gen`.

Each buf.gen.yaml says what is made of one contract, and where it goes. All of it lies in folders
with the name generated, and nothing else does. Our own programs for buf have to be built before:
`mise run plugins`.
"""

import os
import shutil
from pathlib import Path

from repository import ROOT, files, run


def generate(into: Path) -> None:
    """Write the files of all contracts into a folder that is laid out as the repository."""
    for template in files("*buf.gen.yaml"):
        for old in list((into / template.parent).rglob("generated")):
            if old.is_dir():
                shutil.rmtree(old)
        run("buf", "generate", "--template", template, "--output", into)


if __name__ == "__main__":
    os.chdir(ROOT)
    generate(Path())
