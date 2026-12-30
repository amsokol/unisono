"""Write the skills as an application gets them, each whole in its folder.

Here they link to the example and to our documents. There a file of the example goes along, with
`.txt` behind its name so that no tool of the application takes it for one of its own, and all else
is named by its address in the version that it belongs to.
It is no task itself: `mise run release:build` and `mise run docs:check` import it.
"""

import re
import shutil
from collections.abc import Iterator
from pathlib import Path


def write_skills(out: Path, version: str) -> Iterator[str]:
    """Write them into a folder, and give each link that leads nowhere in an application."""
    for skill in sorted(Path("skills").iterdir()):
        # Beside them lies the program that puts them into an application.
        if not (skill / "SKILL.md").is_file():
            continue
        if not skill.name.startswith("unisono-"):
            yield f"{skill}: `unisono skills` knows ours by their names, which begin with unisono-"
        text = (skill / "SKILL.md").read_text()
        into = out / skill.name
        into.mkdir(parents=True)
        for file in sorted(set(re.findall(r"\]\(\.\./\.\./(example/[^)]+)\)", text))):
            if not Path(file).is_file():
                yield f"{skill / 'SKILL.md'} links to {file}, which is not there"
                continue
            copy = into / f"{file}.txt"
            copy.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, copy)

        text = re.sub(r"\]\(\.\./\.\./(example/[^)]+)\)", r"](\1.txt)", text)
        text = text.replace("](../../", f"](https://github.com/amsokol/unisono/blob/v{version}/")
        (into / "SKILL.md").write_text(text, newline="\n")
        for number, line in enumerate(text.splitlines(), start=1):
            if re.search(r"\]\(\.\.?/", line):
                yield (
                    f"{skill / 'SKILL.md'}:{number} links to what an application does not have: "
                    f"{line}"
                )
