# The generator

The programs that write the code of [unisono](../README.md). Whoever uses the framework needs only [the command `unisono`](../cli), which holds them and [does all of it](../ARCHITECTURE.md#a-component). They work without the framework too, for a service that is described in OpenAPI, and this page is about them.

`openapi-mcp-rust` writes the tools of [MCP](https://modelcontextprotocol.io/) for a service that is described in [OpenAPI](https://www.openapis.org/).

It is not a proxy. A tool calls your code directly, in the same process: there is no second program to run, and no HTTP request between the tool and the service.

```mermaid
flowchart TD
    document["<b>OpenAPI document</b>"]

    document -->|a ready generator| routes
    document -->|openapi-mcp-rust| tools

    subgraph program ["your program, one process"]
        routes["<b>HTTP routes</b><br/>types, an interface"]
        tools["<b>Tools of MCP</b><br/>for AI agents"]
        logic(["<b>Your logic</b><br/>written once"])
        routes ==> logic
        tools ==> logic
    end

    classDef contract fill:#ddf4ff,stroke:#0969da,color:#0a3069
    classDef generated fill:#fff8c5,stroke:#bf8700,color:#4d2d00
    classDef own fill:#dafbe1,stroke:#1a7f37,color:#044f1e
    class document contract
    class routes,tools generated
    class logic own
    style program fill:transparent,stroke:#8c959f,stroke-dasharray:6 4
```

Yellow is generated, green is what you write.

**Status: early.** What was built when is in [ROADMAP.md](ROADMAP.md), how it works and why in [ARCHITECTURE.md](ARCHITECTURE.md). Older releases than those of this repository are in [openapi-mcp-gen](https://github.com/amsokol/openapi-mcp-gen), where the programs come from.

## What you get

[openapi-to-rust](https://crates.io/crates/openapi-to-rust) makes the types, the HTTP routes and the interface of the service. `openapi-mcp-rust` runs it and writes beside its code, from the same document:

- **The tools:** name, description, JSON Schemas, hints, the errors, and the call to the interface.
- **Where an operation can be called:** over both HTTP and MCP, only over one of them, or only from inside the program.
- **One place around every call,** the same over HTTP and MCP: there your program decides who may call what, keeps a journal, opens a transaction, or runs the call again.
- **Refusals in the form of your contract:** what is wrong with the arguments comes to your program as data, and it makes the answer. A panic becomes such an answer too.
- **What openapi-to-rust lacks so far:** defaults that reach the logic, who has called, secrets that never show in `Debug`, one type for schemas that are the same under several names.

Between the document and the code nothing is written by hand. By hand you write the logic, and what your program does around every call.

## Use it

You need Rust and an [OpenAPI 3.1 document in JSON](ARCHITECTURE.md#what-is-not-taken).

1. Install both programs. With [mise](https://mise.jdx.dev/getting-started.html) write this into `mise.toml` and run `mise install`:

   ```toml
   [tool_alias]
   openapi-mcp-rust = "github:amsokol/unisono"

   [tools]
   rust = "latest"
   "cargo:openapi-to-rust" = "0.26.0"

   [tools.openapi-mcp-rust]
   version_prefix = "openapi-mcp-rust-v"
   version = "0.3.1"
   ```

   Without mise take the file for your system from the [releases](https://github.com/amsokol/unisono/releases), and run `cargo install --locked openapi-to-rust@0.26.0`. On macOS fetch the file with `curl`: one that a browser has fetched is held back, since it is not signed.

2. Write `openapi-mcp-rust.toml` beside your `Cargo.toml`. Every key of the document that begins with `x-` has to be named, or the program stops: [what can be done with one](ARCHITECTURE.md#the-settings).

   ```toml
   document = "openapi.json"
   output = "src/api"

   [marks]
   x-allowed-to = "pass"
   x-only = { mcp = "mcp", inside = "inside" }
   x-sensitive = "secret"
   ```

3. Run `openapi-mcp-rust generate`, add the crates that `src/api/REQUIRED_DEPS.toml` lists to your `Cargo.toml`, and commit all of it. In your CI `openapi-mcp-rust check` fails when the code is out of date.

4. Write the logic and the host:

   ```rust
   impl ServerApi for Library {
       async fn get_book(&self, isbn: String) -> GetBookResponse { … }
   }

   impl Host for Desk {
       // Which tools a caller finds in the list.
       async fn shows(&self, operation: &'static Operation, request: &Extensions) -> bool { … }
       // Around every call: `proceed.run(request)` checks the arguments and calls the logic.
       async fn call(&self, operation: &'static Operation, request: Extensions, proceed: Proceed<'_>) -> Response { … }
       // The answer to wrong arguments and to a panic. `refusal.into_response()` is a plain one.
       fn refuse(&self, operation: &'static Operation, refusal: Refusal) -> Response { … }
   }
   ```

5. Serve one or both:

   ```rust
   let service = Service::new(library, desk);
   service.routes() // an axum::Router with the addresses of the document
   service.tools()  // a handler for a server of rmcp, over HTTP or stdio
   ```

   For MCP alone take only `tools()`: without `routes()` no address is open.

The [library that lends books](examples/library/rust) is a whole program: [the logic](examples/library/rust/src/library.rs), [the host](examples/library/rust/src/desk.rs), and [both ways in at one address](examples/library/rust/src/lib.rs).

**Mind the log:** at the level `trace` the crate `rmcp` prints whole requests, and with them the secrets that callers send.

## If your contract is in Smithy

This part is an extra. You do not need it when you write OpenAPI yourself.

[Smithy](https://smithy.io/) makes an OpenAPI document of a contract with its plugin `openapi`. But the plugin drops a part of the contract and says nothing: your own marks, such as who may call an operation, `@readonly`, many descriptions, some defaults. `smithy-openapi-marks` writes them in, or stops and says what has no place. [What the plugin loses](ARCHITECTURE.md#what-the-plugin-loses) has the whole list.

1. Install the program and the Smithy CLI. Add this to `mise.toml`, each line under the heading that is there already, and run `mise install`:

   ```toml
   [tool_alias]
   smithy-openapi-marks = "github:amsokol/unisono"

   [tools]
   smithy = "latest"

   [tools.smithy-openapi-marks]
   version_prefix = "smithy-openapi-marks-v"
   version = "0.2.1"
   ```

2. In `smithy-build.json` name the plugin `openapi` with the [settings that it needs](ARCHITECTURE.md#the-settings-of-smithy).

3. Run `smithy build`.

4. Complete the document:

   ```bash
   smithy-openapi-marks \
     --model build/smithy/server/model/model.json \
     --openapi build/smithy/server/openapi/Library.openapi.json \
     --service 'example.library#Library' \
     --output openapi.json
   ```

   When a trait of yours says the code of an error, such as `@errorCode("BOOK_LENT")`, add `--constant 'example.library#errorCode=code'`: the member `code` gets this one value in the document. By it two errors with one status can be told apart.

To see it work here, install [mise](https://mise.jdx.dev/getting-started.html), activate it in your shell, and run:

```bash
mise install
mise run gen
```

This makes [openapi.json](examples/library/openapi.json) of the [contract of a library](examples/library/model/library.smithy), and the code of the example from it.

## Work on it

`mise run gate` runs every check, `mise tasks` lists the rest. The rules are in [CLAUDE.md](../CLAUDE.md) and [.claude/rules](../.claude/rules), for people as well as for agents. Changes are in the changelogs [of `openapi-mcp-rust`](rust/CHANGELOG.md), [of `smithy-openapi-marks`](marks/CHANGELOG.md) and [of the repository](../.changes/repo/CHANGELOG.md).

## Licence

[Apache 2.0](../LICENSE).
