"""Write the skills as an application gets them, each whole in its folder.

An agent there may have no network, so all that a skill links to comes along, in the folders that it
has here. A file has `.txt` behind its name, so that no tool of the application takes it for one of
its own, and brings what it names, such as a module or a contract that it imports. Of a document
those sections come that the skill links to, cut out of it anew each time. What a section links to
is named by its address in the version that it belongs to, unless it has come along.
It is no task itself: `mise run release:build` and `mise run docs:check` import it.
"""

import re
import shutil
from collections.abc import Iterator
from pathlib import Path

from repository import files


def named_in(file: Path) -> Iterator[Path]:
    """Give the files of ours without which this one leads nowhere, whether they are there or not.

    What is generated is none of them: the skills say that nobody has to read it. Neither is a crate
    that the code uses: a skill links to those that matter.
    """
    text = file.read_text()
    if file.suffix == ".proto":
        for name in re.findall(r'^import (?:\w+ )?"(.+)";', text, re.MULTILINE):
            # One that is not ours, such as those of Google, is not found.
            yield from (ours for ours in files("*.proto") if ours.as_posix().endswith(f"/{name}"))
    if file.suffix == ".rs":
        of_a_crate = file.stem in {"lib", "main"} or file.parent.name in {"benches", "bin", "tests"}
        beside = file.parent if of_a_crate or file.stem == "mod" else file.with_suffix("")
        for name in re.findall(r"^\s*(?:pub(?:\(.+\))? )?mod (\w+);", text, re.MULTILINE):
            folder = beside / name / "mod.rs"
            yield folder if folder.is_file() else beside / f"{name}.rs"
        for name in re.findall(r'\binclude(?:_str|_bytes)?!\("(.+)"\)', text):
            if "generated" not in Path(name).parts:
                yield file.parent / name
        # The programs and the tests of a package use what stands in its library.
        packages = [folder for folder in file.parents if (folder / "Cargo.toml").is_file()]
        if of_a_crate and packages and (library := packages[0] / "src/lib.rs").is_file():
            yield library


def bring(file: Path, along: dict[str, str]) -> Iterator[str]:
    """Take a file along with all that it names, and give what is not there."""
    along[file.as_posix()] = f"{file.as_posix()}.txt"
    for named in named_in(file):
        if not named.is_file():
            yield f"{file} names {named}, which is not there"
        elif named.as_posix() not in along:
            yield from bring(named, along)


def cut(document: str, anchors: set[str]) -> tuple[str, set[str]]:
    """Cut the sections with these anchors out of a document, and give all anchors in them."""
    lines, inside, level, code = [], set(), 0, False
    for line in Path(document).read_text().splitlines():
        code ^= line.startswith("```")
        if not code and (heading := re.fullmatch(r"(#+) (.+)", line)):
            anchor = "#" + re.sub(r"[^\w -]", "", heading[2].lower()).replace(" ", "-")
            if len(heading[1]) <= level:
                level = 0
            if level == 0 and anchor in anchors:
                level = len(heading[1])
            if level:
                inside.add(anchor)
        if level:
            lines.append(line)
    return "\n".join(lines).rstrip() + "\n", inside


def lead(text: str, along: dict[str, str], address: str) -> str:
    """Let each link lead to what has come along, and any other of ours to its address."""
    return re.sub(
        r"\]\((?!https?:|#|\.)([^)]+)\)",
        lambda link: f"]({along.get(link[1], f'{address}/{link[1]}')})",
        text,
    )


def elsewhere(source: Path) -> Iterator[str]:
    """Give each link to what does not come along, such as another skill.

    One to a section of a file beside the skill leads nowhere either: the whole file is read.
    Without an address it is no link, but a call in Go such as `Publisher[*Book]()`.
    """
    for number, line in enumerate(source.read_text().splitlines(), start=1):
        for name in re.findall(r"\]\((?!\.\./\.\./|https?:|#)([^)]+)", line):
            if "/" in name or not (source.parent / name).is_file():
                yield f"{source}:{number} links to what an application does not have: {line}"


def write_skill(skill: Path, into: Path, address: str) -> Iterator[str]:
    """Write one with all that comes along, and give each link that leads nowhere."""
    # Beside the skill lies what an agent reads only for one language.
    texts = {source.name: source.read_text() for source in sorted(skill.glob("*.md"))}
    # What a link names here, and what it names there.
    along = {name: name for name in texts}
    sections: dict[str, set[str]] = {}
    for source, text in texts.items():
        for name, anchor in re.findall(r"\]\(\.\./\.\./([^)#]+)(#[^)]+)?\)", text):
            if not (found := files(name)):
                yield f"{skill / source} links to {name}, which is not there"
            elif name.endswith(".md"):
                sections.setdefault(name, set()).add(anchor)
            else:
                along[name] = name
                for file in found:
                    yield from bring(file, along)
                # A link to a line of a file leads to that of the file that has come.
                along[f"{name}{anchor}"] = f"{along[name]}{anchor}"
    written = {name: text.replace("](../../", "](") for name, text in texts.items()}
    for document, anchors in sections.items():
        part, inside = cut(document, anchors)
        along |= {f"{document}{anchor}": f"{document}{anchor}" for anchor in inside}
        for anchor in sorted(anchors - inside):
            yield f"{skill} links to {document}{anchor}, a section that is not there"
        title = f"# A part of [{document}]({address}/{document}) of unisono"
        written[document] = f"{title}\n\n{part.replace('](#', f']({document}#')}"
    lay_down(into, written, along, address)


def lay_down(into: Path, written: dict[str, str], along: dict[str, str], address: str) -> None:
    """Put what has been written into the folder, beside the files that come as they are."""
    for name, called in along.items():
        if called.endswith(".txt"):
            (into / called).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(name, into / called)
    for name, said in written.items():
        (into / name).write_text(lead(said, along, address), newline="\n")


def write_skills(out: Path, version: str) -> Iterator[str]:
    """Write them into a folder, and give each link that leads nowhere in an application."""
    for skill in sorted(Path("skills").iterdir()):
        # Beside them lies the program that puts them into an application.
        if not (skill / "SKILL.md").is_file():
            continue
        if not skill.name.startswith("unisono-"):
            yield f"{skill}: `unisono skills` knows ours by their names, which begin with unisono-"
        into = out / skill.name
        into.mkdir(parents=True)
        address = f"https://github.com/amsokol/unisono/blob/v{version}"
        yield from write_skill(skill, into, address)
        for source in sorted(skill.glob("*.md")):
            yield from elsewhere(source)
