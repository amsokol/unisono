# Roadmap

What comes next, and in which order. How the framework works is in [ARCHITECTURE.md](ARCHITECTURE.md), and what is done in the [changelog](CHANGELOG.md).

## How to go by it

- **The list goes from top to bottom.** The next task is the first one without a tick. "Go on with the list" from the owner means: take it, bring it to its commit on the local `main`, then take the one after it. A push and a release need a word of their own; say when a release is worth it.
- **Go has a list of its own,** [below](#go-all-that-rust-has), by the same rules: "Go on with Go" means that one.
- **Look first whether it is still as the task says.** The code, connect-rust and the specifications go on.
- **_Show first_:** whoever builds on the framework will see it in their code or contract. Show the owner the interface and an example of its use, and write the rest after their yes.
- **_Decide_** is a choice of the owner. Bring it with one recommendation.
- **While one task waits for an answer,** the next one that does not need it is begun.
- **What is found on the way** becomes a task of its own, here, and does not make the one at hand larger. Where it goes in the order, the owner says.
- **A task is ticked in the commit that finishes it.** The commit of a release takes out what is ticked.

## The list

### 1. A stop loses no answer

- [ ] _Decide:_ **over HTTP/2 the caller closes the connection, and not the program.** A program that stops sends its last answer, says with GOAWAY that it was the last, and closes at once. What is still on its way can be lost then, and the caller has the status 200 with a part of the answer. Whoever says how far they have read meets a closed connection, and the system throws the rest away: a slow caller without a proxy got 1.6 of 3 MB. And a proxy drops what it still holds back: behind Envoy 1.40.2, with 100 calls at once and answers of 40 KB, each stop cut off 25 to 84 of them.
  - **Where:** in connect-rust. Its 0.10.0 does not wait for the other side, and neither do its `main`, hyper 1.13.1 and h2 0.4.21, looked at on 2026-12-30. The server of gRPC for Go does, for a second. From outside nothing can be put around a connection, because `connectrpc::axum::serve` takes the listener, and the library has no accept loop of its own.
  - **Proposed:** a time in its `ConnectionConfig`, a second when nobody says another. After GOAWAY the program reads on and throws away what comes, until the other side closes or that time is over. unisono says 5 seconds, and no more than `with_time_to_finish`. HTTP/1.1 stays as it is: it has no GOAWAY, so somebody who only stays connected would hold up every stop. In a trial 12 stops cut off nothing and took no longer. The change lies in a [branch of a fork](https://github.com/amsokol/connect-rust/tree/http2-close-timeout), and connect-rust is asked whether it wants it: [connectrpc/connect-rust#384](https://github.com/connectrpc/connect-rust/issues/384). A pull request follows only if it does, and unisono waits for a release that has it.
  - **Until then** [the proxy stops first](ARCHITECTURE.md#a-program). For a caller without one there is no help.

  **Done when** these pass from outside, over HTTP/2: a call has begun, the program is told to stop, the caller gets the answer and GOAWAY, and the connection stays open until they close it. Then the program ends at once. Whoever never closes holds it up no longer than the time that is set, and a connection over HTTP/1.1 on which nobody says anything does not at all.

### 2. An event has a name for people

- [ ] _Show first:_ **a contract gives an event a title.** MCP has [`title`](https://github.com/modelcontextprotocol/ext-events/blob/main/specification/beta/events/events.mdx) for it, and a client that gets none shows the `name`, such as `order.decided`. We write none.
  - **Look first whether Claude Code shows it at all,** where a person allows a subscription. Seen once, on 2026-12-30, that window had the name of the event, that of the server, a line by Claude itself and the fields with their values. If it does not show a title, this waits until it does.

  **Done when** a person reads the title in that window, and an event without one is described as it is now.

### 3. Nobody forgets the border between components

- [x] **A check finds the crates with logic by itself,** and refuses whoever takes one and is no program: `unisono borders`, in the [README](README.md#how-to-take-it) for an application. Before, a line with `wrappers` in `deny.toml` held the border, one for each such crate, and somebody had to write it. Where it was forgotten, another component took the crate and every check passed.

### 4. A call from a task of its own has an end

- [x] **It ends after the longest time that a call may take,** the second number of `with_time_for_a_call`, 60 seconds when nobody says another: [a component](ARCHITECTURE.md#a-component). Before, it had no time unless its client was given one, and a neighbour in another program that fell silent held the task for ever.

### 5. An agent sees only what is for whoever asks

- [x] **An extension says which tools and events whoever asks gets to see,** `visible_in_mcp` in Rust and `VisibleInMCP` in Go: [an extension](ARCHITECTURE.md#an-extension). Before, everybody got the same list: an agent offered a reader what they may not do and was refused, and the model read descriptions that were of no use to it.

### 6. An extension gives no words of a neighbour on

- [ ] **In Rust an error of a neighbour that `intercept_head` gives on goes out in other words,** as one that the logic gives on does, and the log says which it was. Now whoever calls reads what the neighbour has said to this program, and gets its headers, such as where to sign in. Seen on 2026-12-31 with an extension that asks a neighbour before the call is read. In Go it is so already, and in Rust for `visible_in_mcp`.

  **Done when** an extension asks a neighbour that refuses, and whoever calls hears "internal" and nothing of the neighbour, for a method over each protocol and at the address of MCP. An error of the extension itself goes out as it does now.

### 7. A method that panics is answered over MCP

- [ ] **`connectrpc-mcp` answers "internal" when a service panics,** as `connectmcp` for Go does. Now rmcp loses its task, and whoever asks waits for ever. Seen on 2026-12-31 with a service of the tests. A program of the framework is not touched: it makes an error of a panic itself, next to the logic. What says which tools are shown, `Visible`, is caught already.

  **Done when** a call of a tool whose service panics is answered in time, for an answer, for a task and for an event.

### 8. JSON of many small parts takes no more memory than proto

- [ ] **In Rust a message in JSON is held to the limit of its parts too.** What a program allows, eight times the largest message and at least 32 MiB, holds for proto alone: `decode_json` of connect-rust 0.9.1 takes no limit. Measured on 2026-12-31 with an answer of empty books, 4 MiB of JSON took 150 MiB, for each of the calls that are answered at once. In Go a message is weighed before it is read, in both forms.
  - **Look first whether connect-rust has a limit for it by then.** A codec of our own cannot be given to it.

  **Done when** a call in JSON of many empty parts is refused, `resource_exhausted`, as one in proto is, and [ARCHITECTURE.md](ARCHITECTURE.md#a-program) is right in what it says of such a call.

### 9. All of `tracestate` goes over MCP

- [ ] **In Rust a program that calls over MCP writes every header `tracestate` into the message,** joined with a comma. Now it writes the first one alone, and the server takes that in place of all of them. W3C allows several, and `connectmcp` for Go joins them.

  **Done when** a call with two such headers comes to its method with both, over MCP as over Connect.

## Go: all that Rust has

A program, its components and the extensions, in Go. So far Go has the two descriptions, the messages and clients that the plugins of others write, [what our own writes of a contract](ARCHITECTURE.md#what-is-made-of-it), [MCP for connect-go](mcp/go/connectmcp), [a program](ARCHITECTURE.md#a-program-in-go) with its components, its extensions, sign-in and the chain of calls, and what an application needs to take all of it: the check of the borders, the skills and the README. Its programs work together with those in Rust. What is left is to see it on every system, with the next release.

**It is done when** a component in Go calls one in Rust and is called by it, and the example in Go passes the [tests from outside](tests/outside) as they are.

- **It goes by the rules above,** from Go 1 to Go 11.
- **[ARCHITECTURE.md](ARCHITECTURE.md) is the measure.** What it says of a program holds for Go too. Where Go cannot do it, the owner hears of it before the code, and it is said there.
- **Each test in [example/library/rust/tests](example/library/rust/tests) and in the crates gets its like in Go,** in the stage that brings what it looks at, or a word on why Go needs none.
- **Nothing is shown first here.** An application takes each stage as soon as it is committed, from the folder or by the commit, and what it finds out there changes the interface. So each commit leaves something that an application can build with, and its message says what is new and what has changed for it.
- **What is said below of Go and its modules** was tried or read in their code on 2026-12-30: Go 1.27.5, connect-go 2.2.0, go-sdk 1.9.1, protobuf 1.36.12, OpenTelemetry 1.48.0.

**The words are those of Rust,** such as `WithCallsAtOnce`, but what Go or connect-go has already is not made again:

| In Rust | In Go |
| --- | --- |
| `Neighbour`, `.client(…)` | a `*connect.Client`, which the code of every contract takes |
| the `Router` of a component | a function that puts its services into a server, `func(*connect.Server)` |
| the routes of axum | an `*http.ServeMux` |
| `stand_in` | a type with `Unimplemented…Handler` of connect-go inside: it has only the methods that a test needs |
| `knowing(value, work)` | a value in the `context` |
| `told_to_stop` | `signal.NotifyContext` |
| `StartError` | an `error` with the same text |

The logic of the loans, their test, the journal and the program `library` were written so against a library without a body, and pass the compiler and the linter.

### Go 1. How it looks

- [x] **The whole of it was written down before the first code,** so that no stage turns over the one before: a component that calls a neighbour, its test with a stand-in, an extension, and the program `library` of the example. What was decided stands in the tasks below. The numbers of a program are given to `NewProgram` at once, `unisono.WithCallsAtOnce(100)`, so nobody can set one too late, as in Rust after `nearby`.
- [x] **The packages:** `library/go/unisono` and beside it the small `library/go/unisono/contract`, `extensions/sign-in/go/signin`, `extensions/otel/go/telemetry`, and in the example `example/loans/go/loans`. There stays one module, as [the rule](.claude/rules/repository-layout.md) wants it.
- [x] **The licences for modules of Go:** those of `deny.toml` that they need, Apache 2.0 and MIT, and BSD 3-Clause, which protobuf for Go itself has. Three modules have another one and are named in `osv-scanner.toml`.
- [x] **What the changelog says of a part that is not ready:** `Added`, and no change of it is `Breaking` before the README offers it.
- [x] **The gate looks at Go as it looks at Rust:** `deny:go` for vulnerabilities, those of the library of Go too, and for the licences; on Linux the tests run with the race detector.

**Done when** the names are decided, and `mise run gate` fails on a module with a known vulnerability or with another licence.

### Go 2. A contract

- [x] **`protoc-gen-unisono-go` writes `<package>.contract.go`** beside the code of `protoc-gen-go`: `UnisonoContract()`, by which a program takes the contract, and for each method that names errors a type of them. It is a function, because the files of proto are there only after the `init` of the package, and not called `Contract`, because a message may be. All of a contract lies in one package in Go, where Rust has a module for each service, so the other names begin with the service, as those of connect-go do.
- [x] **Of the framework it needs `library/go/unisono/contract` alone,** so whoever takes only the messages and a client gets neither MCP nor protovalidate.
- [x] **The names of the options stand in it.** Without the code of an option Go knows only its number, and a program that does not start has to name the option that nobody carries out. An option whose code is in the program is read by protobuf itself, `proto.GetExtension`.
- [x] **The descriptions for an agent stand in it as a text.** `go:embed` takes nothing from above its folder, and `books.mcp.json` lies there.
- [x] **An error has a type that says which one it is,** to give, `CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(…)`, and to tell apart, `CopiesServiceTakeCopyProblemOf(err)`. A name that the contract does not have has no constant. A `switch` that leaves one out compiles, so the linter `exhaustive` looks after it.
- [x] **The options of the framework have their code in one place,** `library/go/generated`. Go takes each file of proto once: a second one with the same name stops the program at the start.
- [x] **The loans have code in Go too,** and messages that several contracts use are tried, as [ARCHITECTURE.md](ARCHITECTURE.md#what-is-made-of-it) has them, in the [test of the plugin](protoc/protoc-gen-unisono-go/testdata).

**Done when** `gen:check` holds the code of both contracts, and the plugin refuses what that for Rust refuses: a method that streams, an option that it does not know.

### Go 3. A program and its components

- [x] **A program does not start with a promise that nobody keeps:** an option without an extension, wherever it stands; the tools of another contract; a component whose contract it was not given; two methods that would be one tool; an address that cannot be one.
- [x] **A neighbour in the same program is called through memory,** by `connectinprocess` of connect-go, which copies the message and never packs it. By itself it also hands on every value in the `context` of whoever calls, so the neighbour would learn who that is past the sign-in. Only the time and the end of the call may go along. `Nearby` gives the client for it.
- [x] **A neighbour in another program is called over Connect or MCP,** at `http://` alone, by the client that `At` gives, with `OverMCP("/mcp")` for the second. The client is one of our own: that of Go takes a proxy from the environment, and goes wherever an answer sends it.
- [x] **What is open answers over every protocol at one address,** and MCP beside it. `Open` gives an `*http.ServeMux`, and the application puts its own addresses there. What is not there is refused in the way of the protocol that asks, for every service of a contract that the program has. Any other is left to the `ServeMux`: it lets nobody take "/" twice, and the pages of an application need it.
- [x] **Only the errors that the contract names go out by their names.** connect-go makes an `internal` without words of each error of a neighbour. `unavailable` and `deadline_exceeded` have to stay what they are, and the log has the name.
- [x] **A panic ends the one call.** connect-go leaves that to an interceptor. The log says where it was and not with which value.
- [x] **An answer that breaks the contract goes to nobody,** with protovalidate for Go. A rule that is wrong it tells only when it checks a message, also when it has read all of them before. So the start checks an empty one of each kind, the inner ones too, and does not begin: better than Rust, where the first call finds it.
- [x] **A stand-in takes the place of a neighbour in a test.** It needs nothing of the framework, but a test shows that the program holds it to the contract.

**Done when** the books of the example are there in Go, without their orders, which need to know who calls. A component of a test calls them through memory, over Connect and over MCP, and a stand-in in their place. The like of those tests in [start.rs](example/library/rust/tests/start.rs) pass that need none of our extensions; one made for the tests takes the options that come later.

### Go 4. Extensions

- [x] **The interface of an extension** has the steps of Rust: `Options`, `Check`, `Follow`, `FollowOut`, `InterceptHead`, `InterceptUnary`, `Refused` and `Send`. What one finds out it puts into the `context`. `BaseExtension` stands inside of each and does nothing in all of them: with it a step of a wrong form does not compile, and a new step breaks nobody.
- [x] **The framework reads the call,** between `InterceptHead` and `InterceptUnary`. In connect-go the code of the method does it, inside of all interceptors, so one that opens a transaction before the work would open it for a call that has not arrived, or breaks a limit. Tried through memory, over Connect, gRPC-Web, JSON and `GET`.
- [x] **The order is that of the list,** for a call through memory as for one over the network, and at the address of MCP too.
- [x] **Whoever follows a call hears of its end once,** whatever becomes of it: refused before it was read, broken off on its way, stopped, or broken by an extension.
- [x] **What goes out to a neighbour takes along what `Send` finds in the `context`,** also what the code has put there for a piece of work. A test shows it.
- [x] **`InputCheck` refuses a wrong input at its place in the list.** Whoever sent it reads field by field what is wrong, in no more than about 2 KB.
- [x] **An extension has errors of its own,** without a service, and reads the name of any error, whoever has given it, by `unisono.ProblemName`.
- [x] **`LogCalls` writes a line for each call,** and every line that is written during a call has its number and its method. The number goes along to the neighbours by `traceparent`.
- [x] **The journal of the example** is there in Go, with its own option, and the library knows nothing of it.

**Done when** the like of the tests of extensions in [program.rs](example/library/rust/tests/program.rs) pass, those with `followed` in their names among them.

### Go 5. Sign-in

- [x] **`golang-jwt/jwt` reads a token,** the signature and the claims alone. `go-oidc` brings a set of keys of its own, and ours has to renew them after 5 minutes, use them for up to an hour without the issuer, and ask once for all who wait.
- [x] **A token is checked as in Rust:** RS256 alone, the issuer, the audience, the time; and a stranger is told where to sign in, with the document of RFC 9728.
- [x] **`signin.CallerOf(ctx)` says who calls,** and a neighbour gets the same token. The journal of the example writes them down.
- [x] **A goroutine calls in the name of whoever its `context` names.** In Rust a task of its own calls in nobody's name. What becomes of a `context` that outlives its call [ARCHITECTURE.md](ARCHITECTURE.md#a-program-in-go) says.
- [x] **`OwnToken`:** a program calls in its own name where it says so, with the `context` that `own.During(ctx)` gives, and the token is renewed while the old one holds.
- [x] **An issuer made up for tests** comes in a package of its own, `signintest`.
- [x] **The loans and the orders of the example** are there in Go. They ask who calls.
- [x] **The programs `library`, `books` and `loans` in Go,** and a task in the gate that starts the tests from outside with them, `mise run test:outside`. It leaves out what later stages bring, by name, and the list of these gets shorter with each.

**Done when** [main.rs](tests/outside/main.rs), [protocols.rs](tests/outside/protocols.rs), [tokens.rs](tests/outside/tokens.rs) and [agent.rs](tests/outside/agent.rs) pass with the programs in Go, in all three forms. The tests of the loans alone pass without the code of the books.

### Go 6. The time, the place and the size of a call

- [x] **A call has a place from when it has arrived as a whole until its work is done:** 100 at once, up to 10 seconds of waiting, and none for a neighbour in the same program. Over MCP it has one before its JSON is read, `WithCallsAtOnce` and `WithTimeToWait`.
- [x] **A read ends when nobody waits for it, and a change is carried to its end,** with 30 and 60 seconds, as [a component](ARCHITECTURE.md#a-component) has it. A chain of calls has one time, and a call from outside of any call has the longest. `HungUp(ctx)` tells a change that nobody waits any more.
- [x] **Work that does not look at its `context` keeps its place until it ends by itself.** Whoever calls gets `deadline_exceeded` in time, and a line of the log names the method. The owner decided it on 2026-12-31: Rust breaks work off at an `await`, and nothing in Go stops a goroutine.
- [x] **A call that does not arrive is let go in its time.** `net/http` reads on when the time of a call is over, so the connection is given a time to read.
- [x] **A message has a largest size, and so has what it takes in the memory.** protobuf for Go has no limit for the second: 4 MiB of empty parts took 169 MiB. So a message of more than 16 KiB is weighed before it is read, in proto and in JSON.
- [x] **What no method answers is refused before it is read,** and so is a form that a method does not take, in the address of every service that the program knows. Any other is the `ServeMux`'s: Go 7.

**Done when** the like of the tests in [program.rs](example/library/rust/tests/program.rs) about times, places, sizes and hanging up pass, and those of a neighbour in memory are the same as those over the network.

### Go 7. The end of a program, its health and its log

- [x] **`Serve` answers over HTTP/1.1 and HTTP/2 without TLS,** lets a connection without a call rest for 100 seconds, and gives the calls that have begun 20 seconds when the program stops. It ends when its `context` does.
- [x] **A stop loses no answer.** `net/http` closes a connection of HTTP/2 a second after GOAWAY, by its code, and whoever reads slowly loses the rest. So the program reads on until they close it, for five seconds altogether, which is what [Rust waits for](#1-a-stop-loses-no-answer). The test that is described there is written here first.
- [x] **What the `ServeMux` refuses is refused before it is read too:** an address that is not there, and a verb that a method does not take, such as `PUT`. `net/http` reads up to 256 KB of it first, to keep the connection. `Serve` has the server, so it can say otherwise.
- [x] **`health`:** whether the program runs, and whether it can work, with one check for all who ask at once.
- [x] **The log stands on `log/slog`:** `NewLogHandler` goes around a handler of it, for text or for JSON, and gives each line the number and the method of the call, which it finds in the `context`: `slog.InfoContext`. A part of it can be made quieter but no library louder. Its parts and lines are those of [the table](ARCHITECTURE.md#the-log), and none holds what a call says.

**Done when** the like of the tests about stopping, resting connections and the log pass.

### Go 8. MCP as in Rust

It is of use at once to whoever takes `connectmcp` without the framework. go-sdk knows neither tasks nor events, but takes methods and answers of others: a tool that answers with a task, and `tasks/get`, were tried.

- [x] **An agent that names a field which is not there** hears which fields there are.
- [x] **Tasks:** an agent hears by itself how long work ends, from `goes_on_in` in the contract. The id of a task is written as in Rust, so a program in one language answers for the task that one in the other has given.
- [x] **Events:** an agent hears by itself what has happened, from `event` in the contract, by asking. An event that is [hidden from whoever asks](ARCHITECTURE.md#an-extension) is not in the list.
- [x] **A message has 1 MiB at most,** when the server does not say another number. go-sdk takes 4, and so did `connectmcp` before. `connectmcp.WithLargestMessage` says another one already, and a program of the framework has 1 MiB.
- [x] **The place in a chain of calls stands in `_meta` too,** written and read.
- [x] **`Refused` of an extension hears of a call that cannot be read,** that is too large or does not arrive. The journal of the example has a line for it as in Rust, where such a call comes to `intercept_unary`: `InterceptUnary` in Go gets a message that has been read. In Go it has one also for a call that found no place, or whose time was over before.

**Done when** [orders.rs](tests/outside/orders.rs) and [events.rs](tests/outside/events.rs) pass with the programs in Go, or, when these are not there yet, the like of the tests in [mcp/rust](mcp/rust) do; and [the table](#what-an-agent-can-use) says no more "in Go not yet".

### Go 9. The chain of calls

- [x] **What others already do was looked at first.** Taken are the SDK of OpenTelemetry, its two exporters over HTTP, though that of the steps brings gRPC along, and `otelslog` for the lines. `otelconnect` 0.12.1 is not: it sees only a call that has come to an interceptor, and none that is refused or breaks off before; the words of an error go into its steps; and it cannot point from a tool to what brought it.
- [x] **The steps and the lines go to one collector,** with the names of the conventions, and a call is one chain through programs in both languages.
- [x] **An extension begins the chain,** with `call.Belongs` and `unisono.WithTrace`; `LogCalls` gives a number only to a call that has none by then. A tool whose message names another chain than its headers do points to the other.
- [x] **Nothing in the environment changes that.** The modules of OpenTelemetry for Go read variables `OTEL_…` by themselves, so all is said that one of them could say otherwise. One adds to what a message says of its program, and nothing keeps that out: it is written anew before the message goes.
- [x] **No call waits for the collector.** What is lost the log counts, and `Finish` sends the last of it for up to 5 seconds.
- [x] **What a call waits for at the issuer is a step,** and a renewal beside the calls is a chain of its own.
- [x] **A collector made up for tests** comes in a package of its own, `telemetrytest`.
- [x] **The extensions see every message to the address of MCP,** whatever its verb, when the program is opened with `Serve`. The `ServeMux` refused all but two by itself, before anybody had signed in, and no step told of it.

**Done when** [telemetry.rs](tests/outside/telemetry.rs) passes with the programs in Go, so nothing is left out any more, and the like of the [tests of the example](example/library/rust/tests/telemetry.rs) pass.

### Go 10. An application in Go

- [x] **`unisono borders` holds the border in Go too.** There the types say who carries out a service, so nothing has to be read as text. An application may have components in both languages.
- [x] **Two checks of [dedo](https://github.com/raveesh-me/dedo) 0.42.0 were looked at,** a framework in Go with nearly the same idea, under Apache 2.0 and archived. Neither is needed. `dedo modules` finds parts that need each other in a circle, and here [it cannot be written](ARCHITECTURE.md#a-program). `dedo vet` finds an error that the code gives and the contract does not name: here such a name does not compile, and one of another method goes out as "internal" with a line in the log, so the first test of it shows it.
- [x] **The skills for Go.** What stands for both languages is said once. What is different in a component lies in a file of its own for each, beside the skill, and an agent reads the one that it needs. An extension has the same steps in both, so it stays one file.
- [x] **The README says how Go is taken,** with the linter `exhaustive` for the errors of a neighbour. `test:application` sets up an application in Go with it, compiles it, and sees that whoever takes the library alone gets of OpenTelemetry the interface, no SDK and no gRPC.
- [x] **`mise run measure` shows how long a call between two components takes in Go,** beside that in Rust.
- [x] **The table [below](#where-proto-gets-in-the-way) says how it is in Go.** Only one of its lines is different there, the rest is about the contract.
- [x] **An agent has tried it.** It had nothing but the README, the skills and a contract that nobody carried out, and its component in Go passed every check, and the tests that it had not seen. The nine places where the documents had said too little to it are mended.

**Done when** an agent that has nothing but the README, the skills and a contract makes a component in Go that passes every check.

### Go 11. Two languages

- [x] **The books in one language and the loans in the other,** both ways round, over Connect and over MCP: the tests from outside run with such a folder too, those of the chain of calls among them.
- [ ] **All of it runs on every system** of a release, and the archives bring the new plugin.
- [x] **README and ARCHITECTURE.md say that Go is ready,** and nowhere stands any more that it has less.

**Done when** the gate and a release are green with it.

## Agents side by side

It is [what the framework is made for](README.md#why-it-is-made), and nobody knows yet whether it succeeds. What helps them is built: names of errors that the compiler knows, stand-ins for neighbours that are not written yet, a check for changes that break callers, skills. The rest can only be seen in an application, so it is not on the list.

- [ ] **The skills are tried,** when several agents write the next components of an application. They are good when an agent that has nothing but them makes a component that passes every check. What goes wrong there comes back into the [skills](skills), or better into a check.
- [ ] **It is measured,** only on the word of the owner, because it costs money. The same task, several components that need each other, is given to several agents at once, with the framework and without it. What counts: which tests that they have not seen pass, what a review finds, how often one breaks the work of another, how long it takes and what it costs. When there is no difference, the framework has missed what it is made for, and that is said here.

## What waits for its case

Nothing here is begun before its case is there, or the owner asks for it.

| What | When |
| --- | --- |
| _Decide:_ how a program proves to its neighbours who it is. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. The [token of its own](ARCHITECTURE.md#an-extension) is one half of it | before an application has a second program |
| TLS to a neighbour, with the certificates that the system trusts. Now only `http://` is taken | a neighbour behind a network that is not trusted |
| _Decide:_ the word for a component that another one calls, now "neighbour". A new word breaks every program, so later is dearer | before a second application |
| In JSON a program in Rust refuses the whole answer when it holds a value of an enum that is newer than the program. In the binary form of proto it does not | a program in Rust that calls another over MCP |
| _Show first:_ a component says in its own words how its long work stands, such as "40 of 212 are done". Now an agent gets only the comment of the state. MCP has room for any text, `statusMessage` of a [task](https://modelcontextprotocol.io/extensions/tasks/overview), and Claude Code [shows it](https://code.claude.com/docs/en/mcp) in `/tasks`; whether the agent itself gets it is not tried. Proposed: an option marks one field of the answer, its text goes there while the work goes on, and without a text the comment does; a field that is no text or has no longest length is refused, and so is a second one | an application in which a person has to see how long work gets on |
| Methods that stream | an application that needs one |
| The two other ways in which MCP delivers [events](https://modelcontextprotocol.io/extensions/events/overview): a stream, and a call to an address of the agent. In a contract each is one more value of `unisono.mcp.v1.Delivery`, and the method that tells what is new stays as it is. The rule for changes that break has to learn then that a way is gone | an agent that does not ask, or for which every 5 seconds is too late |
| Several addresses of MCP in one program, each with the components that the program names for it. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address. Different people need none of it: each sees [what is for them](ARCHITECTURE.md#an-extension) | two components with a tool of the same name, or a person who wants to give an agent only a part of what they may use themselves |
| _Decide:_ rights as an extension. A method names the permission that it needs, the extension asks whoever decides, before the work and by the protocol of [AuthZEN](https://openid.net/specs/authorization-api-1_0.html), and no answer is a refusal. It says too what an agent gets to see, by [`visible_in_mcp`](ARCHITECTURE.md#an-extension). Decided: a method names the permission to call it, and may name another one to see it, in an option of its own. Without that one it is the same name, and the question says whether it is to see or to call, the `action` of AuthZEN, which also answers many questions at once. So most methods name one, and nothing breaks where the second is forgotten. The kinds of callers, the roles and the rules about secrets stay with the application | a second application: with one alone its habits would pass for the standard |
| Sign-in takes other algorithms than RS256 | an issuer that needs one |
| A program says how long it waits for an answer of the issuer. Now it is 3 seconds for each, a number in the code of the sign-in | an issuer that needs longer, or calls that cannot wait so long |
| _Show first:_ the issuer gets `traceparent` with each question, so that its own steps stand in the chain of the call. Now it hears of no chain. This needs a new function of the library: the sign-in does not know the number of its own step, only `unisono-otel` does | an application whose issuer itself sends its steps to the same collector |
| _Show first:_ a program says for whom its [own token](ARCHITECTURE.md#an-extension) is meant and what it may do with it, `resource` of [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707) and `scope`. Now the issuer decides both by the client | an issuer that gives no token that the neighbours take unless it is told |
| The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again | options that others put beside theirs |
| _Decide:_ the crates on crates.io. The tag of git is enough to take them | somebody who cannot take them from git |
| _Decide:_ whether MCP is offered to the projects of Connect | it has proven itself in an application |

## Where proto gets in the way

_Decide:_ whether the contracts are written in Smithy, and one program of ours makes the proto from them. Everything below the proto stays as it is, so this can be done at any time, and now it would be one layer more for the same meaning. The table is what to decide by, when three or four real contracts are written. [How it is kept](.claude/rules/where-proto-hinders.md).

| What the contract wants to say | What proto needs for it | In Smithy | Where |
| --- | --- | --- | --- |
| Several fields have the same limits, such as the number of a book | The limits again at each field. protovalidate can give a rule a name; not tried yet, nor what the descriptions make of it | One type with its limits, used by its name | the example, an application |
| One of these values, and no other | A value zero that means nothing, and at each field a rule that refuses it | An enum has only the values that mean something | the example, an application |
| The field is always there | `(buf.validate.field).required = true` at almost every field of an answer, longer than the field itself. The code in Rust has an `Option` all the same, so the logic says what to do when it is not there, and that never happens. `features.field_presence = LEGACY_REQUIRED` gives plain types, and does not help: with buffa 0.9.2 a field that was not sent is then empty or zero, and no check finds it. In Go only what is made is longer, `proto.String("…")` at each field; what has come is read as it is, `GetTitle()` | `@required`, and code in which the field is always there | the example, an application |
| A list in an option, such as the errors of a method | The whole option again for each item | A list | the example, an application |
| A method tells events: it takes a mark and a limit, and gives the events and the next mark | The names of the fields, `after`, `limit`, `events`, `mark`, `event_id` and `happened_at`, stand in a comment of the option, and our program looks whether they are there | `@paginated` names the fields of the mark, of the limit and of the list, and is refused when they do not fit | the example |
| One method tells how the work of another one stands | The name of the method as a text. proto does not look whether it is there, so our program does | A trait that takes an operation and is refused without it, `@idRef`. Its own `@waitable` says the same of work that goes on | the example |

## What an agent can use

Claude Code is the measure for MCP: what it can take from a server, we want to give, or to know why not. Compared on 2026-12-29 with [its documentation](https://code.claude.com/docs/en/mcp), without what is experimental there, except for events. Whoever changes something here changes the table too.

| What Claude Code takes from a server | Here | When |
| --- | --- | --- |
| Tools with a description and the schemas of input and output | yes | |
| The marks "only reads" and "may be repeated": it makes such calls side by side, and again when a connection breaks | yes, from `idempotency_level` in the contract | |
| Sign-in: the server says where | yes | |
| What the server is about, `instructions`: at the start it sees only this and the names of the tools | yes, from the comment above a service | |
| Long work, [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) | yes, from `goes_on_in` in the contract | |
| What has happened, [events](https://modelcontextprotocol.io/extensions/events/overview): a trial there, switched on with `CLAUDE_CODE_EXPERIMENTAL_MCP_EVENTS=1` | yes, from `event` in the contract, when the agent asks for it | |
| A question to the person in the middle of a call | no | when an application needs it; a task can ask in the same way. An approval on a page is such a question, and not a word on how the work stands: whoever wants it through a task looks first at its state `input_required` and at the [question that opens an address](https://modelcontextprotocol.io/specification/latest/client/elicitation), elicitation in the mode URL. Until then a tool answers with the address at once, and an event tells what the person has decided |
| A tool for which the person is asked every time | no | when an application needs it; an approval on a page of its own is safer |
| Resources by `@`, prompts by `/` | no | not without a real case: methods give the same |
| Skills from the server | no | not planned: when a skill is the same for everybody, Claude Code itself advises a plugin |
| Word that the list of tools has changed | no | when somebody cannot wait for a new right until their agent connects again. The list changes with a new version of the program, and with [what a person gets to see](ARCHITECTURE.md#an-extension). The word needs a stream that stays open, and somebody who tells the program |
