# Architecture

How the framework is made, how it is used, and why it is so. What is built and what comes next is in [ROADMAP.md](ROADMAP.md). The rules of a call, which are the same for every language, are in [call.md](call.md).

## What stays as it is

1. **Four things and no more:** components, the calls between them, transport, extensions. What only helps inside of the logic, such as a database, belongs to the application.
2. **The contract is all that one component knows of another.** Never its code, not even in one program.
3. **There is one way of a call.** Inside of a program it is the same request as over the network. A second, quicker way would sooner or later behave in another way.
4. **A promise that nobody keeps stops the program at the start:** a mark without an extension, a neighbour that is nowhere.
5. **The framework knows no application,** and an application changes nothing in it for an extension of its own.

## A component

The [loans](example/loans) of the example are one:

```text
loans.v1.smithy     the contract
component.toml      what is written for it
openapi.json        written: the contract as OpenAPI, which others call it by
rust/src/lib.rs     joins the contract with the logic
rust/src/desk.rs    the logic
rust/src/api/       written: types, the interface of the logic, routes, tools
rust/src/books/     written: the client for the neighbour
```

**One command writes the code:** `unisono generate` does it for every folder with a `component.toml` in and below the one it is given, and `unisono check` fails when something is out of date. What is written is committed, and a build never generates.

```text
contract in Smithy  →  OpenAPI document  →  code
                    ↑                    ↑
      smithy, smithy-openapi-marks    openapi-to-rust, openapi-mcp-rust
```

It needs `smithy` and `openapi-to-rust` installed. The two others are inside of it, and so are the files in Smithy of the framework: nobody copies them.

### The settings

`component.toml`, with paths that begin in its folder:

| Key                  | What it says                                                                                               |
| -------------------- | ---------------------------------------------------------------------------------------------------------- |
| `service`            | The service of the contract, such as `library.loans.v1#Loans`. Every `.smithy` file in the folder belongs to it. |
| `smithy`             | More files in Smithy: the marks of extensions of your own.                                                 |
| `rust.output`        | The folder for the modules: `api`, and one for each component that is called.                              |
| `calls.<name>.contract` | The `openapi.json` of a component that is called. The name is the one that it has in its program.       |
| `calls.<name>.operations` | Which of its operations. Only these are written, with the types that they need.                       |

A key that is not known is refused. The crates that the code needs stand in `REQUIRED_DEPS.toml` beside it.

### The contract

`service Loans with [Component, SignedIn]` takes in the errors that every component has, and sign-in. In `unisono.calls.v1`, [calls.v1.smithy](library/calls.v1.smithy), there are:

- **`@only`:** `"neighbours"`, `"mcp"` or `"http"` says from where alone an operation is called. Neighbours always can. Without the mark it is open to all, as far as the application opens it.
- **`Problem` and `@errorCode`:** the two members of an error, and its name.

`@readonly`, `@idempotent`, `@sensitive` and the limits of Smithy work as they are.

### The logic

It is a type with the interface that was written from the contract, and it does not say HTTP or MCP. For every operation it gives an answer of the contract. What is none, such as a neighbour that gives no answer, goes up with `?`:

```rust
async fn lend_book(&self, wanted: LendBookRequestContent) -> LendBookResponse {
    answer(async {
        let reader = Caller::signed_in()?.id;
        let book = match self.books.take_copy(wanted.book_id).await {
            Err(TakeCopyError::BookNotFound(_)) => return Ok(LendBookResponse::Conflict(…)),
            taken => taken?,
        };
        …
    })
    .await
}
```

- **An error of the neighbour's contract** is a variant with its name. The logic says what it means for its own caller: it is never passed on by itself.
- **Everything else** is `Unavailable`. The caller gets `NEIGHBOUR_UNAVAILABLE`, or `INTERNAL_ERROR` for what is no neighbour's fault, and the log says why.
- **What an extension found out,** such as who calls, is there with `known()`. A task that the logic starts by itself does not have it, and its calls to neighbours are nobody's.
- **A panic** ends the one call and not the program. So a program needs `panic = "unwind"`, which is what Cargo does by itself, and does not compile without.

## An extension

What stands around every call: sign-in, a journal, a limit. It is two things:

- **A file in Smithy** with its marks and its errors.
- **Code that answers for them,** an [`Extension`](library/rust/src/extension.rs) in each language where it is needed.

| Function   | What it does                                                                                               |
| ---------- | ---------------------------------------------------------------------------------------------------------- |
| `marks`    | names the marks that it answers for: `x-journaled` for `@journaled`                                          |
| `read`     | looks at each operation at the start, and can refuse it                                                      |
| `received` | stands around a call that came in: before it, after it, or in its place                                      |
| `sent`     | stands around a call to a neighbour                                                                          |
| `routes`   | addresses of its own beside the operations, such as the document that says where to sign in                  |

The first extension of a program stands outside of all others: a journal before sign-in sees also who was refused. None of them knows how the call travels.

[Sign-in](extensions/sign-in) comes with the framework. The [journal](example/journal) belongs to the example, and neither the framework nor the generator knows of it. A component that takes its mark says `use library.journal.v1#journaled` in the contract and names the file in `component.toml`.

### Sign-in

It checks a token of OAuth 2 that an issuer of OpenID Connect gave out: its signature, issuer, audience and time. Only RS256 is taken.

- **Every program checks it itself,** also a neighbour that gets it from another program. In one program it is checked for each call too, since the way is the same.
- **A stranger** gets in where the contract says `@optionalAuth`. A token that is not good never does.
- **An agent** learns from `/.well-known/oauth-protected-resource/mcp` where to sign in, as MCP asks for.
- **The keys of the issuer** are kept for 5 minutes, and for up to an hour when the issuer is not there.
- **What a caller may do** is not its affair. That is an extension of the application, or its logic.

## A program

`App` takes extensions and components. `Settings` says the rest when it starts: the address for everybody, the one for neighbours, where which neighbour is, and which pages may call MCP from a browser. `open` says whether HTTP, MCP or both are open outside.

**It does not start** when a mark has no extension, a neighbour is nowhere, two components have one name, or two operations one address or one tool. The message says which.

**A call that has begun is finished,** also when its caller is gone or the program is told to stop. **No session is kept,** so any copy of the program answers any call.

**The log** has the number of the call in each line and never what a call says. rmcp, hyper and others print whole calls when they are asked for details, so `log::start` keeps them quiet at every level.

## What a call of a neighbour costs

`mise run cost` measures it, a call without input to logic that does nothing: about 2.5 microseconds inside of a program, and about 14 over HTTP on the same machine. It was a laptop in December 2026, so take the relation and not the numbers. The check of a token, a large body and a real network come on top.

## One contract, several languages

Common to all are the contracts, the files in Smithy, [call.md](call.md), and [the tests that look from outside](tests/outside). For each language there is a library, the code of the extensions, and what the generator writes. Components in one program are in one language; any other pair calls over HTTP.

**A language is ready when its example passes the same tests:** they start the programs `library`, `books` and `loans` from the folder that `PROGRAMS` names and know nothing of what is inside. They themselves are written in Rust.

## The folders

```text
.cargo/      settings of Cargo: the quarantine of crates
.changes/    a record of each change; the changelogs are built from them
.claude/     rules for whoever writes the code, person or agent
.github/     the workflows: the gate, and the releases of the generator
cli/         the command unisono, which has everything written from the contracts
example/     a library that lends books: two components, an extension of its own, and the programs
extensions/  those that come with the framework, each with its file in Smithy and its code
generator/   the programs that write code, with their own documents and examples
library/     what a program is made with: the file in Smithy for calls, and the code for each language
scripts/     the tasks of mise that are longer than one command
tests/       what is held against the example from outside, the same for every language
```

Code lies in a folder with the name of its language, such as `rust/`. One for another language comes with its first code.
