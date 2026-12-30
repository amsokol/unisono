# Changelog

Every change of unisono, newest first. The whole repository has one version: the library, MCP for Rust and for Go, the extensions, the options and the plugins of protoc and buf. The file is built from the records in `.changes/`, so it is never edited by hand.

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

- **What is written:** the same contract gives another description or other code, so that a program no longer compiles against it, or a caller gets another tool, schema, address or error.
- **An option** of the framework has another number, type or meaning.
- **A contract that was accepted** is now refused.
- **The library:** a component, an extension or a program no longer compiles against it, or two programs of different versions no longer understand each other's calls.

What an entry calls "not ready yet" may change with every version, and no entry says Breaking for it. The [README](README.md) does not offer it.

## Versions

[Semantic Versioning](https://semver.org/), and before 1.0.0 the way Cargo reads it: a breaking change raises the minor version, `0.4.2` to `0.5.0`, everything else the patch.
