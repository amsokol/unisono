# unisono

A framework for programs that are made of components. _Unisono_ is Italian for "in unison": many voices, each on its own, that sound as one.

A component is described by a contract in [proto](https://protobuf.dev/): what it takes, what it gives, which limits hold and who may call it. The logic stands behind the contract, and other components call it by the contract alone. Whether they live in the same program or in another one is said when the program starts, and nothing in the logic changes.

```mermaid
flowchart LR
    agent(["an agent"]) -->|MCP| loans
    other(["a program"]) -->|"Connect, gRPC, gRPC-Web"| loans
    subgraph one ["one program, or two"]
        loans["<b>loans</b>"] -->|"in memory, or Connect"| books["<b>books</b>"]
    end
```

**Status: early.** It works for Rust. For Go there is only MCP so far, and the rest comes later: [ROADMAP.md](ROADMAP.md).

## What it is made of

It is built on [Connect RPC](https://connectrpc.com/) and adds only what is missing there:

- **MCP as one more protocol.** A service answers over Connect, gRPC, gRPC-Web and MCP, all at one address. An agent gets as tools those methods that the contract marks for it. It is a package that works with Connect alone, without the rest of the framework: [for connect-rust](mcp/rust) and [for connect-go](mcp/go/connectmcp).
- **Options for contracts,** such as `(unisono.signin.v1.callers)`, and extensions that carry them out. [Sign-in](proto/unisono/signin/v1/sign_in.proto) by OAuth 2 and OpenID Connect comes with the framework. Your own ones are made the same way, and the framework need not know of them.
- **Calls between components.** The generated client of Connect goes through memory in one program and over the network between two, in the name of the same caller.
- **Descriptions.** From the same contract come a document of OpenAPI and a list of tools for MCP.

## What it does not do

It has no database, no migrations, no jobs, no events and no rights. How a component keeps its data and what it does with a call is its own affair.

It hides no network either: every call of a neighbour can end with "unavailable", and no transaction reaches over two components.

## How it looks

A method of a contract, with an option of an extension of the application's own:

```proto
// Lends a book to whoever calls.
rpc LendBook(LendBookRequest) returns (LendBookResponse) {
  option (unisono.signin.v1.callers) = CALLERS_SIGNED_IN;
  option (unisono.mcp.v1.tool) = true;
  option (unisono.problem.v1.problems) = "BOOK_NOT_THERE";
  option (library.journal.v1.journaled) = "BOOK_LENT";
}
```

A program with two components, one of which calls the other:

```rust
let program = Program::new("library", "1.0.0", &contracts, extensions)?;
let books = program.component(shelf.books())?;
let copies = program.component(shelf.copies())?;
let loans = program.component(Desk::new(&program.nearby(&copies)).loans())?;
let open = program.open(&[books, loans])?;
```

When the books live in another program, one line is different: `program.at("http://books.internal:8080".parse()?)?` in place of `program.nearby(&copies)`.

All of it is in [example/](example): a library with two components and an extension of its own. To see it work, install [mise](https://mise.jdx.dev/getting-started.html) and run:

```bash
mise install
cargo test --package library
```

The tests start the programs in every form and call them from outside, over every protocol.

## How to take it

Everything has one version, and the [changelog](CHANGELOG.md) says what is in it.

- **The plugins and the protos with our options** come in an archive for Linux and Windows on x64 and ARM, and for macOS on ARM. [mise](https://mise.jdx.dev/) brings it, and nobody copies a file by hand. This goes into the `mise.toml` of the application once:

  ```toml
  [tools]
  buf = "latest"
  "github:amsokol/unisono" = "<version>"
  "http:protovalidate" = { version = "1.3.0", url = "https://github.com/bufbuild/protovalidate/releases/download/v{{ version }}/protovalidate-{{ version }}.tar.gz" }

  [tasks.protos]
  description = "Put the protos of others into .cache/proto, where buf and editors find them"
  shell = "bash -euc"
  run = '''
  rm -rf .cache/proto
  mkdir -p .cache/proto/buf/validate
  cp -R "$(mise where github:amsokol/unisono)"/proto/* .cache/proto/
  cp "$(mise where http:protovalidate)"/proto/protovalidate/buf/validate/*.proto .cache/proto/buf/validate/
  '''

  [tasks.gen]
  description = "Write the descriptions and the code of the contracts"
  depends = ["protos"]
  run = "buf generate"
  ```

  From then on `mise run gen` does it all. The task `protos` runs by itself before it, because buf reads only what lies in the project. In `buf.yaml` the folder `.cache/proto` is one more of the modules, and git ignores it.

- **The crates** `unisono`, `unisono-sign-in` and `connectrpc-mcp` come by the tag:

  ```toml
  [dependencies]
  unisono = { git = "https://github.com/amsokol/unisono", tag = "v<version>" }
  ```

  The crate of a contract needs others too, in the versions that the framework has: see the [Cargo.toml](example/books/api/rust/Cargo.toml) of the books and the [one at the root](Cargo.toml).

- **MCP for connect-go:** `go get github.com/amsokol/unisono/mcp/go/connectmcp@v<version>`. It checks no limits of protovalidate: an interceptor of your server does that, for every protocol.

What makes the code of a contract, buf and the plugins of others, is in the [mise.toml](mise.toml) here, how they are run in the [buf.gen.yaml](example/books/api/buf.gen.yaml) of the books, and how `buf lint` holds a contract to our rules in the [buf.yaml](buf.yaml). The plugins of buffa and connect-rust are not made for Windows on ARM: there the code of a contract is not written, but all else works.

## Read on

- [ARCHITECTURE.md](ARCHITECTURE.md): how to write a contract, a component and an extension, and why it is made so.
- [CLAUDE.md](CLAUDE.md): how to work on it, for people and for agents.

## Licence

[Apache 2.0](LICENSE).
