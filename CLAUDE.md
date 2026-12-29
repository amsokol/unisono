# unisono

A framework for programs that are made of components: each is described by a contract, calls the others by theirs, and does not know whether they live in the same program. It is built on Connect RPC and does [nothing again that is there already](ARCHITECTURE.md#what-stays-as-it-is). What it is: [README.md](README.md). How it works and why: [ARCHITECTURE.md](ARCHITECTURE.md). What comes next: [ROADMAP.md](ROADMAP.md). How to work here: this file and [.claude/rules](.claude/rules).

## This repository is public

- **Never write here the name, the contracts or the code of a private program that uses the framework,** nor anything that points to one: in code, tests, documents, records of changes or commit messages. `mise run lint:words` looks for the names that stand in `.private-words`, which git ignores: write yours there.
- **A need of one application becomes a general capability,** described without it, or an extension of that application. If the need and a clean general design disagree, say so and let the owner decide.
- **Examples and tests use the library that lends books,** or another domain made up for them.

## With the owner

- Talk in Russian, in plain text, without dialogs of options. Everything written into the repository is in English.
- Commit and push only when the owner says so.
- A choice marked _Decide_ in ROADMAP.md is the owner's. Bring it with a recommendation before the code that needs it.

## What is outside

Look up the current [specification of MCP](https://modelcontextprotocol.io/specification/latest), of [Connect](https://connectrpc.com/docs/), of [proto](https://protobuf.dev/editions/overview/) and the documents of the crates before you write against them. They are newer than what you remember.

## Documents

- Short, in plain words, and each fact in one place; elsewhere a link.
- A document changes in the same commit as what it describes. What is not built yet is said to be so.
- What agents do wrong with the framework, here or in an application, goes in one line into the [skill](skills) that it belongs to, unless a check can find it: that is better.

## Commands

- `mise run protos`: once after a checkout, so that editors know every name in a contract.
- `mise run gate`: every check, before each commit.
- `cargo test`, `cargo clippy --all-targets`: the quick loop. `cargo test --package library` calls the example from outside.
- `mise run gen`: writes the generated files. `mise run fmt`: formats the code, the contracts and the scripts.
- `mise run change -- -k <kind> -b "<text>"`: records a change.
