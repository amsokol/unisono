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

## 0.3.1 - 2026-12-28

### Added

- `neighbours = true` in the settings adds routes for the other programs of the same owner, which lead to every operation, whatever its marks say.

### Internal

- A test compares the versions that `REQUIRED_DEPS.toml` asks for with those that the examples are built with.

## 0.3.0 - 2026-12-28

### Breaking

- Schemas that differ only in their descriptions are one type now, and their other names are aliases of it, so each name still works. For a document that was made of another contract this is much less code, and the logic builds an answer once. What to do: where you implement a trait for two such types, do it once; and name a variant of a `oneOf` after the schema that stays, which is the one with the shortest name.
- A body that may be left out, that has no required member and whose members have defaults, comes to the logic with its defaults when a caller leaves it out, over HTTP and MCP. Before, the logic got `None`, and the defaults were lost in silence. What to do: if `None` had a meaning of its own there, take the defaults out of the contract, or make a member required.
- A refusal over MCP names all values of an enum, and the place of a value that its type cannot hold. For this the written code needs one more crate. What to do: add `serde_path_to_error` to your program, as `REQUIRED_DEPS.toml` says.
- A document whose `info` has an empty `title` or `version` is refused: a client of MCP gets them as those of the server, and got an empty text. What to do: write both into the document.

### Added

- The action `"host-answers"` in `[marks]` hands a mark to the host as `"pass"` does and leaves the `outputSchema` out of the tool, so `Host::call` can answer with something of its own, such as 202 for a call that somebody has to approve first.

### Changed

- A refusal over HTTP names all values of an enum too, in the same words as over MCP, and a value of a wrong type gets the error `type` alone, not `enum` for the same place as well.

### Fixed

- The code compiles without a warning in a private module, with `unreachable_pub` on too, and `cargo fmt` leaves `mod.rs` as it is, whatever the settings.
- A tool takes `5.0` for an integer, as its schema does.
- The methods of the interface have the description of the operation, not only its summary, and no empty lines where the document says nothing. A block of code in a description is no longer run by `cargo test`.
- The code does not compile with a `tools.json` that was changed by hand or cut off, and tools that cannot be read are an error for a client. Before, the list of tools was empty, and nothing said why.

## 0.2.0 - 2026-12-28

### Breaking

- The trait `Host` takes the place of `Guard`, and `Denied` is gone. It has `shows`, which tools a caller finds in the list; `call`, which stands around every call and answers it, itself or by `proceed.run(request)`; and `refuse`, which makes the answer when the arguments are wrong or something panics. What to do: implement `Host` in place of `Guard`. In `call` return a response of your own where `allow` gave `Denied`, else `proceed.run(request).await`; let `shows` ask the same question; let `refuse` give `refusal.into_response()` for the plain form, or the error of your contract. Generate the code anew and add the crates of `REQUIRED_DEPS.toml`: `futures-util` is new, and `tokio` needs the feature `sync`.
- A mark with a list of texts, numbers or flags comes to the program as a list, such as `Option<&'static [&'static str]>`, and no more as a text in JSON. What to do: take out the code that parsed the text. Structures and mixed lists stay a text in JSON.
- Less code for a document with errors that share a status: what reads a `oneOf` is left out where the type stands only in answers, and these types no longer have `Deserialize`. What to do: if your program reads such an answer itself, read it as `serde_json::Value`, or into a type of your own.

### Added

- Refusals can have the form of your contract: `Host::refuse` gets the status, the code and each wrong argument as data, over HTTP and MCP alike.
- One place around every call, over HTTP and MCP, those that are refused included: for a journal, a transaction, or to run the call again with the same arguments. The call comes to its end even when the caller is gone.
- The actions `"destructive"` and `"open-world"` in `[marks]` write the hints `destructiveHint` and `openWorldHint`. An operation without the mark gets `false`, but `DELETE` stays destructive.
- A mark that is a flag or a number can say from where an operation can be called: `x-only-mcp = { true = "mcp" }`.

### Fixed

- A panic in the logic or in the host is answered with 500 without its text. Before, a caller over MCP never got an answer.
- A request with a method that its address does not have is answered with 405 before the host is asked. Before, the host was asked for another operation of that address.

## 0.1.0 - 2026-12-27

### Added

- `openapi-mcp-rust generate` writes a module in Rust from an OpenAPI 3.1 document in JSON: the types, the interface and the HTTP routes of openapi-to-rust, and beside them the tools of MCP, which call the same logic in the same process.
- `openapi-mcp-rust check` tells which files are not what would be written now.
- A `Guard` of the program is asked before each call, the same over HTTP and MCP, and a client sees only the tools that it may call.
- The settings say what is done with each key of the document that begins with `x-`: it can decide where an operation can be called, hide a secret, give a hint, or be handed to the program. One that is not named stops the program.
- The logic gets the defaults of the document and can ask who has called.
- Times have the types of `jiff`, since `chrono` is no longer maintained.
- Nothing of the document is lost in silence: a limit, a default, a type of a body or a name that the code cannot carry stops the program, which tells the place in the document and what to do.
- Ready programs in the releases on GitHub, for Linux and Windows on x64 and arm64 and for macOS on arm64. They need no library that has to be installed, and mise can install them.
- The code works with `jsonschema` 0.67, though openapi-to-rust asks for the older 0.49. The list of crates that it needs names the new one.

### Fixed

- The program can be built on Windows.

### Internal

- `--version` tells the version of the program alone, without that of the library inside it.
