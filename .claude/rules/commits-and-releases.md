# Commits, records of changes and releases

## Every commit records its change

A record goes into the same commit, whatever the commit does:

```bash
mise run change -- -k <kind> -b "<text>"
```

It writes a file into `.changes/unreleased/` and rebuilds `CHANGELOG.md` with [changie](https://changie.dev). What the kinds mean and what counts as breaking is at its top.

- **There is one changelog,** at the root, because the whole repository has one version. A text names the part that it is about, such as "MCP for Go". What only examples, tools, rules and documents notice is `Internal`.
- **Text:** in English, for a user who has not seen the code: what changed for them, not how. A `Breaking` text says what breaks and ends with `What to do: …`.
- **Two things in one commit** take two records.
- **`CHANGELOG.md` is never edited by hand.** Edit the record and run `mise run changelog`; a conflict in the file is solved the same way.

## Messages

[Conventional Commits](https://www.conventionalcommits.org/): `type(scope): subject`, in English and in the imperative.

- **Type:** `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci`, `chore` or `revert`.
- **Scope:** `framework`, `mcp`, `example` or `repo`; none for a change across the repository.
- **Breaking:** `!` before the colon and a footer `BREAKING CHANGE:` that says what breaks and what to do.
- **`Review:`** a footer when there was one: `Review: 9 found, 8 fixed, 1 turned down`. What the numbers count says [review-before-commit.md](review-before-commit.md).
- **The message agrees with the record:** `!` with `Breaking`; `feat` with `Added`, `Changed` or `Deprecated`; `fix` with `Fixed` or `Security`; the other types with `Internal`.

## Releases

A release and its tag are the owner's decision: never make one unasked. The whole repository has one version, and the tag is all that gives it: Go writes it into the plugins, and Rust and Go take the code by it.

1. Take the newest versions that the [quarantine](dependency-quarantine.md) lets pass, without being asked: of the crates, with `cargo update`, which leaves `Cargo.toml` as it is, because it says the least that an application needs; of the modules in `go.mod`; of the tools; of the actions of GitHub. They have a commit of their own before that of the release. Its message names what could not be taken, and why.
2. `mise run release -- <version>` makes the changelog and the number in `Cargo.toml`. Without a number the kinds of the records raise the last one. Commit it, and bring it to `main`. What stands under `ignore_only` in `buf.yaml` was meant for this release: the first commit after it takes that out.
3. `gh workflow run release.yml` checks it on every system. When all of it is green, and only then, it sets the tag, `v<version>`, and publishes. Never set the tag by hand: Go keeps a version for ever, also one that was not good. Fetch it afterwards, `git fetch --tags`: `lint:breaking` holds the contracts against the last release that it finds.
4. GitHub gives up on a system when it has no runner for 15 minutes, which happens with macOS. `gh run rerun <run> --failed` asks again for that one only.
5. If something is red, there is no tag, and the number is still free: `git revert` the commit of the release, mend, and begin again.

A release that is out cannot be changed: what is wrong with it is mended by the next one.
