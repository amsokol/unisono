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

## 0.2.1 - 2026-12-28

### Internal

- The library that both programs stand on knows one more action for marks.
- The library that both programs stand on tells of which part of a file a problem is.
- A message that asks for an issue names the new repository.

## 0.2.0 - 2026-12-28

### Breaking

- Two errors with one status that differ only by a member that can be left out are refused, since an answer without it could be either. What to do: put `@required` on that member, or give each error a constant code with `--constant`.

### Added

- `--constant 'example.library#errorCode=code'` makes the value of a trait the only value, `const`, of a member. Errors with one status that differ only by their code are now taken.
- Errors with one status are taken too when a member that both require is of two enums without a common value.

### Fixed

- `format: password` is taken out of what is no text, such as a structure or a number with `@sensitive`.

## 0.1.0 - 2026-12-28

### Breaking

- Two errors of one operation with the same status and the same members are refused, since nobody who calls over HTTP could tell them apart. What to do: give one of them a status of its own, or a member that the other does not have.

### Added

- The program `smithy-openapi-marks` completes the OpenAPI document that Smithy makes of a contract: it writes in the marks of the contract, `@readonly`, `@idempotent`, `@sensitive`, and the descriptions, titles and defaults that the plugin of Smithy leaves out, or stops and says what has no place.
- Contracts with `@httpBearerAuth`, `@httpBasicAuth` or `@httpApiKeyAuth` are taken. They are held against `security` of the document, and `@optionalAuth`, which the plugin loses, is written into it.
- Ready programs in the releases on GitHub, for Linux and Windows on x64 and arm64 and for macOS on arm64. They need no library that has to be installed, and mise can install them.

### Fixed

- The default of a shape no longer reaches a member that takes it back with `= null`.

### Internal

- `--version` tells the version of the program alone, without that of the library inside it.
