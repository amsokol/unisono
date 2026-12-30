# The layout of the repository

- **A folder at the root says what it is for,** not the language or a habit of it, such as `src` or `crates`, and not a word that says nothing, such as `utils`. A new one is the owner's decision, and ARCHITECTURE.md names it in the section "The folders", which the gate checks.
- **What is common to all languages** lies above the folders of the languages: a contract, an option, a test from outside. Code lies in one with the name of its language, `rust/`. Another one comes with its first code, never before. In Go a folder is a package and gives it its name, so each has one of its own in `go/`, such as `mcp/go/connectmcp`.
- **Every file that names dependencies lies at the root:** one Cargo workspace, one module of Go, one `mise.toml`. Every version of a crate stands once, in `[workspace.dependencies]`, and every level of a lint in `[workspace.lints]`; a crate refers to them with `workspace = true`.
- **The order of dependencies:** our own crates first, then the others, each block by the alphabet, in every table of every `Cargo.toml`.
- **Settings of tools** lie at the root, where the tool allows it.
- **A task longer than one command** is a script in Python, `scripts/mise/<task>.py`, with `_` for `:` in the name. A script of the shell is refused: its commands are not the same on Linux, macOS and Windows, and that shows only where it breaks. What several of them do is in `repository.py`, and a package that one needs is named in `pyproject.toml`. `mise.toml` holds the list of tasks with their descriptions.
