# Architecture

How the framework is made, how it is used, and why it is so. What is built and what comes next is in [ROADMAP.md](ROADMAP.md).

## What stays as it is

1. **Connect RPC is the base.** What it, proto, buf or protovalidate already do, the framework does not do again.
2. **The contract is all that one component knows of another.** Never its code, not even in one program.
3. **MCP is a protocol like the others.** The logic does not know of it. A contract only marks the methods that are made for an agent.
4. **There is one way of a call.** Inside of a program it is the same request as over the network, and all extensions see it.
5. **A promise that nobody keeps stops the program at the start:** an option without an extension that carries it out.
6. **Nothing is opened in silence.** A program names the components that are open, and every address that is not a method is named [below](#the-addresses).
7. **The framework knows no application,** and an application changes nothing in it for an extension of its own.

## A contract

It is proto in edition 2024, with the rules of `buf lint`. The [loans](example/proto/library/loans/v1/loans.proto) of the example are one. What it says beyond proto:

| Option                         | What it says                                               | Who carries it out                    |
| ------------------------------ | ---------------------------------------------------------- | ------------------------------------- |
| `(buf.validate.field)`         | the limits of a field, and that it has to be there         | the framework, with [protovalidate](https://protovalidate.com/) |
| `(unisono.signin.v1.callers)`  | who may call the method; every method says it              | the extension for sign-in             |
| `(unisono.problem.v1.problems)` | the names of its errors, by which a program tells them apart | the framework                         |
| `(unisono.mcp.v1.tool)`        | the method is a tool for an agent                          | [MCP](#mcp)                           |
| your own                       | what your extension needs                                  | your extension                        |

- **A method for neighbours only** stands in a service of its own, and the program does not open that service. This holds in one program only: when the components live in two, the service has to be open, and whoever may call its methods by the contract can do so from outside too.
- **A method for an agent** does a whole task: "lend a book", and not "find the copy", "take it" and "write it down". The more tools there are, the worse an agent chooses, so nothing is a tool unless the contract marks it. The mark protects nothing: a program calls every method that is open, over MCP too.
- **A field keeps the default of the edition,** so it knows whether it was set. A zero is then sent and not left out, and what is not said is not a zero. `UNISONO_PRESENCE`, a rule for `buf lint`, looks after it.
- **A default is told in the comment and set by the logic:** "14, when it is not said".
- **An error has a name when whoever calls does something else because of it:** `NO_COPY_LEFT` means another book, `BOOK_NOT_FOUND` a wrong number. For all others the code of Connect and the text are enough. The code stands in the logic and not in the contract, and what any method may answer, such as `unauthenticated` or `unavailable`, is not declared.
- **A comment above a method** is what an agent reads to know what the tool does.
- **What goes in and out of a method** is a message of the contract itself, not of another one and not one inside of a message. `google.protobuf.Any` stands nowhere in it: nobody could describe or check what comes there.
- **An option counts wherever it stands,** also on a field, a message or an enum that a method uses. When nobody carries it out, the program does not start.
- **Methods do not stream** yet.

### What is made of it

`mise run gen` has buf write all of it, as the `buf.gen.yaml` beside each contract says. It is committed, and a build never generates.

| File                   | What for                                                         | Written by                                   |
| ---------------------- | ---------------------------------------------------------------- | -------------------------------------------- |
| `<name>.openapi.yaml`  | the methods as addresses with JSON, for programs in any language | `protoc-gen-unisono`                         |
| `<name>.mcp.json`      | the tools for an agent, the way `tools/list` of MCP gives them    | `protoc-gen-unisono`                         |
| `<package>.rs`         | Rust: the messages                                               | `protoc-gen-buffa`                           |
| `<package>.….__connect.rs`, `<package>.mod.rs` | Rust: the interface of each service and its client | `protoc-gen-connect-rust`          |
| `<package>.validate.rs` | Rust: the limits of the fields                                  | `protoc-gen-protovalidate-buffa`             |
| `lib.rs`, `contract.rs` | Rust: the crate, and `CONTRACT`, by which a program takes the contract | `protoc-gen-unisono-rust`             |
| `<file>.pb.go`, `<file>.connect.go` | Go: the messages, the interface of each service and its client | `protoc-gen-go`, `protoc-gen-connect-go` |

The code of one language lies in one folder, `generated`, and is one crate in Rust and one package in Go. A contract is one package of proto.

**Messages that several contracts use** are a contract without services. In Rust it is a crate like the others, and the contracts that use it are generated with `extern_path=.common.v1=::common_api` for buffa and for connect-rust.

**buf takes nothing from the Buf Schema Registry,** neither here nor in an application: no `deps`, no `remote`. mise brings the plugins and the protos of others, and [one script](scripts/mise/protos.sh) puts these where buf finds them.

## A component

It is the logic behind one or more services: a type with the interface that connect-rust has written from the contract, such as [the desk](example/loans/rust/src/lib.rs) where books are lent.

- **It calls a neighbour** with the client that connect-rust has written, `books.client(CopiesServiceClient::new)`, and does not know where the neighbour is.
- **An error of its own** gets its name with `problem("NO_COPY_LEFT", error)`. It comes as the reason in `google.rpc.ErrorInfo`, the standard detail for it, which programs in any language can read. Both descriptions name the errors of a method, and an agent finds the name in the text of the error.
- **An error of a neighbour** has the name that its contract gives it, `problem::name(&error)`. The logic says what it means for its own caller, as `problem("BOOK_NOT_THERE", error)`. One that it only passes on goes out as "unavailable", as "took too long" or as "internal", in other words: what a neighbour says, its names, details and headers are not for a stranger. The log has its code and its name.
- **What an extension found out,** such as who calls, stands in the extensions of the call: `Caller::of(&call)`.
- **A panic** ends the one call, with an error like any other.
- **A call can stop at any `await`:** when whoever calls hangs up, or its time is over. For the data it is as if the program had crashed there. What must happen as a whole is done in one transaction, or in a task of its own.
- **A task of its own,** `tokio::spawn`, knows nothing of the call that began it: what it asks of a neighbour goes out in nobody's name.

## A program

`Program` takes the contracts of all components and of all their neighbours, and the extensions. Then:

| Function        | What it does                                                                    |
| --------------- | ------------------------------------------------------------------------------- |
| `component`     | puts the extensions and the limits around services                              |
| `nearby`        | the way to a component of this program, through memory                          |
| `at`            | the way to one in another program, over Connect; `.over_mcp()` takes MCP instead |
| `open`          | opens the components that it names, over every protocol, and gives the routes   |
| `serve`         | answers until the program is told to stop, and lets the calls that have begun finish |

Settings are values in code. The framework reads no file and no variable of the environment, not even those that name a proxy. There is one exception: on Linux `SSL_CERT_FILE` and `SSL_CERT_DIR` say where the certificates of the system lie, as they do for other programs.

### The addresses

All of them are at the one address of the program:

| Address                                      | What it is                                                  | Opened by                           |
| -------------------------------------------- | ----------------------------------------------------------- | ----------------------------------- |
| `/<package>.<Service>/<Method>`              | a method, over Connect, gRPC and gRPC-Web                   | `open`                              |
| `/mcp`                                       | the same methods over MCP                                   | `open`                              |
| `/.well-known/oauth-protected-resource/mcp`  | tells an agent where to sign in (RFC 9728)                  | the application, `routes.merge(sign_in.metadata())` |

## An extension

It is what stands around every call: sign-in, a journal, a limit. It is an [interceptor](https://connectrpc.com/docs/) of Connect with options of its own, an [`Extension`](library/rust/src/extension.rs):

| Function         | What it does                                                                         |
| ---------------- | ------------------------------------------------------------------------------------ |
| `options`        | names the options that it carries out                                                |
| `check`          | looks at each method at the start, and can refuse it                                 |
| `send`           | adds headers to a call that goes out to a neighbour                                  |
| `intercept_head`, `intercept_unary` | those of Connect: before a call is read, and around it            |
| `refused`        | hears of a call that an extension further inside has refused before it was read      |

The first extension of a program stands outside of all others. Between the two functions of Connect a call is read, and one that is too large or breaks off there comes to no extension. Three come with the framework, and the [journal](example/journal) belongs to the example:

- **Sign-in** checks a token of OAuth 2 that an issuer of OpenID Connect gave out: its signature, issuer, audience and time. Only RS256 is taken. Every program checks it itself, also a neighbour. A token that is not good never gets in, not even where strangers do. The keys of the issuer are kept for 5 minutes, and for up to an hour when the issuer is not there. Its certificate is checked by the system, or on Linux by the list that the system has: none is built in, so an image of a container has to bring one, such as the package `ca-certificates`. What a caller may do is not its affair.
- **`log::Calls`** writes a line for each call and gives it a number, `traceparent` of W3C Trace Context, which goes along to the neighbours. The log never holds what a call says: rmcp, hyper and others print whole calls when they are asked for details, so `log::start` keeps them quiet at every level.
- **Problems** lets only those names of errors out that the method declares, and adds of which service they are. Every program has it.

## MCP

MCP stands beside the other protocols of Connect, in a package of its own for each language: [`connectrpc-mcp`](mcp/rust) for connect-rust and [`connectmcp`](mcp/go/connectmcp) for connect-go. It needs nothing of the framework but the list of tools that `protoc-gen-unisono` writes, and Connect is not changed for it. The names follow those of Connect, but neither package is an official one:

- **For a server,** `Server` in Rust and `NewHandler` in Go take the services of Connect and answer with those methods as tools that the contract marks. A tool is called as its method is, through the same interceptors, so an answer does not depend on the protocol.
- **What an agent sees** is what the contract marks with `(unisono.mcp.v1.tool)`. A program calls the other methods too: its client names in `_meta` the method that it means.
- **For a client,** `McpTransport` in Rust and `NewTransport` in Go are a transport for a generated client: the client calls a method, and the call goes out as one of a tool.

An error arrives as a text for an agent and whole, with its code and details, for a program. One is different: whoever has to sign in gets the status 401, as MCP asks for. No session is kept, so any copy of the program answers any call. A message has at most 1 MiB in Rust, because reading its JSON can take a hundred times as much memory. What is larger goes over Connect. A page of another site gets nothing: a call that names an `Origin` is refused.

## Several languages

Common to all are the contracts, what the rules of buf say, the two descriptions and [the tests that look from outside](tests/outside). For each language there are the library, the code of the extensions and the package for MCP. Components in one program are in one language; any other pair calls over the network.

**A language is ready when its example passes the same tests:** they start the programs `library`, `books` and `loans` from the folder that `PROGRAMS` names and know nothing of what is inside. They themselves are written in Rust.

## The folders

```text
.cargo/      settings of Cargo: the quarantine of crates
.changes/    a record of each change; CHANGELOG.md is built from them
.claude/     rules for whoever writes the code, person or agent
.github/     a release: the checks on every system, and the archives
buf/         our plugin of buf, in Go: the rules that `buf lint` holds contracts to
example/     a library that lends books: its contracts, two components, an extension of its own, and the programs
extensions/  the code of the extensions that come with the framework
library/     what a program is made with
mcp/         MCP as one more protocol of Connect
proto/       the options of the framework
protoc/      our plugins of protoc, in Go: they write the descriptions, and the code by which Rust takes a contract
scripts/     the tasks of mise that are longer than one command
tests/       the example called from outside, the same for every language, and contracts that are refused
```

Code lies in a folder with the name of its language, such as `rust/`. One for another language comes with its first code. **Every file that names dependencies lies at the root:** `Cargo.toml`, `go.mod` and `mise.toml`. The versions of the actions of GitHub stand in `.github/`, where GitHub reads them.
