# Architecture

How the framework is made, how it is used, and why it is so. What comes next is in [ROADMAP.md](ROADMAP.md).

## What stays as it is

1. **Connect RPC is the base.** What it, proto, buf or protovalidate already do, the framework does not do again.
2. **The contract is all that one component knows of another.** Never its code, not even in one program.
3. **How two components talk is their own affair.** unisono is the contract, the transports and the extensions. What a message means, which fields it has and what one component does because of another is the protocol of the components, and unisono neither lays it down nor looks at it. HTTP does not say which fields a request has, and [a subscription](#a-component-subscribes-to-another-one) does not say what is in the data.
4. **MCP is a protocol like the others.** The logic does not know of it. A contract only marks the methods that are made for an agent.
5. **There is one way of a call.** Inside of a program it is the same request as over the network, and all extensions see it.
6. **A promise that nobody keeps stops the program at the start:** an option without an extension that carries it out.
7. **Nothing is opened in silence.** A program names the components that are open, and every address that is not a method is named [below](#the-addresses).
8. **The framework knows no application,** and an application changes nothing in it for an extension of its own.

## A contract

It is proto in edition 2024, with the rules of `buf lint`. The [loans](example/loans/api/proto/library/loans/v1/loans.proto) of the example are one. What it says beyond proto:

| Option                         | What it says                                               | Who carries it out                    |
| ------------------------------ | ---------------------------------------------------------- | ------------------------------------- |
| `(buf.validate.field)`         | the limits of a field, and that it has to be there         | the extension [`InputCheck`](#the-limits), with [protovalidate](https://protovalidate.com/) |
| `(unisono.auth.v1.callers)`    | who may call the method; every method says it              | the extension [`auth`](#an-extension) |
| `(unisono.authz.v1.to_call)`   | which permission whoever calls the method needs            | the extension [`authz`](#who-may-do-what) |
| `(unisono.authz.v1.to_see)`    | which one whoever is to find the method in a list of MCP needs | the extension [`authz`](#who-may-do-what) |
| `(unisono.problem.v1.problems)` | the names of its errors, by which a program tells them apart | the framework                         |
| `(unisono.mcp.v1.tool)`        | the method is a tool for an agent                          | [MCP](#mcp)                           |
| `(unisono.mcp.v1.goes_on_in)`  | the work goes on after the answer, and which method tells how it stands | [MCP](#mcp)              |
| `(unisono.mcp.v1.goes_on)`     | at this value of an enum the work goes on                  | [MCP](#mcp)                           |
| `(unisono.mcp.v1.event)`       | the method tells an event that an agent can subscribe to   | [MCP](#mcp)                           |
| your own                       | what your extension needs                                  | your extension                        |

- **A method for neighbours only** stands in a service of its own, and the program does not open that service. This holds in one program only: when the components live in two, the service has to be open, and whoever may call its methods by the contract can do so from outside too.
- **A method for an agent** does a whole task: "lend a book", and not "find the copy", "take it" and "write it down". The more tools there are, the worse an agent chooses, so nothing is a tool unless the contract marks it. The mark protects nothing: a program calls every method that is open, over MCP too.
- **Work that takes longer than a call** goes on after the answer, and how a component does that with the others, it decides itself. Only a method that is marked for agents has a form for it, two methods, as in the [orders](example/books/api/proto/library/books/v1/orders.proto) of the example: `OrderBook` begins it and answers at once, and `GetOrder` tells how it stands. The component keeps the work, so it is there after a restart when the component wants it to be. The contract says that the two belong together: `goes_on_in` at the first method names the second one, and `goes_on` marks the states in which the work goes on. Both are tools and have the same fields in their answers, and the number and the state are `required` there. What does not fit is refused when the files are written.
- **What an agent wants to hear of although it has not begun it** is told by a method, as `ListOrderDecisions` of the same example does: what has happened since a mark, for whoever asks. `event` gives it a name. [The option](proto/unisono/mcp/v1/tool.proto) says which fields such a method has, and by which an agent chooses what it hears of. What does not fit is refused when the files are written. In which ways an event is delivered the contract does not say, for that is the affair of the server.
- **The form of such a method, as that of `goes_on`, is what MCP demands,** and it holds only for a method that the contract marks for MCP. No other method has to look so.
- **A field keeps the default of the edition,** so it knows whether it was set. A zero is then sent and not left out, and what is not said is not a zero. `UNISONO_PRESENCE`, a rule for `buf lint`, looks after it.
- **A default is told in the comment and set by the logic:** "14, when it is not said".
- **An error has a name when whoever calls does something else because of it:** `NO_COPY_LEFT` means another book, `BOOK_NOT_FOUND` a wrong number. For all others the code of Connect and the text are enough. The code stands in the logic and not in the contract, and what any method may answer, such as `unauthenticated` or `unavailable`, is not declared.
- **A comment above a method** is what an agent reads to know what the tool does. The one above a service it gets before that, as the instructions of the server: many agents see at first nothing but them and the names of the tools, so it says in a sentence or two what the service is about.
- **What goes in and out of a method** is a message of the contract itself, not of another one and not one inside of a message. `google.protobuf.Any` stands nowhere in it: nobody could describe or check what comes there.
- **Whatever a caller sends has a longest length:** each text and bytes, each list and map, at any depth. `UNISONO_INPUT_LIMITS`, a rule for `buf lint`, looks after it. A pattern alone is not enough, because nobody can see how long it lets a text be.
- **An option counts wherever it stands,** also on a field, a message or an enum that a method uses. When nobody carries it out, the program does not start.
- **An `import option` that nothing uses any more** has to go. All that buf 1.76 says of it is `got dependency index of 2 but length of imports is 1`, without the name of the file.
- **A method may answer with a stream,** and that is how [another component subscribes](#a-component-subscribes-to-another-one). Its question is none. Such a method is no tool and no event, because MCP has no form for it. Both are refused when the files are written.

### When it changes

Others have written their code against a contract, so what has been released only grows. `buf breaking` holds it against the last release, in the example by [one script](scripts/mise/lint_breaking.py). The rules of buf, `PACKAGE`, see what has gone or has another type. Our own, `UNISONO_BREAKING`, see what buf cannot know:

- an error that the method had, a tool that an agent had and an event that it had are still there;
- whoever could call a method still can, and an agent that found it in a list still does: its permissions have the same names and are about the same. A method that names its first one breaks nobody here, because nobody can see what kept strangers away before;
- a method takes whatever it took: no limit of its input is narrower or new, and no new field has to be there. How two patterns stand to each other, or a pattern and a longest length, nobody can see, so such a change is named too: it _may_ take less. So is the same limit in other words, such as `const` written as `in`;
- what an answer always had, it still has: a field, one of several, a list that is not empty;
- a package has not lost all its messages: buf 1.76 compares them only when one is left.

They do not say that a value in an answer may be longer or larger now, or one that was not there before, and they do not look into the predefined rules that an application has written for protovalidate.

One more error breaks nobody: a `match` without `_` stops compiling, and that is how a caller in the same repository hears of it. To any other caller it is an error without a name that they know.

**One more field, or one more value of an enum, needs no new version.** In answers the two descriptions leave room for it: an enum is a string there, with the values that are known in its description, and other fields are not forbidden. So a client that is made from them goes on working. For an input they stay strict, because whoever calls knows what they send. A message that an input and an answer share is open in both in OpenAPI, which has one schema for it. Three things stay as the contract has them:

- `in` or `const` at an enum in an answer is a promise that nothing else comes, and the descriptions keep it;
- whoever checks answers against the contract themselves refuses with `defined_only` what is newer than their copy of it;
- a component that hands on an enum of a neighbour in an answer of its own is checked in the same way, so it learns the new value first.

To take a value out breaks, as buf says.

**A change that breaks goes into a new version of the package,** `v2` beside `v1`. When it is known that nobody is hurt, `ignore_only` in `buf.yaml` names the rule and the file with the method. There the rule is silent for the whole file, so it goes out again with the next release. A package that is still tried out is called `v1alpha1`, and `ignore_unstable_packages: true` leaves it alone.

### What is made of it

`mise run gen` has buf write all of it, as the `buf.gen.yaml` beside each contract says. It is committed, and a build never generates.

| File                   | What for                                                         | Written by                                   |
| ---------------------- | ---------------------------------------------------------------- | -------------------------------------------- |
| `<name>.openapi.yaml`  | the methods as addresses with JSON, for programs in any language | `protoc-gen-unisono`                         |
| `<name>.mcp.json`      | the tools and the events for an agent, the way `tools/list` and `events/list` of MCP give them, and what their services are about. In which ways an event is delivered the server adds | `protoc-gen-unisono`                         |
| `<package>.rs`         | Rust: the messages                                               | `protoc-gen-buffa`                           |
| `<package>.….__connect.rs`, `<package>.mod.rs` | Rust: the interface of each service and its client | `protoc-gen-connect-rust`          |
| `<package>.validate.rs` | Rust: the limits of the fields                                  | `protoc-gen-protovalidate-buffa`             |
| `lib.rs`, `<package>.contract.rs` | Rust: the crate; `CONTRACT`, by which a program takes the contract; and a module for each service, `copies_service`, with a type for each method and its errors | `protoc-gen-unisono-rust`   |
| `<file>.pb.go`, `<file>.connect.go` | Go: the messages, the interface of each service and its client | `protoc-gen-go`, `protoc-gen-connect-go` |
| `<package>.contract.go` | Go: `UnisonoContract`, by which a program takes the contract; and for each method that names errors a type of them, such as `CopiesServiceTakeCopyProblem` | `protoc-gen-unisono-go` |

**Which folders all this lies in is said by `buf.gen.yaml` alone,** in the `out` of each plugin; the framework knows none. In the example it is `generated`, beside the contract, with a folder for each language. The code of one language is one crate in Rust and one package in Go, which no other contract shares. A contract is one package of proto.

Where the two descriptions go is said for each: `openapi=books.openapi.yaml` and `mcp=books.mcp.json`. Whoever needs one alone names one.

**An application may lay the code out in another way,** such as in a folder for each plugin, with the modules of `protoc-gen-buffa-packaging`. With `packaging=false` our plugin writes no `lib.rs` but the contract alone, and `proto_module=crate::messages` tells it where the messages are. A [test](tests/packaging) does it.

**In Go the package of a contract has `UnisonoContract()`,** by which [a program](#a-program-in-go) takes it. The errors work with connect-go alone too, also when the neighbour is written in Rust: a method gives one by its name, `CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(err)`, and whoever calls it tells it apart, `CopiesServiceTakeCopyProblemOf(err)`. Only the names of the contract have a constant, so another one does not compile; a text in the place of a constant does. So does a `switch` that leaves a name out, and the linter `exhaustive` finds it.

**Messages that several contracts use** are a contract without services. In Rust it is a crate like the others, and the contracts that use it are generated with `extern_path=.common.v1=::common_api` for buffa and for connect-rust. In Go it is a package like the others, and `go_package_prefix` in `buf.gen.yaml` says where it lies.

**The code in Go of our own options** lies in one place for everybody, `library/go/generated`, because Go takes a file of proto once in a program. A contract that has them by `import option` does not need it. One that has them by a plain `import`, as before the edition 2024, says so in its `buf.gen.yaml`, under `managed`: a `go_package_prefix` with `path: unisono` and the value `github.com/amsokol/unisono/library/go/generated`. The limits have a place of their own too, which `disable` leaves as it is: `file_option: go_package` with `path: buf/validate`.

**buf takes nothing from the Buf Schema Registry,** neither here nor in an application: no `deps`, no `remote`. mise brings the plugins and the protos of others, and [one script](scripts/mise/protos.py) puts these where buf finds them.

## A component

It is the logic behind one or more services: a type with the interface that connect-rust has written from the contract, such as [the desk](example/loans/rust/src/lib.rs) where books are lent.

- **It calls a neighbour** with the client that connect-rust has written, `books.client(CopiesServiceClient::new)`, and does not know where the neighbour is. The crate with the logic of a neighbour, and in Go the package, is for the program alone, and neither Cargo nor Go would say so: [`unisono borders`](README.md#how-to-take-it) finds each of them by itself and refuses it to everybody else, also for tests.
- **Its input has been checked** when it arrives, so a field with `required` is there. Rust does not know it: the field is an `Option` all the same.
- **An error of its own** is a variant of the type that the contract has made for the method, `TakeCopy::NO_COPY_LEFT.with(error)`, so a wrong name does not compile. That of another method does, and goes out as "internal", unless it is one of the same service and this method declares the same name. The name comes as the reason in `google.rpc.ErrorInfo`, the standard detail for it, which programs in any language can read. Both descriptions name the errors of a method, the one for OpenAPI as an enumeration too, and an agent finds the name in the text of the error.
- **An error of a neighbour** is told apart by the same type, `TakeCopy::of(&error)`, which also looks whose it is: a service in another contract may have an error of the same name. It is none of them when the neighbour is away or has broken. In a `match` without `_` the compiler tells the caller when the method has one more. The logic says what it means for its own caller, as `LendBook::BOOK_NOT_THERE.with(error)`. One that it only passes on goes out as "unavailable", as "took too long" or as "internal", in other words: what a neighbour says, its names, details and headers are not for a stranger. The log has its code and its name. It is the same with one that an [extension](#an-extension) gives on.
- **It is tested alone,** also when the neighbour is not written yet: `stand_in::<TakeCopy>(|wanted| …)` answers in its place, and a test writes only those methods that it needs. The program holds it to the contract as it will hold the neighbour, so no test passes with an answer that the contract forbids. [Those of the loans](example/loans/rust/tests/loans.rs) do it, and need no code of the books.
- **What an extension found out,** such as who calls, stands in the extensions of the call: `Caller::of(&call)`.
- **A panic** ends the one call, with an error like any other.
- **When whoever calls hangs up,** a method that only reads, `idempotency_level = NO_SIDE_EFFECTS`, stops at its next `await`, and what it holds is let go. Any other is carried to its end: it stops nowhere in the middle, and only its answer goes nowhere. So it is over every protocol. MCP has it so since its [version 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/cancellation); an agent of an older version whose connection breaks has not hung up, and its read goes on. A method that streams its answers ends with whoever listens, whatever it does, so a change is no work for one.
- **The logic learns of it,** `call.extensions().get::<CancellationToken>()`. A change that takes long can stop where it is safe. A read needs it for what does not end with it: a long calculation without an `await`, a thread or a task of its own.
- **Work has an end.** A change gets at least 30 seconds and at most 60, whatever the caller says; a read gets the time that the caller waits, 30 seconds when they do not say it, and at most 60 too. The program can set both numbers. After it the work is broken off at an `await`, and for the data it is as if the program had crashed there. What must happen as a whole is done in one transaction.
- **A chain of calls has one time.** A neighbour gets no more than what is left of the work that needs it, in memory and over every protocol, so no read goes on behind work that has ended. A client that is given less, by `with_default_timeout`, asks for less. A change has its own time also as a neighbour.
- **A task of its own,** `tokio::spawn`, knows nothing of the call that began it: what it asks of a neighbour goes out in nobody's name, and a neighbour that wants to know who calls refuses it, also when the task knows who they were, unless it says that [the program itself](#an-extension) calls. It may go on for as long as it likes, and each call that it makes has the longest time that a call may take, 60 seconds, from the first extension to the end of the answer. So a neighbour that falls silent holds nobody for ever: the call ends with `deadline_exceeded`. The neighbour hears of this time too, so a read may take 60 seconds there and not 30. Whoever needs another time gives it to the client by `with_default_timeout`; a longer one helps only when the program of the neighbour allows as much, by `with_time_for_a_call`.

## A program

`Program` takes the contracts of all components and of all their neighbours, and the extensions. Then:

| Function                   | What it does                                                                    |
| -------------------------- | ------------------------------------------------------------------------------- |
| `with_mcp_at`              | answers MCP at another address than `/mcp`                                      |
| `with_calls_at_once`       | says how many calls it answers at once: 100, when it is not said                |
| `with_time_for_a_call`     | says how long a call may take when its caller names no time, and how long at most: 30 and 60 seconds. The second is also the time of a call from a task of its own |
| `with_time_to_wait`        | says how long a call waits for its place: 10 seconds                             |
| `with_time_to_finish`      | says how long calls, subscribers and streams may still take, together, when the program stops: 20 seconds |
| `with_time_to_rest`        | says how long a connection stays without a call, and how long the head of one may take: 100 seconds |
| `with_largest_message`     | says how large a message may be that the program takes: 4 MiB                   |
| `with_largest_message_over_mcp` | says it for a message of MCP: 1 MiB                                        |
| `with_event_streams`       | says how many agents at once may hear [events](#mcp) over a stream: none, when it is not said, and then an agent can only ask for them |
| `component`                | puts the extensions and the check of the answer around services                 |
| `nearby`                   | the way to a component of this program, through memory                          |
| `at`                       | the way to one in another program, at `http://…` or `https://…`, over Connect; `.over_grpc()` or `.over_mcp("/mcp")` takes another protocol, `.over_http1()` or `.over_http2()` a version of HTTP |
| `publisher`, `subscribe`   | one component publishes data, and another one gets them: [below](#a-component-subscribes-to-another-one) |
| `finish`                   | ends the subscriptions and the streams when all is done that was published: for a test, and for a server of the application's own |
| `open`                     | opens the components that it names, over every protocol, and gives the routes   |
| `serve`                    | answers until the program is told to stop, and lets the calls that have begun finish, and then does what `finish` does. `told_to_stop` listens from the moment it is called, so a program calls it before it prepares itself |

**The numbers below are those of a program that sets none.** All of them are set in the code, before `nearby`, `at`, `subscribe` and `open`: what these give keeps the numbers that the program has at that moment. No time is longer than a year, and zero is never "without an end".

**Whoever answers a contract sees to it that they can bear the calls,** as they see to it that the answers are right: with the places below, with a proxy, or with more programs. No caller holds back for their sake, so there is no setting for how much a program asks of others.

**A call has a place from when it has arrived as a whole until all its work is done,** also when nobody waits for it any more. When all places are taken, the next call waits for up to 10 seconds and is then told to try again later, `unavailable`. The wait is a part of the time that its caller gives it, over MCP too. Whoever hangs up in it has changed nothing. A neighbour in the same program needs no place of its own: its work is a part of the call that asks it.

**A call that has not arrived takes no place, but memory:** up to 4 MiB, over MCP 1 MiB, and its headers up to 1 MiB in Go, 400 KiB in Rust and there 64 KiB over HTTP/2, for up to a minute, and so does one that waits for its place. One of many small parts takes more when it is read. The places of its parts are counted, and beyond eight times as much, and at least 32 MiB, it is refused, in proto as in JSON; the memory for them may be up to twice what is counted. The answer of a neighbour may be as large as a call, over MCP too. A stranger is refused before their call is read, where the method lets none in, and so is a call that nobody answers because of its address, its verb or its form.

**At `https://…` the system says whether the certificate of the neighbour is good:** on Windows and macOS by its functions, on Linux by its list. The framework brings no list, and nothing turns the check off. Where the system has none, as in a container that holds nothing but the program, the program does not start. `SSL_CERT_FILE` and `SSL_CERT_DIR` name another list for Linux, and a program in Go takes them on Windows and macOS too. Set both: of one alone Go takes that of the system besides.

**A neighbour is called over HTTP/1.1, unless the program chooses another version,** at `https://…` too: each call that is on its way has a connection of its own, and none waits for the others. Over HTTP/2, and so over gRPC, calls share one. As soon as there are more of them than the neighbour allows on it, often 100 to 250, a program in Go opens another one, and in Rust they wait. A connection that dies without a word is given up after 25 seconds, over both; when over HTTP/1.1 the question has not arrived either, the call waits until its time is over. One of HTTP/2 that breaks takes all calls on it along: a neighbour may close it when very many of them are given up at once, which over HTTP/1.1 is nobody else's affair. What is chosen holds: nobody agrees on something else, and a neighbour that does not speak it is `unavailable`. When nobody answers at the address within 5 seconds, or the connection with its TLS is not there within 10 to 15, the call ends with `unavailable`, and the log says where and why.

**An answer is compressed when whoever calls asks for it,** with gzip and from 1 KiB on; over MCP none is. A browser asks by itself. A program asks none of its neighbours: for 43 KB of text gzip takes 200 to 300 microseconds in Rust and about 600 in Go, and a network of 1 Gbit/s carries what it saves in 70 to 230. Where the way to a neighbour is slow, or its answers are long lists of like entries, the program asks: `program.at(…)?.with_compressed_answers()?` in Rust, `program.At("http://…", unisono.CompressedAnswers())` in Go.

**How many connections there are is the work of a proxy,** such as Envoy, and so is which of them has to go. A program that strangers can reach has one beside it, each program its own. Alone it ends each call after its time, and lets a connection without a call go after 100 to 200 seconds; an answer that is still on its way then has another minute. It does not keep off whoever opens very many connections: each is an open file, and a system often lets a program have no more than 1024 of them. Nor does it keep off whoever never takes an answer, or sends only a part of what an address of the application's own waits for: they may stay for as long as they like. When the program stops, they hold up its end for up to `with_time_to_finish`, and so does whoever has sent only a part of a call, or has gone from HTTP/2 without a word.

**A stream needs a route and a cluster of its own in Envoy.** By itself Envoy ends an answer after 15 seconds and one that is silent after 5 minutes, so the route of a method that streams has `timeout: 0s` and `idle_timeout: 0s`. And calls that share a connection with a stream wait for whoever reads it slowly, so the route leads to a second cluster with the same address, `max_concurrent_streams: 1` and `connection_keepalive`. `max_stream_duration` at the route gives a stream an end: for whoever wants the [rights](#who-may-do-what) looked at again, and because in Rust nothing else ends one whose listener takes nothing. [Events over a stream](#mcp) come over the address of MCP, and its other calls are ordinary ones: the route for them asks for the header `mcp-method: events/stream` too.

**The proxy has to wait until a call has arrived as a whole.** The program gives a place only to such a call. A proxy that passes on what comes at once, and lets through as many calls as the program has places, gives those places away to whoever sends a part and stops: with 100 of them every other caller waits until their time is over, 30 seconds, and then for the next 100.

**When a program stops, its proxy stops first.** It takes no new calls, brings those that it has to their end, and only then the program is told to stop. The other way round the end of a long answer over HTTP/2 can be lost, because the program closes the connection as soon as it has sent the last one: [ROADMAP.md](ROADMAP.md#1-a-stop-loses-no-answer). Envoy does it with `--drain-strategy immediate`: after a `POST` to `/drain_listeners?inboundonly` at its address for administration, which can be a socket file, wait until `upstream_rq_active` of the cluster of the calls is 0: streams go on until the program ends them. That closes only the listeners with `traffic_direction: INBOUND`, so a way out to neighbours stays open for the calls that still run. A program that starts its proxy itself does this in the future that it gives to `serve` as the stop, and for a few seconds at most: `with_time_to_finish` begins only after it.

**Nothing waits for another to start.** A component starts when its neighbour is not there, and a call then ends with "unavailable", as at any other time. So nobody calls a neighbour while the program is put together, and a check whether it is ready asks only for what is its own, such as its database: if it asked for neighbours, one that is away would take all others with it. What one part needs of another it is given when it is made, so the code itself has the order, and a circle cannot be written.

**Two programs that ask each other can wait for each other:** each answers with its last places the calls that need the other. Components that need each other belong into one program, or one of them does not wait for the answer.

Settings are values in code. The framework reads no file and no variable of the environment, not even those that name a proxy. There is one exception: on Linux `SSL_CERT_FILE` and `SSL_CERT_DIR` say where the certificates of the system lie, as they do for other programs.

### A component subscribes to another one

A subscription is a method that answers with a stream, in one program and between two. unisono adds no rule of its own to it: its name, the fields of its question, who may call it and its limits are those of any method, and nothing looks at what the data mean. A program that others have written calls it with any client of Connect or gRPC.

```proto
rpc WatchReturns(WatchReturnsRequest) returns (stream WatchReturnsResponse);
```

Whoever publishes has a `Publisher`, and the method streams what it gives. Whoever subscribes says it in one line where the program is put together, with the way to the neighbour, `nearby` or `at`: [how both look](skills/unisono-component/SKILL.md#publishing-and-subscribing).

- **Whoever publishes waits for nobody,** hears of no error, and does not know whether anybody listens. One that the program has not made, `Publisher::default()`, in Go the zero `Publisher`, reaches nobody: it is for the test of a component alone. All who listen get the same message and no copy, so in Go nobody changes it afterwards.
- **While a stream lasts, nothing is missing in it.** 10 000 messages may wait for each who listens. Whoever is slower than that gets those that wait, and then the end with an error, `resource_exhausted`. They are counted and not weighed: 10 000 of 1 KB are 10 MB, and of 4 MB 40 GB, so what is large is published by its number.
- **Nothing is kept.** What is published while nobody listens is gone, also between the end of one stream and the next. What must not be lost belongs into a database. Whoever has to know how things stand gets it from the method, which begins to listen first and then sends that before the rest.
- **A subscriber gets one message after the other,** in the order in which they were published, in nobody's name, and has as much time for one as a call at most. An error, a panic or the end of that time is a line in the log, and then the next message comes. Nothing is tried again. Where a neighbour wants to know who calls, a subscriber calls in the name of the program.
- **A stream that the method ends by itself is over,** such as one that watches an order until it is decided. Whatever else ends it, the subscriber asks again after about a second, for as long as the program runs. A program that stops ends its streams with `unavailable`, and a connection that has died without a word is given up after about 25 seconds.
- **In one program `subscribe` comes back when it listens,** with the error when the method refuses. For one in another program it does not wait, as [nothing waits for another to start](#a-program); the log says when it is not heard, and when it is again.
- **Every address that the name of the neighbour has is heard,** and looked for every 5 seconds, so a name has to give the copies themselves: in Kubernetes that of a headless service. With `publishNotReadyAddresses: true` there, and 40 seconds until a new copy says that it is ready, its subscribers have found it before its first call. Each copy of a subscriber gets everything.
- **The extensions stand around the beginning of a stream.** Who calls, what they may do and the limits of the question are looked at then, and not again while it lasts. `next` comes back when the stream has begun, with an empty message, so that what an extension holds around the work, such as a transaction, is not held for days. Whoever follows the call hears of the end of the stream.
- **Nobody holds the messages of a stream to the contract:** `required` and the other limits say there only what the author means, because to check them would take as long as all the rest. UTF-8 and the size are held, in one program too: a message that breaks one of them ends the stream with an error.
- **A program answers 1000 streams at once,** each copy of it, and they take no place of the calls. Whoever comes then hears `unavailable`. Subscribers in the same program do not count.
- **A program that stops ends its calls first.** Then its subscribers do what was published in it, also by one of them meanwhile, and whoever listens from outside gets the rest and the end. Whoever takes nothing holds that up for as long as `with_time_to_finish` has it. When it answers at several addresses, the last one that ends does this.

### A program in Go

What is said of a program and a component holds in Go too, and here stands how it looks and where it is different. Programs of both languages work together: the same [tests from outside](tests/outside) run with the books in Rust and the loans in Go, and the other way round.

```go
program, err := unisono.NewProgram("library", version, contracts, extensions, unisono.WithMCPAt("/mcp/library"))
copies, err := program.Component(shelf.Copies)                    // func (s *Shelf) Copies(server *connect.Server)
desk, err := program.Component(NewDesk(program.Nearby(copies)).Loans)
routes, err := program.Open(desk)                                 // an *http.ServeMux
err = program.Serve(ctx, listener, routes)                        // until ctx ends
```

- **A component** is one or more functions that put services into a server of connect-go, such as those of [the books](example/books/go/books/books.go).
- **The way to a neighbour** is a `*connect.Client`, which the code of every contract takes: `program.Nearby(copies)`, `program.At("http://…")`, or `program.At("http://…", unisono.OverMCP("/mcp"))`, and in place of `OverMCP` also `OverGRPC()`, `OverHTTP1()` or `OverHTTP2()`. The errors of a neighbour are told apart as above, and one that the logic only passes on goes out as in Rust.
- **A neighbour in the same program gets the time and the end of the call, and the headers that the logic gives to its client,** as one elsewhere does. Text that is not UTF-8 does not reach it either. Of what the logic keeps in its `context` it learns nothing.
- **A stand-in** is a type with `Unimplemented…Handler` of connect-go inside and only those methods that a test needs. The program holds it to the contract too.
- **[An extension](#an-extension)** is a type with `unisono.BaseExtension` inside and the steps of [`Extension`](library/go/unisono/extension.go) that it needs, which are those of Rust. What one finds out it puts into the `context`, for the logic, for those further inside, and for its own `Send`. An error of its own gets a name by `contract.WithProblem(err, "", "TOO_MANY_CALLS")`, and `unisono.ProblemName(err)` reads that of any error. With the library come `unisono.InputCheck()` and `unisono.LogCalls()`, and the [journal](example/journal/go/journal/journal.go) of the example is there too.
- **What somebody may do** is asked by the package [`authz`](extensions/authz/go/authz/authz.go): `authz.New(authz.Settings{…})`, or `authz.By(authz.CallerAlone, function)`. The tests of an application say with [`authztest`](extensions/authz/go/authztest/authztest.go) who may do what.
- **The sign-in** is an extension in a package of its own, [`auth`](extensions/auth/go/auth/auth.go): `auth.New(auth.Settings{…})` goes into the list, and `routes.Handle(signIn.Metadata())` opens the document that tells an agent where to sign in. It takes the same tokens as in Rust. `auth.CallerOf(ctx)` says who calls. The tests of an application sign in with [`authtest`](extensions/auth/go/authtest/authtest.go), an issuer made up for them.
- **A neighbour is called in the name of whoever the `context` names,** also from a goroutine that the logic has begun; in Rust a task of its own calls in nobody's name. When the call is over, its `context` is cancelled, and no call goes out with it any more. Work that goes on takes `context.WithoutCancel(ctx)`: it calls in the name of the same person for as long as their token holds, or, with `own.During(…)` around it, in that of the program.
- **A program calls in its own name** with the `context` that `own.During(ctx)` gives, where `own` is an `auth.NewOwnToken(issuer, client, secret)`. All else is [as in Rust](#an-extension).
- **The framework reads a call, between `InterceptHead` and `InterceptUnary`.** connect-go does it in the code of the method, inside of all interceptors, and one that opens a transaction would open it there for a call that has not arrived. Those that have let such a call pass hear of it by `Refused`, and so they do of one that is too large or cannot be read; in Rust that step hears only of one whose [many small parts](#a-program) take too much.
- **How many calls it answers at once, how long one may take and how large it may be** is [as in Rust](#a-program), with the same numbers. An application sets others for `NewProgram`: `WithCallsAtOnce`, `WithTimeForACall`, `WithTimeToWait`, `WithLargestMessage`, `WithLargestMessageOverMCP`, `WithEventStreams`, `WithTimeToFinish` and `WithTimeToRest`.
- **When whoever calls hangs up,** the `context` of a method that only reads is cancelled, and so is that of one that streams. That of any other is not: its work is carried to its end, and `<-unisono.HungUp(ctx)` tells it that nobody waits any more.
- **Work ends in its time only when it looks at its `context`,** and so does an extension. Go stops no goroutine, where Rust breaks it off at an `await`. Whoever calls hears `deadline_exceeded` in time all the same. But the work that goes on keeps its place, and the log names its method: a hundred of them, and the program answers nobody. A subscriber that does not look at it gets no other message for as long. Whoever listens from outside and takes nothing for the longest time of a call loses the connection; in Rust that is the work of the proxy.
- **What an extension does after the work happens always,** because nothing breaks it off. Its `context` may have ended by then, so what has to be written all the same takes `context.WithoutCancel(ctx)`.
- **A rule of a contract that is wrong stops the start.** In Rust the first call finds it.
- **An error that is not of Connect** goes out without its words, as connect-go has it: as `canceled` or `deadline_exceeded` when it is that of a `context`, and else as `unknown`. The log names its types.
- **A panic** ends the one call. One in a goroutine that the logic has begun itself ends the program: Go lets nobody else catch it.
- **A service that is in no contract of the program** is refused by the `ServeMux` with a plain 404, which a client of each protocol reads as "unimplemented". So "/" and "GET /" are free for the pages of the application, but no pattern such as "/{a}/{b}", at which the `ServeMux` panics: it fits the addresses of the program and others.
- **It answers until the `context` of `Serve` ends,** which `signal.NotifyContext` makes of a signal of the system. The calls that have begun do not hear of it, and have the time to finish. The last answer over HTTP/2 is not cut off as [in Rust](ROADMAP.md#1-a-stop-loses-no-answer): the program waits up to five seconds for its caller to take it and to close the connection. Whoever takes the answer of a method for longer than a call may take, 60 seconds, loses the rest of it and the connection.
- **An `http.ResponseWriter` of the application's own** around the routes needs the method `Unwrap`, as [`http.ResponseController`](https://pkg.go.dev/net/http#ResponseController) has it: without it a call that never arrives is not answered, and its connection stays. `Serve` has to get the routes as `Open` has given them, with nothing around them: only then what a `ServeMux` refuses by itself is refused before it is read, and the extensions see each message to the address of MCP, whatever its verb.
- **A server of the application's own** can take the routes too, such as one that listens at several addresses. `server.RegisterOnShutdown(func() { _ = program.Finish(ctx) })` ends the subscriptions and the streams with it. For gRPC without TLS it has to be told to speak HTTP/2: `server.Protocols.SetUnencryptedHTTP2(true)`, and `SetHTTP1(true)` for the others. How long a call may take to arrive, and its answer to be taken, the program says for each, so the `ReadTimeout` and the `WriteTimeout` of the server do not count at its addresses. At the address of MCP its `ServeMux` refuses every verb but `GET` and `POST` by itself, and only with `Serve` do the extensions hear of it.
- **The log** is `slog.Default()`. Its lines have the parts below as `part`, such as `unisono/limits`, for the sign-in `unisono/auth`, for the rights `unisono/authz` and for the way to the collector `unisono/telemetry`, and beside it the method. The handler of a program goes into another one, `slog.New(unisono.NewLogHandler(handler))`: it gives every line that is written with the `context` of a call, `slog.InfoContext(ctx, …)`, its method, and with `LogCalls` its number as `trace`. That handler says by its level which lines it takes, and `unisono.AtMost("unisono/places", unisono.NoLines)` after it takes fewer of one part. What the server of Go itself has to say comes with the part `net/http`. An error of an extension that is not of Connect, or that a neighbour has given it, is treated as one of the logic, in `unisono/problem` too.
- **[The chain of calls](#the-chain-of-calls)** goes to a collector with the package [`telemetry`](extensions/telemetry/go/telemetry/telemetry.go): `telemetry.Start(…)` gives `sends.Calls()` for the list of extensions, `sends.LogHandler(handler)` to put into `NewLogHandler`, and `sends.Finish()` for when `Serve` has ended. The tests of an application see the steps with [`telemetrytest`](extensions/telemetry/go/telemetrytest/telemetrytest.go), a collector made up for them.
- **A step of the logic** is one of OpenTelemetry that is made from the `context`, `ctx, step := trace.SpanFromContext(ctx).TracerProvider().Tracer("library").Start(ctx, "close a key")`, and all that is said of it goes along. Without a collector it costs nothing and goes nowhere. Outside of any call it begins with `sends.TracerProvider()`. `otel.Tracer(…)` makes no step unless the program says `otel.SetTracerProvider(sends.TracerProvider())`.
- **Of a wrong message of more than 16 KiB only the first mistake is named.** Everything that is wrong with one of 4 MB would take more than a gigabyte of memory.

### The log

The library writes a few lines by itself, and none of them holds what a call says. Only [`authz`](#who-may-do-what) names a person, as `caller.id` and `caller.client`, the program that they use, so that one can find out who could not do something, and nothing else of the token is there. The reason that it writes down is in the words of whoever decides, and they know what they were asked. A program that wants fewer names the part, such as `Log::new(…).with_at_most("unisono::places", LevelFilter::OFF)`; in the same way it makes any other library quieter. With the extension `log::Calls`, each line that is written during a call says its number and its method, and while a subscriber works the number and the message, whatever else the log leaves out:

| Part | What it writes |
| --- | --- |
| `unisono::serve` | the program answers, it stops, calls, or subscribers and streams, did not finish in time. Of the application's own addresses it says nothing |
| `unisono::subscribe` | a neighbour is asked at a new address; its name is not found; it is not heard, and why; it is heard again; a subscriber did not do its work; only in Go: its work goes on a second after its time |
| `unisono::places` | a call waits, or a stream is refused, because the program answers as many as it can |
| `unisono/work` | only in Go: work goes on a second after its time, and keeps its place |
| `unisono::limits` | an answer breaks the contract: its fields and the rules; an input cannot be checked, because a rule of the contract is wrong |
| `unisono::problem` | the logic gives on an error of a neighbour, or one that its contract does not declare: the code and the name, and of a neighbour that could not be asked where it is and why; an extension gives on an error of a neighbour. Of a certificate that is not good `rustls_platform_verifier` writes a line besides |
| `unisono::panic` | where the code broke |
| `unisono::health` | why the program is not ready |
| `unisono_auth` | a call without a good token is refused; the keys of the issuer cannot be read; the program gets no token of its own |
| `unisono_authz` | a call is refused, with the permission, who has called and what whoever decides has said of it; a tool or an event is not shown, and to whom, when they have said why; nobody can say who may do it, and who has asked |
| `unisono_telemetry` | the collector does not take what is sent, takes it again, or got more than can be sent; the last of it did not arrive |
| `unisono::log` | the line of each call, and of each message that a subscriber has got, only with the extension `log::Calls` |

That an input was wrong is no line of its own. `log::Calls::new().with_wrong_fields()` adds to the line of the call which fields break which rules, such as `title: string.max_len`, and never what stands in them.

axum, hyper, rmcp and others print whole calls when they are asked for details, so `Log` keeps them quiet at every level, and no setting makes them louder. A program may also start a log of its own.

### The chain of calls

A program that takes the package [`unisono-telemetry`](extensions/telemetry/rust), or [`telemetry`](extensions/telemetry/go/telemetry) in Go, sends to a collector of OpenTelemetry what it does: each call is a step in a chain that goes through all programs, and each line of the log belongs to the step in which it was written. The program names [the one address](#the-addresses) to which both go, and says in whose name. Whoever does not take the package gets none of its dependencies, except that `auth` and `authz` of Go take the interface of OpenTelemetry, by which they make their steps, and nothing that sends them.

- **A step** is a call that the program answers, one that goes out to a neighbour, also in the same program, and a message to the address of MCP, in which the call of the tool is a step again. The names are those of the [conventions for Connect](https://opentelemetry.io/docs/specs/semconv/rpc/connect-rpc/).
- **What a subscriber does with a message begins a chain of its own,** `process library.books.v1.WatchReturnsResponse`, in one program too: a stream has no headers for each message. It has the names of the [conventions for messages](https://opentelemetry.io/docs/specs/semconv/messaging/messaging-spans/).
- **What a call waits for at the issuer of the tokens, or at whoever decides about the rights,** is a step of it too: each question, by its path and with the names of the [conventions for HTTP](https://opentelemetry.io/docs/specs/semconv/http/http-spans/), or `wait for the issuer` while another call asks. A token that is renewed while the old one holds stops no call, so it is a chain of its own. The issuer hears of no chain.
- **A step of the logic** is a span of `tracing` with the field `otel.kind`, `info_span!("close a key", otel.kind = "internal")`, and its fields go along. Any other span stays in the program, because `#[instrument]` writes down the arguments of a function.
- **The lines** are those that the log takes, with the method of their call. The steps go also when the log takes only errors.
- **A step has failed** when the program has broken, and not when there is no such book. For whoever has asked a neighbour, and for a subscriber, every error is one.
- **What a call or an answer says goes nowhere,** nor does a token or what stands in an address behind the `?`. Of the headers only those of the chain go along, `traceparent` and `tracestate`.
- **The chain comes and goes on** by `traceparent` of W3C Trace Context. For a tool it stands in `_meta` of the message too, as MCP has it, because a gateway in between may know nothing of it. When the two name different chains, the tool is in that of its message, and the step points to the other.
- **Whoever begins a chain decides whether it is recorded,** and the header says so to all others. A program without the package gives its calls a number for the log and says that nobody records them: its neighbours send none of these steps.
- **No call waits for the collector.** 4096 steps and as many lines wait for it; what finds no place, or is not taken, is lost. The log says when that begins, and when it is over how much it was.

The extension stands before all others, `telemetry.calls()`, so that what they do and refuse is a part of the step, and `log::Calls` behind it. Something that the program calls past the framework is told where it is in the chain by `unisono_telemetry::current()`, and in Go by the `propagation.TraceContext` of OpenTelemetry. `finish` sends the last of it, for up to 5 seconds, when the program has stopped.

### The addresses

All of them are at the one address of the program:

| Address                                      | What it is                                                  | Opened by                           |
| -------------------------------------------- | ----------------------------------------------------------- | ----------------------------------- |
| `/<package>.<Service>/<Method>`              | a method, over Connect, gRPC and gRPC-Web; one that only reads also with `GET`, as Connect has it | `open`                              |
| `/mcp`, or what `with_mcp_at` says           | the same methods over MCP                                   | `open`                              |
| `/.well-known/oauth-protected-resource/mcp`, with the address of MCP at its end | tells an agent where to sign in (RFC 9728) | the application, `routes.merge(auth.metadata())`, in Go `routes.Handle(signIn.Metadata())` |
| any that the application says, such as `/health/live` and `/health/ready` | whether the program runs, and whether it can work: `{"status":"UP"}`, or 503 and `DOWN`. What it needs for its work, the application checks; however many ask at once, one check is at work | the application, `.route("/health/ready", health::ready(check))`, in Go `routes.Handle("GET /health/ready", unisono.Ready(check))` |

A program itself calls its neighbours, the issuer of the sign-in, whoever decides about the rights when a program takes `authz`, and the collector of OpenTelemetry when it names one: `/v1/traces` and `/v1/logs` there, over `http://`. The issuer names in its document where its keys are and where it gives out tokens, which may be another host; when it is at `https://` itself, these have to be so too. Nothing else that an answer says takes the program anywhere.

## An extension

It is what stands around every call: sign-in, a journal, a limit. It is an [interceptor](https://connectrpc.com/docs/) of Connect with options of its own, an [`Extension`](library/rust/src/extension.rs):

| Function         | What it does                                                                         |
| ---------------- | ------------------------------------------------------------------------------------ |
| `options`        | names the options that it carries out                                                |
| `check`          | looks at each method at the start, and can refuse it                                 |
| `follow`, `follow_out` | stays with a call from its first moment to its last, one that is answered or one that goes out to a neighbour: may give the span in which everything is done, and hears how it ended |
| `follow_delivery` | stays in the same way with what a [subscriber](#a-component-subscribes-to-another-one) does with one message |
| `send`           | adds headers to a call that goes out to a neighbour, and may fetch first what it adds |
| `intercept_head`, `intercept_unary` | those of Connect: before a call is read, and around it. What the first waits for is a part of the time of the call |
| `refused`        | hears of a call that goes no further than its head: an extension further inside has refused it or took too long, there was no place for it, or its many small parts take too much |
| `visible_in_mcp` | says which tools and events of MCP whoever asks gets to see                          |

**The order is that of the list which the program is given,** the same for all methods: the first extension stands outside of all others. What comes before the work and what after it, each decides itself. A contract says nothing of either. An extension that has to stand inside of another, as one that writes into a transaction does, says so in its description, and a test of the application holds it: the program does not know of it. Between the two functions of Connect a call is read and gets its place. One that is too large or breaks off there comes to no interceptor, and only those who follow the call hear of it.

**A call through memory passes the same extensions as one over the network,** in the same order, and a neighbour learns nothing in another way: who calls, it reads from the headers that `send` has written, and checks it itself. So a method that wants a caller to sign in refuses a stranger also when a neighbour asks for them, and such a refusal goes out as "internal": the method that they called should have said in its own contract that they sign in.

**An extension can hand a value to itself at a neighbour in the same program,** in `follow_out`: with `call.nearby`, in Go `call.HandOver`. It saves the neighbour a question whose answer is known already. To another program nothing goes, and there the extension has to find out the same in another way, or the component does something else when it moves. The logic sees nothing of it. Two programs in one process share their memory, so a value that holds for one of them has to say for which.

**What an extension does after the work may not happen:** a read whose caller hangs up is dropped at an `await`, and the rest of `intercept_unary` with it. What has to happen all the same is done by whoever follows the call. It hears of the end once, whatever becomes of the call: answered, refused, broken off, or carried to its end though nobody waits any more.

**What an agent gets to see, the extensions say.** By itself everybody gets the same list, all that the contracts mark. An extension that knows who may do what leaves out what is not for whoever asks: a reader finds no tool for writing off a book, and the model reads no description that is of no use to it. When an agent asks for the list of the tools or of the events, or what the program is about, `visible_in_mcp` of each extension is asked once for the whole list, the first of them first. Each gets what the one before has left, so what one leaves out no other brings back, and one that says nothing of it leaves the list as it is. The comment of a service is told as long as something of the service is seen, and no sentence is cut out of it. When nobody can say it, the agent gets that error and no list.

- **To hide is not to protect.** Whoever knows the name of a tool can call it, and one that names a wrong field hears which there are. The call passes the extensions as ever, and they have to refuse it.
- **To see and to call are two rights.** An account that collects the tools of all programs may see every one and call none. That whoever may call a method also sees it, the extension has to know.
- **Of the extensions of the framework [`authz`](#who-may-do-what) alone leaves something out.** One of the application can do it too: it reads its own option there, the same as in `intercept_head`. The answer may lie with a neighbour, which is asked in the name of whoever asks.
- **A new right shows when the agent asks again.** The list of the tools and what the program tells of itself say that they are for one person and may change at any time, `cacheScope` `private` and `ttlMs` 0; for a list of events MCP has no word for it. Nothing tells an agent that its list has changed, and the program does not promise it. Claude Code asks when it connects.

Six come with the framework, and the [journal](example/journal) belongs to the example. One with a package of its own has one name everywhere, `auth`, `authz` or `telemetry`: the folder, the package in Go, the crate with `unisono-` before it, and its options.

- **`auth`, the sign-in,** is told the whole address under which agents reach MCP, and checks a token of OAuth 2 that an issuer of OpenID Connect gave out: its signature, issuer, audience and time. Only RS256 is taken. Every program checks it itself, also a neighbour. A token that is not good never gets in, not even where strangers do. The keys of the issuer are kept for 5 minutes, and for up to an hour when the issuer is not there. Its certificate is checked by the system, or on Linux by the list that the system has: none is built in, so an image of a container has to bring one, such as the package `ca-certificates`. What a caller may do is not its affair but that of `authz`. The tests of an application sign in with `unisono_auth::test_support`, an issuer made up for them, behind the feature `test_support`.
- **`authz`, the rights,** asks whoever decides whether a caller may do what the contract names: [below](#who-may-do-what). The tests of an application say who may do what with `unisono_authz::test_support`.
- **`InputCheck`** refuses an input that breaks a limit of the contract: [below](#the-limits).
- **`log::Calls`** writes [a line](#the-log) for each call, however it ends, and gives a number to one that brings none. The number goes along to the neighbours. A call that was stopped has `canceled` or `deadline_exceeded`, or `internal` when an extension has broken. At the address of MCP only a message that ends badly has a line: a tool has the one of its method.
- **`telemetry`** sends the steps of the calls and the log to a collector of OpenTelemetry: [above](#the-chain-of-calls). The tests of an application see them with `unisono_telemetry::test_support`, a collector made up for them. An extension of another kind that makes steps itself says in `follow` in which one everything is done; in Go `call.Belongs(ctx)` tells it where the step belongs, and `unisono.WithTrace` makes it the place of all that is done inside.
- **Problems** lets only those names of errors out that the method declares, and adds of which service they are. Every program has it, next to the logic. An error of an extension it does not see: the extension names it by a type of its own with the trait [`Problem`](library/rust/src/problem.rs), and no contract lists it.

**A program calls in its own name where it says so,** and never by itself: else a mistake would give a person the rights of the program. `own.during(async { … })`, with an `OwnToken` of the package for the sign-in, does a piece of work so, such as a job of the night. Whatever calls a neighbour in it takes a token of the program along, which the issuer gives by the client credentials of OAuth 2, and the neighbour sees the program as the one who calls. The components in between need not know of it. The issuer is asked when the first token is needed, once for all who wait, and again from half of the life of a token on, while the old one is used: so an issuer that is away for a moment stops nobody whose token still holds. A job that runs once a day has none any more, and tries again itself. When there is no token, the call does not go out and ends with `unavailable`, and the log says why, but never the secret. When a neighbour refuses a token before its time, that call fails, and the next one takes a new token. `own.get()` gives a token for a service that is no neighbour, and `own.forget(…)` throws away one that was refused there. It is the same token, so a service that others run is asked in the name of another client, one that the neighbours do not let in.

### Who may do what

**There are two rights, and neither is a part of the other:** to call a method, `to_call`, and to know that it is there, `to_see`. Over Connect a caller knows the methods from the contract. An agent hears of them from the program, so there the second right decides what it knows of. The [loans](example/loans/api/proto/library/loans/v1/loans.proto) name both: an agent finds the tool that lends a book when its person has `loans.see`, and whether they may lend this one is asked when it calls.

```proto
option (unisono.authz.v1.to_call).needs = "loans.lend";
option (unisono.authz.v1.to_call).on = { type: "book" id: "book_id" };
option (unisono.authz.v1.to_see).needs = "loans.see";
```

- **`needs`** names a permission. **`on`** says of which one thing it is one, by the kind and by the field of the input that has its number. Without it the permission is one for everything.
- **Without `to_see` whoever may call a method finds it.** Whoever decides hears whether it is to `call` or to `see`, so they can still tell the two apart. With `on` a tool or an event has to say `to_see`: nobody has named a book yet when a list is made.
- **A method that needs no permission says `needs_nothing`.** As soon as one method of a contract names something, all others do, or one that was forgotten would be open. Only a method for everybody, `CALLERS_ANYONE`, says nothing and may name no permission: nobody is known there who could have it.
- **Work that goes on after the answer is told by a second method,** and the description of the first one names it. So whoever finds the first finds the second too, by the same permission or without any. That they may call it for their own work, whoever decides has to see to, or their agent never hears of the end.
- **`UNISONO_PERMISSIONS`,** a rule for `buf lint`, looks after all this. When a program starts, the extension refuses what would leave a method open, or could be read in two ways.
- **Who has a permission no contract says,** and neither do the settings of a program. Roles, groups and kinds of callers belong to whoever decides.

**Whoever decides is asked by [AuthZEN 1.0](https://openid.net/specs/authorization-api-1_0.html),** at the address in the settings, `/access/v1/evaluation` behind it. The question for a loan:

```json
{
  "subject": { "type": "user", "id": "anna", "properties": { "client": "claude-code" } },
  "action": { "name": "loans.lend", "properties": { "to": "call" } },
  "resource": { "type": "book", "id": "dracula" }
}
```

- **The subject** is the caller whom [`auth`](#an-extension) knows, with the program that they use. `X-Request-ID` is the number of the chain that the call belongs to, the same as in [the log](#the-log), so all questions of one call have the same. The `context` of the standard is left out. **The resource** of a permission for everything is what the program says in its settings, such as `application` and `library`, because the standard wants one in each question.
- **Many permissions are one question too,** `/access/v1/evaluations`: all that a call may need, or all in a list of tools or events. When it is not taken, because there is no such address, it is too long or one permission in it is not known, the program asks for a minute only for those that it needs, each by itself, and the log says so. One permission without an answer is the trouble of its methods alone.
- **Tried so far** is [OpenFGA](https://openfga.dev/docs/interacting/authzen) 1.23, where it is an experiment: its address has `/stores/<id>` at the end, a permission is a relation of the kind, and a condition finds the word `call` or `see` as `action_to`. It takes 50 permissions in one question.
- **The program says who it is,** when whoever decides wants to know that, with the [token of its own](#an-extension) that the settings can name.
- **Where nobody speaks AuthZEN,** a function of the application gives the answer, `Authz::by(…)`, such as by the groups of a directory. It gets the same question: who calls, the permissions, the one thing that it is about, if there is one, and whether they want to call the method or only to see it. It gives back the names of those that the caller has. What else its answer depends on, such as for which of several libraries the call is, another function says: `Authz::by_within`, in Go the first argument of `authz.By`. The tests of the loans have such a function, in [Rust](example/loans/rust/tests/loans.rs) and in [Go](example/loans/go/loans/loans_test.go). It has the same time, and no contract changes for it. Go stops no function, so there it has to look at its `context`.

**No answer is a refusal.** Neither is an error a yes, nor an answer that comes after 3 seconds. Whoever may not hears `permission_denied` and nothing of the reason; when nobody could say it, `unavailable`, and an agent gets that in place of a list. The reason is in [the log](#the-log). What is no answer is not kept: the next component that needs the permission asks again.

**They are asked once for a call from outside.** The first component that needs a permission for everything asks for all that the methods of this program name. The answer, the pass, goes along with the call from component to component: three in a row, or a neighbour that is called a hundred times, are one question.

- **A pass is a value in memory and has no form in bytes,** so nothing that comes over the network can be one. A neighbour in another program asks by itself, once for the call that comes to it. Who may do what, and the errors, are the same.
- **It holds for one caller with one token,** in one program, and for that on which the answer depends besides. A call in the name of the program in the middle of that of a person is a question of its own.
- **Whoever decides may ask a component of this program,** also one that needs a permission. While they are asked there is no pass, and each call on the way asks for the one permission that its method needs. A function has to know that one without calling the same method again, else it goes round without an end. It asks in the name of whoever calls, or [in that of the program](#an-extension) with `own.during(…)`.
- **It ends with the work of the call in which it was made,** so a permission that is taken away is gone with the next call. That of a stream ends when its answer begins, and what it calls later asks anew.
- **A permission on one thing is asked for by itself,** each time: only the input says what it is about.

**Whoever decides slowly holds up the program.** With `on` a call waits for its answer in the [place](#a-program) that it has, so when they hang, a hundred such calls let nobody else in for 3 seconds. A permission for everything is asked for before a call has its place, so `with_calls_at_once` is no limit for these questions: whoever decides can get as many as there are calls that come, and [to bear them is their work](#a-program).

**The permission of a neighbour counts too.** Its method needs its own, of the same caller, and a refusal there comes back as "internal", unless the logic says what it means. So whoever gets the permission to lend needs the one that taking a copy asks for as well.

**Somebody who has not signed in** has no permission. In a program that lets them ask for a list they find what needs none, and nobody is asked.

**In the list of the program it stands inside of `auth`,** which says who calls, and of `InputCheck`, so that nobody is asked of a book whose number is wrong. A permission for everything is asked for before the call is read. One on a thing is asked for after it, and a caller who may not and sends a wrong input reads first what is wrong with it.

### The limits

**Where the input is checked, the program says** by the place of `InputCheck` in its list. What stands further inside sees no input that breaks the contract, and neither does the logic, unless an extension in between puts another input in its place. Before a transaction, a wrong input opens none; after a journal, the journal knows of it. A contract with limits does not start without it.

**Whoever sent a wrong input reads what is wrong with it,** field by field, up to about 2 KB, and then how many more there are. Over gRPC an error travels in headers, and many clients take no more than 8 KB of them.

**An answer is checked always,** but for [the messages of a stream](#a-component-subscribes-to-another-one): next to the logic and inside of all extensions, so the work of an answer that breaks the contract can still be undone. Whoever calls hears only that something is wrong inside; the log has the fields.

**A message is checked where it lies.** Of proto nothing is copied for it: the check of an answer of 43 KB takes 15 microseconds of the 120 that the whole call takes between two components of one program, and took three times as much when the message was unpacked for it. `mise run measure` shows the whole call. JSON is unpacked for the check and once more for the logic, because the code that connect-rust generates takes only bytes. A call of more than 16 KiB is read once before them, in both forms, to see what its parts take. In Go every message is unpacked once, for both, and the same call takes more than three times as long; a small one takes less than 20 microseconds, and 4 in Rust.

## MCP

MCP stands beside the other protocols of Connect, in a package of its own for each language: [`connectrpc-mcp`](mcp/rust) for connect-rust and [`connectmcp`](mcp/go/connectmcp) for connect-go. It needs nothing of the framework but the description of the tools that `protoc-gen-unisono` writes, and Connect is not changed for it. The names follow those of Connect, but neither package is an official one:

- **For a server,** `Server` in Rust and `NewHandler` in Go take the services of Connect and answer with those methods as tools that the contract marks. A tool is called as its method is, through the same interceptors, so an answer does not depend on the protocol. An agent that closes the connection is a caller who hangs up, as over Connect, when it speaks MCP 2026-07-28: in Rust the call is dropped, in Go its `context` is cancelled. A program of the framework carries a change to its end all the same, [as said above](#a-component).
- **What an agent sees** is what the contract marks with `(unisono.mcp.v1.tool)`, and with `(unisono.mcp.v1.event)`, and the comments of the services that have such methods. A service that the program does not open it does not hear of. What of it is not for whoever asks, whoever stands before the server can leave out, with `Visible` in Rust and `WithVisible` in Go; in a program of the framework [the extensions](#an-extension) do. A program calls the other methods too: its client names in `_meta` the method that it means.
- **An agent hears by itself how long work ends.** When the answer of a tool says that its work goes on, an agent that knows the [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) of MCP gets a task in its place. It asks how that stands, in the first minute every 2 seconds, until the tenth every 10 and then every 30, and is told the end: the answer of the method that `goes_on_in` names. That method is called at every question, in the name of whoever asks and through the same interceptors. The program keeps nothing of a task, so `lastUpdatedAt` is the time of the question and not that of a change. The id opens nothing: it is made of the tool, the time and the number of the work, so it is as hard to guess as that number, and who may see the work the method decides. An error of the method is not the end, and neither is an answer without a state. For `not_found`, `permission_denied` and `invalid_argument` there is no such task, and otherwise the agent asks again. When it stops waiting, the work goes on. Whoever does not know tasks gets the answer as it is and calls the second method when they like.
- **An agent hears by itself what has happened,** when it knows the [events](https://modelcontextprotocol.io/extensions/events/overview) of MCP and has subscribed to one: that an order is decided, also one that was made on a page. It asks every 5 seconds, and at once when there is more than it has got. Or it keeps a connection open, when the program [lets it](#a-program), and the program asks just as often in its place. Each time the method that `event` stands at is called, in the name of the agent and through the same interceptors, so who hears of what the method decides. The program keeps nothing of a subscription: every answer and every message of a stream has the mark with which the agent goes on, at any copy. When the method does not know what came after the mark, `out_of_range`, the agent goes on from now and hears that it has missed something. For `permission_denied` it may not hear of the event, for `not_found` and `invalid_argument` what it has chosen by is wrong, and after any other error it asks again.
- **A stream of events stands back behind the calls.** It takes none of their places. Each of its questions takes one while the method answers, only when it is free, and all of them together no more than a quarter. So with very many streams an event comes later. When the method is slow, the calls have a quarter fewer places at most, or one fewer when there are not even four. They are counted apart from the [streams of components](#a-component-subscribes-to-another-one), and nobody has a limit of their own: one caller may open them all. Whoever comes then hears that there are as many as may be, and can still ask.
- **The agent opens it again when it ends:** when its token has run out, when the program stops, at once, or when the agent has taken nothing for as long as a call may last; its connection ends then in Go, and in Rust [the proxy](#a-program) has to end it. An agent that may not hear of the event any more is told so first. Every 30 seconds at the latest the stream says that it is alive, and has the newest mark with it. Whoever follows the calls sees the message that has opened the stream, and then each question as a call of its own.
- **An agent hears that it has named a field which is not there:** `day` for `days`. It has just read the schema, so this is a mistake, and the call would answer another question. The method is not called, but the extensions see the call, as with any input that cannot be read: whoever has to sign in hears that first, and the log has its line. A program that calls over MCP may be newer than the server, so there such a field is passed over, as over Connect.
- **For a client,** `McpTransport` in Rust and `NewTransport` in Go are a transport for a generated client: the client calls a method, and the call goes out as one of a tool.

An error arrives as a text for an agent and whole, with its code and details, for a program. Two are answers of HTTP and not of MCP: whoever has to sign in gets the status 401, as MCP asks for, and an error in place of a list has the one that it has over Connect, such as 503. No session is kept, so any copy of the program answers any call. A message has at most 1 MiB, when the program does not say another number, because reading its JSON can take a hundred times as much memory. What is larger goes over Connect. A page of another site gets nothing: a call that names an `Origin` is refused.

## Several languages

Common to all are the contracts, what the rules of buf say, the two descriptions and [the tests that look from outside](tests/outside). For each language there are the library, the code of the extensions and the package for MCP. Components in one program are in one language; any other pair calls over the network. A program in a language that unisono knows nothing of [calls a component](README.md#how-to-call-a-component-over-the-network) all the same.

**A language is ready when its example passes the same tests:** they start the programs `library`, `books` and `loans` from the folder that `PROGRAMS` names and know nothing of what is inside. They themselves are written in Rust.

## The folders

```text
.cargo/      settings of Cargo: the quarantine of crates
.changes/    a record of each change; CHANGELOG.md is built from them
.claude/     rules for whoever writes the code, person or agent
.github/     a release: the checks on every system, and the archives
buf/         our plugin of buf, in Go: the rules that `buf lint` and `buf breaking` hold contracts to
example/     a library that lends books: its contracts, three components, an extension of its own, and the programs
extensions/  the code of the extensions that come with the framework, and in `internal` what they share
library/     what a program is made with
mcp/         MCP as one more protocol of Connect
proto/       the options of the framework
protoc/      our plugins of protoc, in Go: they write the descriptions, and the code by which a program takes a contract
scripts/     the tasks of mise that are longer than one command, in Python
skills/      what the agents of an application read before they write a contract, a component or an extension, and `unisono`, our program in Go that puts it there and holds the borders between components
tests/       the example called from outside, the same for every language, contracts that are refused, and code laid out in another way
```

Code lies in a folder with the name of its language, such as `rust/`. One for another language comes with its first code. **Every file that names dependencies lies at the root:** `Cargo.toml`, `go.mod` and `mise.toml`. The versions of the actions of GitHub stand in `.github/`, where GitHub reads them.
