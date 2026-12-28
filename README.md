# unisono

A framework for programs that are made of components. _Unisono_ is Italian for "in unison": many voices, each on its own, that sound as one.

A component is described by a contract: what it takes, what it gives, which limits hold and who may call it. The logic stands behind the contract, and other components call it by the contract alone. Whether they live in the same program or in another one is said when the program starts, and nothing in the code changes.

```mermaid
flowchart LR
    agent(["an agent"]) -->|MCP| loans
    other(["a program"]) -->|HTTP| loans
    subgraph one ["one program, or two"]
        loans["<b>loans</b>"] -->|in memory, or HTTP| books["<b>books</b>"]
    end
```

**Status: early.** It works for Rust and has no release yet. Go and Java come later: [ROADMAP.md](ROADMAP.md).

## What it does

- **Components.** The contract is written in [Smithy](https://smithy.io/), and one command writes the code around the logic from it.
- **Calls between components.** `self.books.take_copy(id).await?` is the same line in both forms.
- **Transport.** HTTP, MCP and the way inside of a program belong to the framework. No component knows which way a call came or goes.
- **Extensions.** What stands around every call and belongs to no component. [Sign-in](extensions/sign-in/sign-in.v1.smithy) by OAuth 2 and OpenID Connect comes with the framework. Your own ones are made the same way, and the framework need not know of them.

## What it does not do

It has no database, no migrations, no jobs, no events and no rights. How a component keeps its data and what it does with a call is its own affair.

It hides no network either: every call of a neighbour can end with "unavailable", and no transaction reaches over two components.

## How it looks

A contract, with a mark of an own extension:

```smithy
/// Lends a book to whoever calls.
@journaled("BOOK_LENT")
@http(method: "POST", uri: "/loans", code: 201)
operation LendBook { input: LendBookInput, output: Loan, errors: [BookNotThere] }
```

The program:

```rust
App::new("library")
    .extension(journal)
    .extension(sign_in)
    .component(books::component())
    .component(loans::component())
```

One program with both components, or one for each:

```bash
library serve --listen 127.0.0.1:8080 …

books serve --listen-to-neighbours 127.0.0.1:9001 …
loans serve --listen 127.0.0.1:8080 --at books=http://127.0.0.1:9001 …
```

All of it is in [example/](example): a library with two components and an extension of its own. To see it work, install [mise](https://mise.jdx.dev/getting-started.html) and run:

```bash
mise install
cargo test --package library
```

The tests start the programs in both forms and call them from outside, over HTTP and as an agent.

## Read on

- [ARCHITECTURE.md](ARCHITECTURE.md): how to write a component and an extension, every setting, and why it is made so.
- [call.md](call.md): how a call travels, the same for every language.
- [cli/](cli): the command `unisono`, all that whoever uses the framework runs.
- [generator/](generator/README.md): the programs that write the code. They can be used without the framework.
- [CLAUDE.md](CLAUDE.md): how to work on it, for people and for agents.

## Licence

[Apache 2.0](LICENSE).
