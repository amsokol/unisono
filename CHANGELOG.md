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

## Versions

[Semantic Versioning](https://semver.org/), and before 1.0.0 the way Cargo reads it: a breaking change raises the minor version, `0.4.2` to `0.5.0`, everything else the patch.

## Unreleased

### Internal

- The README says how mise brings the protos for buf in an application, with nothing copied by hand.

## 0.1.0 - 2026-12-28

### Added

- Programs are made of components on Connect RPC. A contract in proto describes each, and a component calls another by the generated client of Connect, with the same logic whether they live in one program or in several.
- MCP is one more protocol: what a program opens answers over Connect, gRPC, gRPC-Web and MCP at one address. `connectrpc-mcp` for Rust and `connectmcp` for Go do it for Connect alone, without the rest of the framework, on the side that answers and on the side that calls.
- Extensions are interceptors of Connect that carry out options of a contract. Sign-in by OAuth 2 and OpenID Connect comes with the framework, and an application adds its own without a change in it.
- A contract names the errors of a method. They come as `google.rpc.ErrorInfo`, stand in both descriptions, and an agent reads the name in the text of the error.
- `protoc-gen-unisono` describes a contract in OpenAPI and as tools of MCP, `protoc-gen-unisono-rust` gives it to a program in Rust, and `buf-plugin-unisono` holds contracts to the rules of the framework.
- An example: a library that lends books, with two components and an extension of its own. Its tests call it from outside over every protocol, as one program and as two.
- Everything has one version. A release brings our plugins of protoc and buf and the protos with our options, in an archive for Linux and Windows on x64 and ARM and for macOS on ARM, which mise installs. The crates and MCP for Go are taken by the tag of git.
- A contract marks with `(unisono.mcp.v1.tool)` the methods that are tools for an agent, and no other method is one. A program calls them all, over MCP too.
- Sign-in checks the certificate of the issuer with what the system trusts, never with a list that is built in, and says why when the issuer cannot be asked.

### Internal

- The gate, the rules, the tools and the documents of the repository. Every file that names dependencies lies at the root, and buf takes nothing from the Buf Schema Registry.
- Go does not look into `target`, where Cargo works at the same time.
- GitHub checks nothing for a commit. It does so for a release, once on each system, and sets the tag only when all of it is green.
- The checks of a release find Go on macOS too.
