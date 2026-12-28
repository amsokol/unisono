# Roadmap

The order in which `openapi-mcp-rust` and `smithy-openapi-marks` were built, before they became a part of the framework. What comes next is in [its roadmap](../ROADMAP.md); what is still open here waits for it. How they work is in [ARCHITECTURE.md](ARCHITECTURE.md).

- **Stages go in order.** One is done when its **Done when** can be shown and its tasks are ticked.
- **A task is ticked in the commit that finishes it.** A task found on the way goes into the stage it blocks.
- **_Decide_ marks a choice of the owner,** made before the code. Then the decision goes into ARCHITECTURE.md.

## 1. The way from Smithy

An extra beside the generator itself. It comes first because the example is written in Smithy.

**Done when** `mise run gen` makes the whole document of the example, and each mark that has no place stops the build with a clear message.

- [x] The tools in mise, the quarantine of dependencies, the gate, and CI that runs the same.
- [x] The example: a library that lends books, with marks for who may call an operation and where, and with secrets.
- [x] `smithy-openapi-marks` writes in what the plugin of Smithy loses, or stops.
- [x] A test for each refusal, and a contract with marks, words and defaults in every place that has them.

## 2. The tools of MCP in Rust

**Done when** the example answers the same over MCP and over HTTP from one process, and only the logic and the check of who comes in are written by hand.

- [x] _Decide:_ how a tool is named after its operation ([How a tool is made](ARCHITECTURE.md#how-a-tool-is-made)).
- [x] _Decide:_ the crates of the example of a host outside the list of licences ([The crates of a host](ARCHITECTURE.md#the-crates-of-a-host)).
- [x] _Decide:_ two errors of one operation with one status that cannot be told apart are refused by `smithy-openapi-marks` ([What the plugin loses](ARCHITECTURE.md#what-the-plugin-loses)).
- [x] _Decide:_ the traits of authentication pass `smithy-openapi-marks`, and the check itself is the host's ([What the plugin loses](ARCHITECTURE.md#what-the-plugin-loses)).
- [x] `openapi-mcp-rust generate` writes beside the code of openapi-to-rust, and `openapi-mcp-rust check` compares.
- [x] It reads only the document and its settings, and knows nothing of Smithy. A test runs it on a document that was written by hand.
- [x] The tools: name, description, schemas, hints, the errors of the contract, and the call to the interface.
- [x] The settings name each mark of the contract and what is done with it: passed on to the host, or deciding where an operation can be called. One that is not named stops the program.
- [x] An operation "only in MCP" is no route, one "only inside" is neither a route nor a tool.
- [x] The host is asked whether a call may go on, with the operation, its marks and the data of the request, before the arguments are checked, and the same over HTTP and MCP.
- [x] The logic knows who has called, over both.
- [x] Defaults are put in before the logic, in nested structures too, until openapi-to-rust does it.
- [x] A secret never shows: not in `Debug`, not in an error.
- [x] The limits are checked over both: a call that breaks one does not reach the logic.
- [x] A test with a client of MCP and with plain HTTP against one process.

## 3. The first releases

**Done when** a tag gives a release, and mise installs the program from it in another repository, ready built, on Linux, macOS and Windows.

How it goes is in [The releases](ARCHITECTURE.md#the-releases).

- [x] `mise run release`: the version and the changelog of one program from the records of changes.
- [x] The workflow, the five files with checksums and attestations, and the rehearsal.
- [x] `openapi-mcp-rust` 0.1.0, and mise installs it in another repository.
- [x] `smithy-openapi-marks` 0.1.0, the same way.
- [x] _Decide:_ mise takes the programs from the releases on GitHub, by tag. crates.io comes [later](#7-cratesio).

## 4. What the use of it shows

**Done when** a real program uses `openapi-mcp-rust` and nothing in it has to be worked around.

- [x] _Decide:_ one trait, `Host`, stands around every call and makes the refusals ([The way of a call](ARCHITECTURE.md#the-way-of-a-call)).
- [x] _Decide:_ the value of a trait becomes the constant of a member, and errors are told apart by it ([What the plugin loses](ARCHITECTURE.md#what-the-plugin-loses)).
- [x] Hints for what is destructive and what reaches outside, flags that say from where an operation can be called, and lists in marks with their type.
- [x] The code that reads a `oneOf` is left out where nothing reads it.
- [x] The defaults of a body reach the logic when the whole body was left out.
- [x] The host can answer an operation with something else than the document says, and a client of MCP takes it.
- [x] Schemas that are the same under several names are one type.
- [x] The code can be a private module of a program with strict lints and settings of its own for rustfmt.
- [x] A refusal names all values of an enum, over HTTP and MCP, and has one error for a value of a wrong type. Over MCP it names the place of a value that its type cannot hold, and `5.0` is taken for an integer.
- [x] The methods of the logic have the descriptions of the operations.
- [x] The code does not compile with a `tools.json` that is not its own, and a document without a title or a version is refused.
- [ ] _Decide:_ several documents in one program share the files that are the same for all of them, and where these live.

## 5. Go

**Done when** the example in Go gives the same answers as the one in Rust to the same calls.

It begins once `openapi-mcp-rust` has been used for a real program, so that what comes up there is mended once.

- [ ] `openapi-mcp-go` over the code of ogen, with the same calls and the same expected answers.
- [ ] The tools of Go in mise and in the gate.

## 6. More of OpenAPI

**Done when** the example of the library, written in OpenAPI 3.0 and in YAML, gives the same tools.

- [ ] Documents in OpenAPI 3.0, and documents in YAML.

## 7. crates.io

**Done when** `cargo install` brings each program from crates.io, and a tag publishes there too.

- [ ] `openapi-mcp-contract`, the library of all programs, and the programs themselves.
