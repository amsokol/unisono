# Changelog

Every change of one part of `unisono`, newest first: of the framework in `library/`, of a program of the generator in its own folder, or, in `.changes/repo/`, of the examples, tools, documents and rules of the repository, which have no versions. The file is built from the records in `.changes/`, so it is never edited by hand.

## How to read it

| Kind       | What it means for a user                                                             |
| ---------- | ------------------------------------------------------------------------------------ |
| Breaking   | Something that worked stops working. The entry ends with "What to do: …".            |
| Added      | A new capability.                                                                    |
| Changed    | A capability works differently and stays compatible.                                 |
| Deprecated | It still works and will be removed.                                                  |
| Fixed      | A bug is gone.                                                                       |
| Security   | A weakness is closed.                                                                |
| Internal   | Nothing a user notices: tests, documents, tools.                                     |

## What counts as breaking

- **The command line and the settings file:** a command, a flag, an exit status or a key works differently or is gone.
- **What is written:** the same contract gives a key, a name or a value in another form or place, the code of a host no longer compiles against it, or a caller gets another tool, schema, route, status or error.
- **A contract that was accepted** is now refused.
- **The library:** a component, an extension or a program no longer compiles against it, or two programs of different versions no longer understand each other's calls.

## Versions

[Semantic Versioning](https://semver.org/), and before 1.0.0 the way Cargo reads it: a breaking change raises the minor version, `0.4.2` to `0.5.0`, everything else the patch.

## Unreleased

### Added

- Programs are made of components. Each is described by a contract in Smithy and calls the others by theirs, with the same code whether they live in one program or in several.
- The operations are open over HTTP and as tools of MCP, as the application says. `@only` narrows it for one operation, and one for neighbours is found by nobody outside.
- Extensions stand around every call, received or sent. Sign-in by OAuth 2 and OpenID Connect comes with the framework, and an application adds its own without a change in it.
- `unisono generate` writes the document, the code and the clients of every component from its contract, and `unisono check` fails when they are out of date.

### Internal

- The command `unisono` has a folder of its own, `cli/`, since it is to do more than to write code.
