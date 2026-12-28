# Commits, records of changes and releases

## Every commit records its change

A record goes into the same commit, whatever the commit does:

```bash
mise run change -- -j <changelog> -k <kind> -b "<text>"
```

It writes a file into `.changes/unreleased/` and rebuilds the changelogs with [changie](https://changie.dev). What the kinds mean and what counts as breaking is at the top of each.

- **Changelog:** `framework` for the framework: the library, the files in Smithy, the extensions, `call.md` and the program `unisono`; `rust` for the program `openapi-mcp-rust` and the code it writes; `marks` for the program `smithy-openapi-marks` and what it writes; `repo` for examples, tools, rules and documents. A change in `generator/contract/` goes into the changelog of every program, `-j marks -j rust`, and is `Internal` when no user notices it. A new program is added to `projects` in `.changie.yaml` with its first file.
- **Text:** in English, for a user who has not seen the code: what changed for them, not how. A `Breaking` text says what breaks and ends with `What to do: …`.
- **Two things in one commit** take two records.
- **A CHANGELOG.md is never edited by hand,** but for the one at the root, which only leads to the others. Edit the record and run `mise run changelog`; a conflict in the file is solved the same way.

## Messages

[Conventional Commits](https://www.conventionalcommits.org/): `type(scope): subject`, in English and in the imperative.

- **Type:** `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci`, `chore` or `revert`.
- **Scope:** `framework`, `generator`, `marks` or `rust` for the programs of the generator, `example` or `repo`; none for a change across the repository.
- **Breaking:** `!` before the colon and a footer `BREAKING CHANGE:` that says what breaks and what to do.
- **The message agrees with the record:** `!` with `Breaking`; `feat` with `Added`, `Changed` or `Deprecated`; `fix` with `Fixed` or `Security`; the other types with `Internal`.

## Releases

A release and its tag are the owner's decision: never make one unasked. The framework has none yet. How one of a program of the generator is made is in [ARCHITECTURE.md](../../generator/ARCHITECTURE.md#the-releases).

- **The commit of a version** holds only what `mise run release` changes: `chore(rust): release 0.1.0`. The text of the version is its record.
- **A rehearsal is green** before the tag is made. A tag cannot be used a second time: what is wrong with a release is mended in the next one.
