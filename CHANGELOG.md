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

- The gate compiles the code and the tests for Windows too, on any system: `mise run lint:windows`. What does not compile there is found before a commit, and not only by a release.

## 0.10.1 - 2027-01-02

### Added

- A program lets agents hear events over a stream of MCP, `events/stream`, when it says how many at once: `Program::with_event_streams(1000)`, in Go `unisono.WithEventStreams(1000)`. It asks the method in the place of the agent, so the components change nothing. Without this an agent can only ask, as before. A proxy needs a route of its own for the header `mcp-method` with `events/stream`.

### Fixed

- In Rust the function of `Authz::by` asks a component of its program in the name of whoever calls, as in Go, also for a call from outside. Before, it heard `unauthenticated` there. When several neighbours wait for its answer, one who is in a hurry no longer spoils it for the others. The component hears that it has 3 seconds, as long as the function has.
- In Rust an extension that asks a neighbour in `intercept_head` or `refused` asks it for the call that it sees and for no longer, with what the extensions further outside know of it. So one that asks in the name of whoever calls stands inside of the sign-in. Before, it asked in nobody's name, and inside of a program in that of the call before.

### Internal

- The contracts are held against 0.10.0 without the exception that the events needed, and the roadmap no longer asks for another word for a neighbour: it stays.
- A test of a call that runs out of time holds on a busy machine too.
- The description of an extension in Rust, and its skill, say how what it finds out around the work reaches a neighbour: by `unisono::knowing`.
- ROADMAP.md says what was decided about an agent that hears over a stream or is called back: the program asks the method in its place, and keeps a subscription only in memory, for a few minutes
- The newest versions of the crates and of mise that the quarantine lets pass.

## 0.10.0 - 2027-01-02

### Breaking

- An event of MCP says no longer in which ways it is delivered: `delivery` is gone from `(unisono.mcp.v1.event)`, and so is `unisono.mcp.v1.Delivery`. The server of MCP says it to the agent itself, so a contract stays as it is when there is one more way. Agents see no difference. A contract with `delivery` does not compile. What to do: take `delivery: [DELIVERY_POLL]` out of each event, so that `{name: "order.decided"}` is left, and write the generated files again. `lint:breaking`, as the README has it, holds the contracts against your last release, which still has the field. Until your next one put this behind the line with `copytree`, with `pathlib` and `re` imported: `for file in pathlib.Path(before).rglob("*.proto"): file.write_text(re.sub(r",?\s*delivery:\s*(\[[^\]]*\]|\w+),?", "", file.read_text()))`.
- A function of the application that decides about the rights is asked for many permissions at once, and gives back the names of those that the caller has: once for a call, and once for a list of MCP. In Rust `Question` has `permissions` in place of `permission`, and the function gives a `Vec<String>`. In Go `Permissions` takes the place of `Permission`, the function gives a `[]string`, and `authz.By` takes another function before it. What the first one says holds for the whole call, so it may depend only on what stands in the question. When it calls a component of its program, it is asked for the one permission that the method there needs. What to do: where the function said yes, give back `question.permissions`, and where it said no, an empty list; when it knows only some of them, give back those. In Go write `authz.By(authz.CallerAlone, function)`. When the answer depends on more than who calls, such as for which of several libraries the call is, say that with `Authz::by_within`, in Go with the first argument of `authz.By`: it comes as `within`.

### Added

- A program may ask a neighbour to compress its answers, for where the way to it is slow: `program.at(…)?.with_compressed_answers()?` in Rust, `program.At("http://…", unisono.CompressedAnswers())` in Go.
- A program calls a neighbour at `https://…` too, in Rust and in Go, over Connect and over MCP. The system says whether the certificate of the neighbour is good: on Windows and macOS by its functions, on Linux by its list. Where it has none, a program with such a neighbour does not start.
- When a neighbour cannot be reached, the log says `at` which address and `why`, such as that nobody listens there or that its certificate is not good.
- A program chooses what it calls a neighbour over: `program.at(…)?.over_http1()?`, `.over_http2()?` or `.over_grpc()?` in Rust, `program.At("http://…", unisono.OverHTTP1())`, `OverHTTP2()` or `OverGRPC()` in Go. When it chooses nothing, it is Connect over HTTP/1.1. Two that cannot be together, such as gRPC and MCP, are an error at the start.
- A component subscribes to what another one tells, in one program and between two, and gets the data at once. The method is one of the contract that answers with a stream, `rpc WatchReturns(WatchReturnsRequest) returns (stream WatchReturnsResponse)`. Whoever publishes takes `program.publisher()` and streams `self.returned.all()`, in Go `program.Publisher[*booksv1.ReturnedBook]()` and `s.returned.All(ctx)`. Whoever subscribes says it in one line where the program is put together: `program.subscribe::<WatchReturns>(&to_books, WatchReturnsRequest::default(), letters).await?` in Rust, `program.Subscribe(ctx, toBooks.WatchReturns, &booksv1.WatchReturnsRequest{}, letters.Returned)` in Go. While a stream lasts nothing is missing in it, and one that breaks is asked for again. Every copy of the neighbour that its name gives is heard. Nothing is kept: what is published while nobody listens is gone.
- An extension can stay with what a subscriber does with one message: `follow_delivery` in Rust, `FollowDelivery` in Go. With telemetry it is the first step of a chain of its own, `process library.books.v1.WatchReturnsResponse`, `log::Calls` and `LogCalls` write a line `received` for it, and what a subscriber did not do, and which neighbour is not heard, stands in the log under `unisono::subscribe`, in Go `unisono/subscribe`.
- The skills say how a component tells others what happens in it and how another one subscribes to that, in Rust and in Go, and what a contract says of a method that streams.
- `UNISONO_BREAKING`, the rule for `buf breaking`, names a package that has lost all its messages. buf 1.76 compares them only when the package still has one.
- A method may answer with a stream, in Rust and in Go, over Connect, gRPC and gRPC-Web. It is the same call for the extensions: `callers`, the permission and the limits of the question are looked at before it begins, and `next` comes back when it has begun. A program answers 1000 streams at once, which take no place of the calls. Its messages are held to UTF-8 and to their size, and not to `required` and the other limits of the contract. Such a method is no tool and no event of MCP, and one that takes a stream from whoever calls is refused as before.
- `program.finish().await` in Rust and `program.Finish(ctx)` in Go end the subscriptions and the streams of a program when all is done that was published: for a test, and for a server of the application's own. `serve` does it by itself.
- An extension can hand a value to itself at a neighbour in the same program, and so spare it a question: `call.nearby` in `follow_out` in Rust, `call.HandOver(key, value)` in `FollowOut` in Go. To a neighbour in another program nothing goes. `method.is_here()`, in Go `method.IsHere()`, tells whether a component of the program answers a method. And two callers can be compared: in Rust with `==`, in Go with `caller.IsSame(other)`.

### Changed

- A program no longer asks its neighbours to compress their answers, in Rust and in Go: most networks between two programs are faster than gzip. Browsers and other callers that ask for it get it as before. Where the way to a neighbour is slow, a program asks for it: in Rust with `with_compressed_answers()`, in Go with `unisono.CompressedAnswers()`.
- A program in Go compresses no answer of less than 1 KiB, as one in Rust: one of 2 bytes became 27.
- Every program in Rust has TLS in it now, rustls with aws-lc-rs, as one with `auth` had before: to build it takes a compiler of C.
- A neighbour that gives no sign is given up sooner, with `unavailable`: when nobody answers at its address within 5 seconds, in Go as in Rust, where a call waited for all of its time before; in Rust a connection has to be there within 10 seconds, and no longer 20.
- A program in Rust takes up to 64 KiB of headers with a call over HTTP/2, and so over gRPC, where it refused more than 16 KiB with the status 431. Over HTTP/1.1 it took them before.
- Over HTTP/1.1 too, in Rust and in Go, a neighbour that goes without a word while it works on a call is given up after about 25 seconds: the call ends with `unavailable` and waits no longer for its whole time. A program in Rust closes the connection of a caller who has gone so, when nothing is on its way to them, after two and a half minutes, as one in Go did before.
- Whoever decides about the rights is asked once for a call, in Rust and in Go, by AuthZEN and as a function: for all permissions for everything that the methods of the program name. The answer goes along with the call from component to component of the program. Three components in a row at an OpenFGA take 0.9 milliseconds, which took 1.4; one method alone takes 0.2 more than before. A permission on one thing is asked for by itself as before, a neighbour in another program asks by itself, and a permission that is taken away is gone with the next call. AuthZEN is asked at `/access/v1/evaluations` for it. Whoever decides and does not take that, or takes no such list, is asked for one permission at a time, and the log says so. One permission that they cannot answer no longer stands in the way of the others, also in a list of MCP. The lines of the log on a refusal, on what is not shown and on no answer name the caller now, as `caller.id` and `caller.client`, and nothing else of the token: whoever keeps the log or a collector keeps names of people there.

### Fixed

- In Rust an answer of 1 KiB or more to a component in the same program is not compressed on its way through memory. One of 40 KB, which took 340 microseconds, takes 120.
- MCP for Rust: the client says the `content-type` of a call once. It said it twice, which a strict server or a proxy may refuse.
- In Rust a program that the system gives no connections any more ends after its time to finish at the latest, 20 seconds, also when calls are still at work, and gives that error. It waited for them without an end of its own.
- The skill for components says what whoever calls hears of an error of a neighbour that the logic only hands on: only `unavailable` and `deadline_exceeded` keep their code, every other one becomes "internal", and the text of the neighbour never goes out. Before, it said that such an error is passed on as it is. Nothing in the code changes.

### Internal

- `Cargo.lock` has hyper-util 0.1.23.
- ROADMAP.md has a plan for subscriptions between components and for events that agents and foreign programs get over a stream or by a call back.
- Rules for the work here: name the cause before you mend an error, and a plan that is hard to take back is read by fresh eyes before there is code. The message of a commit says what came of its review.
- The example has a third component, the letters: it writes to those who wait for a book that has come back, and to those who have got one. It has subscribed to what the books and the loans publish. Agents can subscribe to `book.returned` and `letter.written`.
- The checks say the same on a busy machine, `mise run protos` may run beside them, and the tests from outside see whether a program waits for its subscribers
- ROADMAP.md says why a subscription to another component is a method that streams its answers.
- The tests that hold how long a call may take are as strict again as they were, and still say the same on a busy machine: what is too late each time fails.
- Go: a call to a component of the same program is a little faster, 3 percent with a short answer and 14 percent with a list of 50. Whether the answer is written in UTF-8 was looked at twice.
- The skill for contracts says that who opens a stream is looked at only once, and how whoever opens one to people gives it an end. ROADMAP.md keeps the case in which their rights are asked for again while it lasts.
- Rules for the work here: before a release the dependencies are brought up to date.
- The newest versions of crates, tools and mise for the workflows that are at least two days old.
- The tests of a neighbour that goes and comes back keep its address for themselves meanwhile: another program could take it, and then they failed.
- The tests hold on Windows again. What a stream of a contract gives to a foreign program is tested there too.
- A test of the time that a call to a neighbour has is steady on a busy machine.

## 0.9.2 - 2026-12-31

### Added

- `unisono skills` says when the application has the library in another version than its skills: in each `go.mod` and `Cargo.lock` that it finds, the one from a folder left out. It only says so and does not fail.

### Changed

- The skill for contracts says how several fields share one rule of protovalidate, with a name, and that the words of a rule of your own stand in the description that an agent reads before the call. The skill for extensions names what a function that decides about the rights is given.

### Internal

- The roadmap no longer has the skills of a commit: they come with a release alone. It has a case for asking a function of the application about all rights in a list at once, and says how far a rule of protovalidate with a name helps.

## 0.9.1 - 2026-12-31

### Fixed

- Rust: the time that whoever calls says they wait counts from the head of the call on. What an extension waits for before the call is read, such as the keys of the issuer or a word on a permission, came on top of it: whoever waited 0.3 seconds could hear only after 3 that nobody could say it. Now it ends with `deadline_exceeded` in time, over each protocol and at the address of MCP, and the work behind it has the rest. A neighbour that an extension asks there has no more time either; it had a minute.
- MCP for Rust: a call of a tool whose service panics is answered with `internal`, as in Go, and so is a question about a task or for events. With an rmcp before 3.17.1 whoever asked waited for ever, and a newer one answers with an error of the protocol, which an agent need not be shown. In a program of the framework only a panic in an extension came so far.
- MCP for Rust: a client that calls over MCP hands on every header `tracestate` of a call, joined with a comma, as in Go. It handed on the first one alone, and the others were lost.

### Security

- Rust: an error of a neighbour that an extension gives on, from `intercept_head` or `intercept_unary`, goes out in other words, as one that the logic gives on does. Whoever called read what the neighbour had said to this program, and got its headers, such as where to sign in. The log says which error it was. An error of the extension itself goes out as before.
- In Rust a message of very many small parts is refused in JSON as it is in proto: over Connect and MCP, as a call and as the answer of a neighbour over MCP. 4 MiB of it could take 150 MiB in the memory. Such a call now ends with `resource_exhausted` in both forms, as in Go; in proto it was `invalid_argument`.

### Internal

- The contracts are held against 0.9.0 without the exception that the new name of the sign-in needed.
- The roadmap has the next five tasks in the order that is agreed, all of them gaps of Rust, and says that skills come with a release alone.
- ARCHITECTURE.md says what a function that decides about the rights is given, and where the example has one.
- ARCHITECTURE.md says that whoever answers a contract sees to it that they can bear the calls, and ROADMAP.md no longer has a limit for the questions about the rights.

## 0.9.0 - 2026-12-31

### Breaking

- The sign-in has one name everywhere, auth. The option (unisono.signin.v1.callers) is (unisono.auth.v1.callers) now, with the same number and the same values. The crate unisono-sign-in is unisono-auth and its type SignIn is Auth. In Go the packages signin and signintest are auth and authtest, SignIn is Auth there too, and the code of the option is library/go/generated/unisono/auth/v1. Its lines in the log have the part unisono_auth, in Go unisono/auth, and at a collector its steps have the new name as their scope. Programs of both versions understand each other's calls. What to do: in every contract import "unisono/auth/v1/auth.proto" in place of "unisono/signin/v1/sign_in.proto", write unisono.auth.v1 for unisono.signin.v1, let `buf format -w` put the imports in order, and write the generated files again. Change the names in the code, in Go with the paths extensions/auth/go/auth and extensions/auth/go/authtest. No compiler finds the old part of the log where it stands in with_at_most or AtMost, or in what looks through the log. The task lint:breaking of the README holds the contracts against your last release, which still has the old names, so until your next one it needs a line behind copytree: `for file in pathlib.Path(before).rglob("*.proto"): file.write_text(file.read_text().replace("unisono/signin/v1/sign_in.proto", "unisono/auth/v1/auth.proto").replace("unisono.signin.v1", "unisono.auth.v1"))`, and pathlib in its import.
- The crate unisono-otel is unisono-telemetry, and the packages for Go lie in extensions/telemetry/go/telemetry and extensions/telemetry/go/telemetrytest. So an extension has one name in both languages. The lines of its own log in Rust have the part unisono_telemetry, and at the collector the scope of the steps, in Go also that of all lines of the log, is the new name. What to do: change the name of the crate and the paths of the packages. No compiler finds unisono_otel where it stands in with_at_most, or in what looks through the log or the steps.

### Added

- A contract says which permission a method needs, and the new extension authz asks for it, in Rust and in Go. `(unisono.authz.v1.to_call)` names what whoever calls needs, for everything or on one thing that a field of the input names, and `(unisono.authz.v1.to_see)` what an agent needs to find the tool or the event in a list. Whoever decides is asked by the standard AuthZEN 1.0, or a function of the application answers in its place, and no answer is a refusal. It is the crate unisono-authz and the package extensions/authz/go/authz, each with somebody made up for tests who decides. To use it, put it into the list of extensions behind auth and InputCheck. A program whose contracts name no permission needs nothing of it.
- buf lint has one more rule, UNISONO_PERMISSIONS: as soon as one method of a contract names a permission, every other one says what it needs or that it needs nothing, the thing that a permission is about has a field that is always there, a tool never leaves open who finds it, and whoever finds one whose work goes on finds the one that tells how it ends. UNISONO_BREAKING names a permission that has changed. An application that names its rules one by one adds the new one to its buf.yaml.
- An extension can read the field of the input that its option names, before the logic runs: `Method::input_field` in Rust gives a text or a whole number, whatever form the call has, and `Method.Input` in Go the description of the message.

### Changed

- The skills say how large a message may be, so that the limits of a contract do not allow more together, and how long a call may take and how long what has begun may still take when the program stops. The skill for components in Go names a test to copy that calls a whole program at its address, over Connect, gRPC and MCP.

### Internal

- The newest versions of what is built and tested with: `rmcp` 3.17.1, and in `go.mod` four modules that come through others. What a crate needs at least is the same as before.

## 0.8.0 - 2026-12-31

### Breaking

- MCP for Go: a message has at most 1 MiB, when the server does not say another number; it was 4 MiB before. Reading its JSON can take a hundred times as much memory. What to do: whoever takes larger ones says so for the call, connectmcp.WithLargestMessage(ctx, 4<<20), before the handler gets it, or lets them come over Connect.

### Added

- Go: protoc-gen-unisono-go writes what a program takes a contract by, <package>.contract.go, beside the code of protoc-gen-go. With connect-go alone a method already gives an error by the name in its contract, CopiesServiceTakeCopyProblem_NO_COPY_LEFT.With(err), and whoever calls it tells it apart, CopiesServiceTakeCopyProblemOf(err), also when one of the two is written in Rust.
- Go: the code of the options of the framework, for contracts that take them by a plain import, lies in library/go/generated.
- Go: unisono.NewProgram makes a program of components from their contracts. It does not start when a contract promises what nobody does, when a rule of a contract is wrong, or when an address cannot be one. A component calls another one through memory (Nearby), over Connect or over MCP (At, OverMCP), and Open gives an http.ServeMux with all that is open. Only errors that the contract names go out by name, a panic ends the one call, and an answer that breaks the contract goes to nobody.
- Go: an extension stands around every call of a program, with the steps that it has in Rust: a type with unisono.BaseExtension inside. The first of the list stands outside of all others, wherever a call comes from, and whoever follows a call hears of its end once, whatever ends it. With the library come unisono.InputCheck, which refuses an input that breaks the contract and says what is wrong, field by field, and unisono.LogCalls, which writes a line for each call and gives it a number that goes along to the neighbours. unisono.NewLogHandler puts that number and the method into every line of log/slog that is written during a call, and unisono.ProblemName reads the name of any error.
- Go: sign-in. The package extensions/sign-in/go/signin checks the token of every call as it is done in Rust, tells a stranger where to sign in, and says who calls: signin.CallerOf(ctx). A neighbour gets the token of whoever the context names, also from a goroutine that the logic has begun. With signin.NewOwnToken a program calls in its own name, where it says so with own.During(ctx). signintest is an issuer made up for the tests of an application.
- MCP for Go: connectmcp.JSONCodec reads the JSON of Connect and gRPC as MCP is read, for a server that takes it by connecthttp.WithCodecs: it refuses a name that an enum does not have, which the codec of connect-go passes over.
- An extension says which tools and events of MCP whoever asks gets to see: visible_in_mcp, a function of the trait Extension that by itself leaves everything in the list. It is asked once for a list, and for what the program tells of itself, with what the extensions know of whoever asks. What one leaves out no other brings back, and when nobody can say it, the agent gets that error and no list. A tool that is hidden can still be called by its name, so intercept_head refuses it as before.
- MCP for Rust and Go: whoever stands before the server can say which tools and events this caller gets to see, with connectrpc_mcp::Visible among the extensions of the request, and in Go with connectmcp.WithVisible around its context. So a list of the server in Go says now that it is for one person, cacheScope private, as that in Rust does.
- Go: an extension says which tools of MCP whoever asks gets to see, VisibleInMCP, as in Rust. unisono.BaseExtension leaves everything in the list.
- Go: a program answers 100 calls at once, gives a call 30 seconds and at most 60, and takes messages of up to 4 MiB, over MCP 1 MiB, as in Rust. WithCallsAtOnce, WithTimeForACall, WithTimeToWait, WithLargestMessage and WithLargestMessageOverMCP say other numbers to NewProgram. The context of a method that only reads ends when nobody waits for it, and a change is carried to its end: unisono.HungUp(ctx) tells it that whoever called has gone. Work that does not look at its context keeps its place until it ends by itself, and the log names its method, but whoever calls hears deadline_exceeded in time. A message of MCP is one call: a list of them, as versions before 2025-06-18 had it, is refused, as in Rust. A call that never arrives is let go, and one of very many small parts is refused before it is read.
- MCP for Go: whoever stands before the server says how large a message may be, connectmcp.WithLargestMessage around the context of the request, and a client how large an answer may be, connectmcp.WithLargestAnswer for NewTransport. An answer stays as it was by itself.
- Go: a program answers by itself, program.Serve(ctx, listener, routes), over HTTP/1.1 and HTTP/2, until ctx ends. The calls that have begun then have 20 seconds to finish, and a connection without a call goes after 100 seconds: WithTimeToFinish and WithTimeToRest say other numbers. unisono.Live() and unisono.Ready(check) tell the system that runs it how it is. unisono.AtMost makes the log take fewer lines of one part of the program. A panic at an address of the application is written down by its place alone, without what it says.
- MCP for Go: an agent that knows the tasks of MCP hears by itself how long work ends, from goes_on_in in the contract, and one that knows its events what has happened, from event in the contract. The server keeps nothing of either: at every question it asks the method that the contract names, in the name of whoever asks. A description whose goes_on names a method that the server does not have is refused at the start.
- MCP for Go: an agent that names a field which is not there, such as day for days, hears which fields there are, and the method is not called. A program that calls over MCP may be newer than the server, so there such a field is passed over as before.
- MCP for Go: the place in a chain of calls, traceparent and tracestate, stands in _meta too. The transport writes it there, and the handler takes it from there before it looks at the headers.
- Go: agents get the tasks and events of a program, and an extension that leaves an event out with VisibleInMCP hides it. Refused of an extension hears also of a call that is too large, does not arrive or cannot be read.
- Go: with the package extensions/otel/go/telemetry a program sends the steps of its calls and the lines of its log to a collector of OpenTelemetry, as unisono-otel does in Rust, and a call is one chain through programs in both languages. The logic makes a step with OpenTelemetry itself, from its ctx, and a line written with the ctx belongs to its step. What a call waits for at the issuer of the tokens is a step too. No call waits for the collector, and no variable of the environment changes anything. The package telemetrytest is a collector for the tests of an application.
- Go: an extension can say where a call stands in the chain of calls: call.Belongs(ctx), unisono.ReadTrace, unisono.WithTrace and Write of a Trace. With Serve the extensions see every message to the address of MCP, also one with a verb that MCP does not have, so a stranger is told to sign in there too.
- unisono borders holds the border between components in Go too: a package that takes the logic of a component and is no program is refused, also for its tests. It finds the components by their types, so nobody has to name them, and looks at Rust and Go together where an application has both.
- An application can be written in Go: the README says how it takes the framework, and the skills for a component and an extension hold for both languages. What is different in a component stands in rust.md and go.md beside the skill.
- Components in Rust and in Go work together: a program in one language calls one in the other over Connect or over MCP, in the name of the same caller and in one chain of calls. The tests from outside run with both, each way round.

### Fixed

- MCP for Go: every error that the transport for a client makes, such as when nobody answers, is now marked as one of a remote call, as the other transports of connect-go do. A method that gave such an error on sent its words to its own caller.
- MCP for Go: a method that returns a nil *connect.Error as an error, or an error that panics when it is read, ends its own call as internal or unknown. Before, the whole program crashed.
- MCP for Go: whoever names a value that an enum does not have hears so. Before, a call of a program went on as if nobody had set the field, and the answer was one to another question, such as all books for a genre that is not there.
- MCP for Go no longer promises to tell an agent when its list of tools changes, listChanged, nor to send it lines of a log, logging: it never did either. An agent that asks for the list again gets the new one, as before.
- A traceparent with flags that this version of W3C Trace Context does not have goes on without them, as the standard wants. A program in Rust that makes no steps of its own sent them on as they came.
- Go: on a busy machine too a call whose time is over says deadline_exceeded, and not now and then canceled, and its work does not begin any more.

### Internal

- ROADMAP.md says stage by stage how Go gets all that Rust has: the library, the extensions, MCP and what an application needs.
- The gate checks the modules of Go for vulnerabilities and licences, and on Linux the tests in Go look for data races. ROADMAP.md says how the library for Go will look.
- ROADMAP.md has a task for both languages: an agent sees only the tools and events that are for whoever asks. To see a method and to call it are two rights.
- The example is there in Go too, with its three programs. mise run test:outside, a part of the gate, runs the tests from outside with them.
- mise run measure shows how long a call between two components takes in Go too, and test:application sets up an application in Go as the README says.
- The tests that measure time give a slow machine the room that it needs: they hold it against a run without what they look for, or against numbers that are further apart.

## 0.7.3 - 2026-12-30

### Added

- The program `unisono`, which brings the skills, has a second command. `unisono borders` fails when a crate takes the logic of a component in Rust and is no program: directly, by a crate in between, or only for its tests. It finds the crates with logic by itself, so nobody has to write down a new component, and lines with `wrappers` for components in `deny.toml` are needed no more. A library that puts a program together and has no binary is named: `--program <crate>`. The README has the task for an application. The skill for components says that a test takes no neighbour either.

### Changed

- A call to a neighbour from a task that no call has begun, such as a job of the night, ends by itself: after the second number of `with_time_for_a_call`, 60 seconds when the program says nothing else, with `deadline_exceeded`. Before, a neighbour in another program that fell silent, also in the middle of its answer, held the task for ever. The neighbour hears of this time, so a read may take 60 seconds there and not 30. Who needs another time gives it to the client by `with_default_timeout`, and a longer one helps only when the program of the neighbour allows as much. The way to another program that `Program::at` gives keeps the times that the program has then, so set them before.

### Fixed

- Whoever follows a call hears `deadline_exceeded` when its caller has waited no longer, and not now and then `canceled`: a caller begins to count a moment before the program knows how long they wait, and on a busy machine that moment is long.

### Internal

- The test that the time of a read does not begin anew with its place has seconds of room and not a tenth of one, so a busy machine does not fail it.

## 0.7.2 - 2026-12-30

### Added

- Sign-in: what a call waits for at the issuer of the tokens is a step in its chain, for whoever sends the steps to a collector of OpenTelemetry: each question for the keys of the issuer and for a token of the program itself, with its path, its status and the time that it took, or `wait for the issuer` while another call asks. A token that is renewed beside the calls is a chain of its own. No step holds a token, a secret or what stands in an address behind the `?`. At the collector the lines of the log about a question belong to the call that has asked it.

### Changed

- The skill for contracts says how an event lets an agent choose what it hears of: by the number of one thing, a state, a time, a price, or by nothing, and then all of it comes. It says too what the comment of such a method asks of an agent, and that the number of what is not there is an error and not a silence. The comment of the option `(unisono.mcp.v1.event)` says the same of the fields. Nothing in the code changes.
- The skill for components says that the rules of an application hold where they put its program together in another way, or stand in for a neighbour in another way.

### Fixed

- A skill in an application is whole: the example comes with every file that it names, such as a module or a contract that it imports, and the options, the library and the sections of ARCHITECTURE.md that a skill sends an agent to come along instead of an address on GitHub. They are taken anew for each release, and `mise run docs:check` fails when something is missing. Before, the component skill showed code that leads to `orders.rs`, which was not there, and an agent without network could not read what an option means.
- Sign-in: when the issuer of the tokens does not answer, the log says at which address, but no longer what stands in it behind the `?`, which may be a key.

### Internal

- The roadmap says that the authors of connect-rust are asked about a stop that loses the end of an answer, and where the change lies.
- The plugin of connect-rust comes from the new address of its project, connectrpc/connect-rust; the files are the same.
- The event of the example has a second choice, the outcome of a decision, beside the number of the order, and answers `ORDER_NOT_FOUND` for an order that whoever asks does not have. Tests from outside hold what comes with each choice and with both, and that the mark goes on past the rest. The roadmap has the title of an event as a task.
- The comments of the event in the example keep an agent from a subscription that never ends: it also ends when GetOrder says that the order is decided already, and whoever gives a number leaves out the outcome.
- The roadmap says what waits for its case: how long a program waits for the issuer of the tokens, what a component says of its long work in its own words, and where to look first for a question to a person in the middle of it.
- The roadmap says when the issuer of the tokens hears of the chain of a call, and what that needs.

## 0.7.1 - 2026-12-30

### Changed

- MCP for Go asks for newer versions of the modules that it stands on, such as `google.golang.org/genproto/googleapis/rpc` of 2026-12-21.

### Fixed

- `unisono` and `unisono-otel` ask for `tracing-subscriber` 0.3.24. With an older one in `Cargo.lock` the steps of a call were sent, but no longer stood in one chain, and nothing said so.

### Internal

- ARCHITECTURE.md says that a proxy stops before its program: the other way round the end of a long answer over HTTP/2 can be lost. The roadmap has the task to mend that.
- The roadmap has no more what 0.7.0 brought.
- ARCHITECTURE.md says how a proxy with a way out to neighbours stops before its program, and the roadmap that nothing has been sent to connect-rust yet.
- The crates, the modules of Go and mise are the newest that are old enough.
- arbitre checks the workflows of GitHub in place of actionlint, whose author has no time for it any more. It also knows the inputs of an action that is named by its hash.

## 0.7.0 - 2026-12-30

### Breaking

- An extension may fetch what it adds to a call to a neighbour: `Extension::send` is async, and gives a `Result`. When it fails, the call does not go out. With `unisono::knowing` an extension lets a piece of work know something more, which `send` reads. What to do: an extension of your own that has `send` gets `#[async_trait]` above its `impl Extension`, `async` before `fn send`, `-> Result<(), ConnectError>` behind it and `Ok(())` at its end.

### Added

- A program sets its times and sizes: `Program::with_time_for_a_call`, how long a call may take when its caller names no time and how long at most, `with_time_to_wait` for a place, `with_time_to_finish` when the program stops, `with_time_to_rest` for a connection without a call, `with_largest_message`, and `with_largest_message_over_mcp`. Whoever sets none keeps those of before. The answer of a neighbour may be as large as a call that the program takes, wherever the neighbour is. A message of many small parts may take eight times as much memory as the largest message has bytes, and at least 32 MiB as before. `connectrpc-mcp` has two of its own: `Server::with_largest_message` and `McpTransport::with_largest_answer`.
- An agent hears by itself how work ends that goes on after the answer, such as an order that a person has to approve. In the contract `(unisono.mcp.v1.goes_on_in)` at the method that begins the work names the one that tells how it stands, and `(unisono.mcp.v1.goes_on)` marks the states in which it goes on. An agent that knows the tasks of MCP gets one then. For everybody else these stay two methods, and in Go they do so for every agent so far.
- An agent hears by itself what has happened, also what it has not begun, such as that an order made on a page is decided. In the contract `(unisono.mcp.v1.event)` gives a method that tells what is new the name of an event of MCP, and says how it is delivered: `DELIVERY_POLL`, the agent asks every 5 seconds, is the only way so far. An agent that knows the events of MCP can subscribe then, and each question is a call of the method in its name. `buf breaking` with the plugin of unisono finds an event that is gone. A server of `connectrpc-mcp` offers the events that its description names, in Go they are not offered yet.
- A program calls others in its own name, such as in a job of the night: `unisono_sign_in::OwnToken` gets tokens from the issuer by the client credentials of OAuth 2, and `own.during(async { … }).await` does a piece of work with them. It happens nowhere else. When a neighbour refuses such a token, the next call gets a new one. `own.get()` gives a token for a service that is no neighbour. For the tests of an application the issuer of `test_support` gives out such tokens too.
- The archive of a release brings one more program: `unisono skills` puts the skills of its version into `.claude/skills` of an application, or into the folder that is named, and takes out those that are no more. What the README gives an application needs no bash any more, so it works on Windows too: the tasks `protos` and `lint:breaking` are in Python.

### Changed

- A call to a neighbour takes no longer than what is left of the work that needs it, in memory, over Connect and over MCP. So a chain of calls ends in the time of the first one, and no read goes on behind work that has ended. Until now each call in it had 30 seconds by itself. A change that a neighbour does still has a time of its own.

### Fixed

- An answer over MCP that is larger than the client takes is `resource_exhausted`, as over Connect. Before it was `unavailable`, which asks whoever calls to try again, and that would never have helped.
- The log says that calls did not finish in time only when there were some, and not when somebody had only stayed connected. Over gRPC a call may now have as many bytes as over Connect: before it was five fewer.

### Security

- Sign-in reads the keys of an issuer at `https://` only from an address that begins so too. Its document could name one at `http://`, and whoever sits in between could then have given the program keys of their own. If the document of your issuer does so, say the address yourself, in `Settings::keys`.

### Internal

- The roadmap is a list that goes from top to bottom: long work and approvals, one time for a chain of calls, a token for the program itself, an application on every system. What waits for its case stands apart, with the case.
- The roadmap has a new order: first long work as tasks of MCP, then the rest. What the owner has decided stands in the tasks.
- The example has orders: one person wishes for a book, and another one decides about it.
- MCP for Rust writes the times of a task with jiff, which rmcp brings already.
- The example tells which orders have been decided, and an agent can subscribe to it.
- A program leaves its connections to connect-rust, as in 0.6.0. What was built to limit them has been in no release. How many there are is the work of a proxy, and ARCHITECTURE.md says what a program without one does not keep off.
- A test of a neighbour that answers too late no longer depends on which of two clocks is first.
- What the systems of GitHub found before 0.7.0 is mended: `unisono skills` finds its skills on Windows also when the folder of its version is linked, as `mise link` does it, the archives are built with the tools that set up an application, and two tests know that Windows takes an answer from the program whole.

## 0.6.0 - 2026-12-29

### Breaking

- In the descriptions for OpenAPI and MCP an answer may hold what is newer than they are, so a client made from them goes on working when a service adds a field, or a value of an enum. An enum in an answer is a string there, its description names the values that are known, and other fields are not forbidden. Where the contract names the values with `in` or `const`, nothing changes. A message that a request shares with an answer is open too in OpenAPI; all else that is asked is as strict as before. The contract, the code in Rust and Go and what goes over the network are the same. What breaks: in code made from the description for OpenAPI a field of an answer that was an enum is a string. What to do: make such clients again, because those of an older description stay as strict as they were, and turn the string into the enum, which is still in the description. The README shows it for Java.

### Internal

- The README says how a component is called over the network, by Connect, gRPC, OpenAPI or MCP, and what a caller does with a value that it does not know. ARCHITECTURE.md names `GET` for methods that only read, which Connect has always answered, and a test holds it. The skill for contracts says when a list is no enum.

## 0.5.0 - 2026-12-29

### Breaking

- The description for OpenAPI calls services and methods by their short names, the tag `CopiesService` and the operation `CopiesService_TakeCopy` in place of `library.books.v1.CopiesService.TakeCopy`, so that a generated client has `CopiesServiceApi`. Addresses and schemas stay. What to do: write the client again, and take the new names.

### Added

- The description for OpenAPI has the errors of each method as an enumeration, `<service>.<method>Error`, so that a generator can make constants of them.

### Internal

- The scripts behind the tasks are in Python, not in the shell, so that they do the same on Linux, macOS and Windows. mise brings Python, and `ruff` and `ty` check them.
- The README says how a component is called from a language that unisono knows nothing of, with a recipe for Java and Spring Boot 4.

## 0.4.1 - 2026-12-29

### Added

- `unisono-otel`, a package of its own: every call is a step in one chain through all programs, over every protocol and in memory, and each line of the log belongs to the step in which it was written. Both go to a collector of OpenTelemetry at the one address that the program names. Whoever does not take the package gets none of its dependencies, and none of what it sends holds what a call says.
- An extension can stay with a call from its first moment to its last: `follow` for one that is answered, `follow_out` for one that goes out to a neighbour. It may give the span in which everything is done, and hears once how the call ended, whatever became of it.
- `Log::start_with` starts the log together with a layer of `tracing` that takes what it needs by itself, and `Log::takes` says which lines the log takes.
- `log::Trace` is read from headers and written into them, and knows the step in which a call was made and not only the number of its chain.
- MCP for Rust reads and writes the chain of calls in `_meta` of a message too, `traceparent` and `tracestate`, as MCP has it: a gateway in between may know nothing of it.

### Changed

- The skill for components says how methods share an error so that the compiler finds a name which is not in the contract of one of them.
- `log::Calls` writes one line for every call, also for one that breaks off before its work, and says `answered` or `stopped`. A call that an extension refuses before it is read was `refused`, and is now `answered` with the code of the error. An extension of your own that stands around `log::Calls` has to pass `follow` on too.
- `traceparent` goes on to a neighbour with the step that came, when no extension makes one of its own. Until now each call went out with a number for a step that nobody had made.
- `tracestate` goes on to the neighbours, as W3C wants it.

### Internal

- The table of where proto gets in the way says why fields that are always there are not made plain types in Rust: nobody would find one that was not sent.

## 0.4.0 - 2026-12-29

### Breaking

- In Rust the names of errors are code that is made from the contract. Each service has a module and each method a type in it, with its errors: `copies_service::TakeCopy::NO_COPY_LEFT.with(error)` in place of `problem("NO_COPY_LEFT", error)`, which is gone. So a wrong name does not compile. What to do: generate the code again and take the names from the crate of the contract; an extension writes a type for errors of its own, with the trait `unisono::problem::Problem`.
- The plugins refuse a name of an error that is not written like `BOOK_NOT_FOUND`, in 3 to 63 characters, and one that a method declares twice. What to do: give the error another name, or declare it once.

### Added

- In Rust a caller tells the errors of a neighbour apart with `TakeCopy::of(&error)`, which also looks whose error it is. In a `match` without `_` the compiler says when the method has one more.
- In Rust a test puts a stand-in in the place of a neighbour, also of one that is not written yet: `unisono::test_support::stand_in::<TakeCopy>(|wanted| …)`, behind the feature `test_support`. It needs only the methods that the test calls, and the program holds it to the contract as it holds the neighbour.
- `buf breaking` finds changes of a contract that break its callers and that buf does not know of: an error or a tool that has gone, fewer who may call, a limit of the input that has become narrower, and something in an answer that may be missing now. The README says what an application writes into its `mise.toml` and `buf.yaml` for it.
- Skills for the agents that write an application: how a contract, a component and an extension are written, and what is easily done wrong. They come in the archive with the plugins, and the README has the task that puts them into the repository of the application.
- The skill for components tells how to keep two calls at the same moment from both taking the last piece, and how to test it.

### Changed

- MCP for Rust and for Go: an agent that names a field which the tool does not have is told so, and the method is not called; in Rust it also hears which fields there are. Before, the field was passed over and the answer was one to another question. For a program that calls over MCP nothing changes, as over Connect.

### Fixed

- `cargo fmt` leaves the code that is generated for Rust as it is, whatever widths and tabs it is told, so an application needs no `rustfmt.toml` beside it.

### Internal

- The example and the README show the crates that every contract needs, `buffa-types` among them.
- The README has the setting with which agents that write an application do not read the generated code.

## 0.3.0 - 2026-12-29

### Breaking

- The check of the input is an extension, `unisono::InputCheck`, and stands in the list of the program where the program wants it. A contract with limits does not start without it. What to do: add `Arc::new(InputCheck)` to the list, at its end to have it where it was.
- `protoc-gen-unisono` is told each of its two files by itself, `openapi=<file>` and `mcp=<file>`, and writes only those that are named; `name=` is gone. The document of OpenAPI has the package as its title. What to do: write `opt: [openapi=books.openapi.yaml, mcp=books.mcp.json]` in place of `opt: [name=books]`.
- The log is started by `log::Log::new(format, level).start()` in place of `log::start(format, level)`, and the extension for calls is made by `log::Calls::new()`. In JSON a line has `spans` and no longer `span`, which said the same twice. What to do: write the new names, and read the method of a call from the last of `spans`.
- The issuer made up for tests is in `unisono_sign_in::test_support`, behind the feature `test_support`, and no longer in `testing`. What to do: write the new name in the code and in `Cargo.toml`.
- `told_to_stop()` listens from the moment it is called, so that nothing is lost while the program prepares itself, and is a plain function that gives a future. What to do: call it first, wait for a preparation that takes long together with it, by `select!`, and give its future to `serve`. Outside of a runtime of Tokio it panics.
- `buf lint` has a rule more, `UNISONO_INPUT_LIMITS`: whatever a caller sends has a longest length. It holds where the rules are not listed by name. What to do: give each text, list and map of an input a limit such as `max_len`, `max_items` or `max_pairs`, and add the rule to `buf.yaml` when it lists them.

### Added

- A program makes a library quieter in its log, with `with_at_most`, and so chooses among the few lines that the framework writes itself. `log::Calls` can write which fields of an input were wrong, with `with_wrong_fields`, and never what stands in them. A line that is written during a call says its number and its method also in a log that takes only errors.
- `unisono::health` answers whether the program runs and whether it can do its work, at the addresses that the program says. However many ask at once, one check is at work.

### Changed

- The limits of a message in proto are checked where it lies, without unpacking it. Of a call with an answer of 43 KB between two components of one program that saves about a sixth of the time.

### Fixed

- An error of a wrong input stays below 8 KB, whatever a caller sends: it names the first fields that are wrong and says how many more there are. Before, one with many wrong fields did not arrive over gRPC, or arrived without its details.

### Internal

- In the example the contract of a component and all that is made of it lie in the folder `api` of the component, and all that a machine has written lies in `api/generated`, the code by its language. Which folders these are is said by `buf.gen.yaml` alone.
- The roadmap has what the look at the first real application has shown: the check of the input as an extension in the list of the program, a log that a program chooses, OpenTelemetry as a package of its own, a token of its own for a program, a place of its own for each description, and rights as a question to decide.
- `mise run measure` shows how long a call between two components of one program takes.
- The README says why the framework is made: for agents that write one program side by side, what holds their borders, and what has not been measured yet.
- The roadmap has a stage for agents that work side by side, and it comes next: names of errors that the compiler knows, a stand-in for a neighbour that is not written yet, changes of a contract that break its callers, and a measurement of what the framework is good for.
- ARCHITECTURE.md says that no component waits for another to start, and where an extension belongs that has to stand inside of another.
- The tests compile on Windows again: one of them named, for every system, what it needs only on Unix.

## 0.2.0 - 2026-12-29

### Breaking

- A program answers with `program.serve(listener, routes, stop)`, so that it can wait for work whose caller has hung up. The function `serve` is gone. What to do: call the method of the program.
- The settings of the sign-in take the whole address under which agents reach MCP, `mcp_address`, as a `Uri`, and no longer that of the program. What to do: give `https://library.example/mcp` where `https://library.example` stood.
- `Neighbour::over_mcp` takes the address of MCP in the other program, which need not be `/mcp` any more, and refuses what is none. What to do: write `.over_mcp("/mcp")`.
- MCP for Rust: `Server::with_service` takes the names of the methods and any service that answers them, so layers of tower around a `ConnectRpcService` count over MCP too. What to do: write `.with_service(TOOLS, service.dispatcher().methods(), service.clone())`.

### Added

- The logic learns that whoever called has hung up: `call.extensions().get::<CancellationToken>()`.
- `Program::with_mcp_at` answers MCP at another address than `/mcp`, and `Program::with_calls_at_once` says how many calls are answered at once.
- MCP for Rust: what a layer has put into the extensions of a request comes to the method, as over Connect.
- An application lays the code of a contract out as it likes: with `packaging=false` the plugin `protoc-gen-unisono-rust` writes the contract alone, beside the modules of `protoc-gen-buffa-packaging`, and `proto_module` says where the messages are.
- An agent is told what a server is about before it looks at the tools, in the `instructions` of MCP: the comments above those services of the contracts whose tools the program opens, in Rust and in Go. They stand in `<name>.mcp.json`, which `mise run gen` writes anew.
- MCP for Rust: `LARGEST_MESSAGE` says how large a message may be, and `METHOD` is the key under which a tool names its method.

### Changed

- When whoever calls hangs up or waits no longer, a method that changes something is carried to its end, over every protocol. It was broken off at any `await`. A change has at least 30 seconds, whatever the caller says.
- A program answers at most 100 calls at once, counted from when they have arrived as a whole. Others wait for up to 10 seconds and are then told to try again later.
- The file with the contract in Rust is `<package>.contract.rs`, and was `contract.rs`. `lib.rs` is written with the new name; the old file can go.
- A program does not start when the tools of a contract are not the methods that it marks, as when the option `tools` of `protoc-gen-unisono-rust` names the file of another contract.

### Fixed

- MCP for Rust: a method that only reads stops when the agent closes the connection, as MCP has it since its version 2026-07-28.
- The log has a line for a call that was stopped, with `canceled` or `deadline_exceeded`. It had none.
- A call that no method answers, because of its address, its verb or its form, is refused at once. It was read first, up to 4 MiB of it, for as long as a stranger liked. Whoever sends much there may now see the connection end instead of the answer.
- In a program, the time that a caller gives with `connect-timeout-ms` counts over MCP from when the call begins to arrive, as over Connect.

### Internal

- The README says how mise brings the protos for buf in an application, with nothing copied by hand.
- The documents were compared with the code, and the README says more plainly that mise brings the protos by itself.
- Cases where proto gets in the way of a contract are kept in a table of ROADMAP.md, to decide by them whether contracts are written in Smithy one day.
- ROADMAP.md names what the first application has found missing, and puts first that a message is unpacked once and not twice.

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
