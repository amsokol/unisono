---
name: unisono-contract
description: Write or change the contract of a component, a .proto file with options of unisono. Use before adding a method, a field, an error or a limit, and before writing code against a contract that is not there yet.
license: Apache-2.0
---

# A contract

The contract comes before the code. Whoever leads the work agrees to it first, because others write against it at once.

1. Read the contracts of the neighbours, the `.proto` files alone. When one of them has the method already, call it and write none.
2. Write the methods as [loans.proto](../../example/loans/api/proto/library/loans/v1/loans.proto) does. What each option means: [ARCHITECTURE.md](../../ARCHITECTURE.md#a-contract).
3. For a new contract take the [buf.gen.yaml](../../example/loans/api/buf.gen.yaml) of one that the application has, or this one, and change the names in it. It writes the code for Rust and for Go: leave out the language that the application does not have. The plugins of unisono have no path before their names there, and those of protobuf and Connect for Go are `[go, tool, protoc-gen-go]` and `[go, tool, protoc-gen-connect-go]`. The folder with the `.proto` becomes one more of the modules in `buf.yaml`, when it lies in none of them, and the `buf.gen.yaml` one more line of the task `gen`. In Rust the code is a crate, one more of the workspace, with this [Cargo.toml](../../example/loans/api/Cargo.toml). In Go it is a package of the application, below the folder that `go_package_prefix` names.
4. Run the tasks of the application that lint the contracts and write the code, as a rule `mise run gen`. Never edit what is written.
5. When the contract has been released, run the check for changes that break too. What breaks goes into a new version of the package.

## What a method says

- **Who may call it:** `(unisono.auth.v1.callers)`, always.
- **Which permission it needs,** when not everybody who is signed in may call it: `(unisono.authz.v1.to_call)`, with `on` when it is one on a single thing, such as this book. A tool with `on` says with `(unisono.authz.v1.to_see)` too whose agent finds it; any other is found by whoever may call it. As soon as one method of the contract names a permission, all others name theirs, or say `needs_nothing`. [The option](../../proto/unisono/authz/v1/authz.proto) explains each word. An application whose program has an option of its own for rights takes that one.
- **That it only reads:** `idempotency_level = NO_SIDE_EFFECTS`, and only when it changes nothing at all. Such a method is dropped in the middle when its caller hangs up.
- **What it is for:** the comment says what it does, when to use it, and which method gives what it asks for. An agent chooses by it.
- **The errors that a caller acts on,** and no others: `(unisono.problem.v1.problems)`. A name says what is wrong, `NO_COPY_LEFT`, and not what to do.
- **That its work goes on after the answer,** when it is a tool for agents, such as an order that a person has to approve. Then there are two methods, as in [orders.proto](../../example/books/api/proto/library/books/v1/orders.proto): `(unisono.mcp.v1.goes_on_in)` at the one that begins names the one that tells how the work stands, and `(unisono.mcp.v1.goes_on)` marks each state in which it goes on. An agent then hears of the end by itself. The second method still answers when the work has ended, at least for an hour. How a component does long work with other components, its author decides.
- **That it tells what has happened,** so that an agent hears of it by itself, also of what it has not begun: [an event](#an-event).

## A stream

A method that others subscribe to answers with one: `rpc WatchReturns(WatchReturnsRequest) returns (stream WatchReturnsResponse)`, as in [books.proto](../../example/books/api/proto/library/books/v1/books.proto). It is for components and other programs, and no agent hears it.

- **Its comment says what whoever listens has missed:** whether it begins with how things stand, or only tells what comes, and which method gives the rest.
- **It only tells.** It ends in the middle of its work when whoever listens goes, so what changes something is a method of its own.
- **It says when it ends by itself,** if it does, such as when the order is decided: then nobody asks again.
- **Who may hear it is said as for any method,** and looked at once, when it is opened: the sign-in, the permission and the limits of the question, and none of them again while it lasts. So whoever opens one to people or to programs of others gives it an end at their proxy, [`max_stream_duration`](../../ARCHITECTURE.md#a-program): who comes again is looked at anew. What only some may know stands in a service of its own, which the program does not open when only its own components need it.
- **Its message holds what the others need, and a number instead of what is large.** Each of them gets every message, and up to 10 000 wait for one that is slow.

## An event

So a contract describes an event for agents, when its author wants one. A person tells their agent what they care about, the agent subscribes, and hears of it by itself.

`ListOrderDecisions` in [orders.proto](../../example/books/api/proto/library/books/v1/orders.proto) is one: `(unisono.mcp.v1.event)` gives it a name. [The option](../../proto/unisono/mcp/v1/tool.proto) says which fields the method has, and MCP demands them. It is asked every few seconds for each agent that has subscribed, in whichever way that one hears, so it is quick. It fills its answer up to `limit`, also when it leaves out what was not chosen: fewer events say that there are no more, and the agent waits before the next question. What each event says is enough to know what it is about, and no more: the rest a tool gives. Other components need none of this: one that has something for them publishes it, as the skill for components says.

- **Whom it is for, decide first.** For everybody who is signed in, as `book.returned` of the example, or for those whom it concerns, as `order.decided`: then the method looks who asks. What not everybody may know is not in an event of the first kind.
- **Every field of the question but `after` and `limit` is a choice:** the number of one thing, a state, a price of at least so much, a time from and to, such as when a loan is due and not when the event was, for an agent hears only of what comes. Take as many as somebody would ask for, of any type, also a list where they may want one or the other; MCP hands them on by itself. People want both, to hear of everything and of only some of it, so none of these fields is `required`. Without any of them everything comes, and with several what fits them all.
- **The component chooses,** and what does not fit never reaches the model. A choice only narrows, and never shows what somebody may not see.
- **A choice of one thing that is not there** is an error with a name, already at the first question, which has no `after`. When the thing is somebody else's, it is the same error, or its number would tell that it exists. In silence an agent with a wrong number would wait for ever. What has gone still counts as there while there is something to tell of it.
- **A value that nothing fits yet,** such as a state or a price, is no error: nothing comes. One that nothing can ever fit is kept out by a limit, as the example does with the state of an order that waits.
- **The comment of such a field** says what to fill in, and what comes without it.
- **The comment of the method** tells the agent how to go about it:
  - Before it subscribes, it asks its person whether they want everything or only some of it, and says in plain words what it will tell them of.
  - For everything one subscription is enough, and it begins no other. For one thing it ends the subscription when nothing more will come of it, also when it sees that by looking.
  - What was before is not told. So it subscribes first, and then looks once how things stand, with the method that you name. The other way round it misses what happens in between.
- **A person reads the names** of the event and of these fields, when their agent asks for leave to subscribe.
- **An event is news, and no order.** Whatever an agent does because of it needs the same leave as ever, and what is dangerous a person approves.

## What is easily done wrong

- **A text, a list or a map without a longest length,** also deep inside of a message. A `pattern` alone does not count.
- **Limits that together allow more than a program takes:** 4 MiB for a message, over MCP 1 MiB for what an agent sends, [when the program says nothing else](../../ARCHITECTURE.md#a-program). A list of 1000 texts of 10000 characters keeps to each limit of its contract and is refused. An answer that a neighbour reads has the 4 MiB too: a long list is told in parts.
- **A long rule copied to several fields.** protovalidate gives it a name: `extend buf.validate.StringRules { bool book_number = 50210 [(buf.validate.predefined).cel = {…}]; }`, with an `expression` such as `!rule || this.matches('^[a-z0-9-]+$')`. A field takes it by `(buf.validate.field).string.(library.loans.v1.book_number) = true`, and still has its own `max_len`. It stands in the package of the contract, or no program in Go starts, and its plain `import` of protovalidate needs a [line in `buf.gen.yaml`](../../ARCHITECTURE.md#what-is-made-of-it) there. No check says that a narrower one breaks callers.
- **The `message` of a `cel` rule as a reproach.** It stands in the description of the field too, where an agent reads it before the call. So it says how the value has to be, "Small letters, digits and dashes", and not what is wrong with it.
- **A default that nobody tells of.** The comment of the field says it: "14, when it is not said".
- **A field of an answer that is always there, without `required`.** Every caller then handles its absence, and nobody notices when it is gone.
- **An enum for a list that grows all the time.** One more value breaks nobody, but every caller has to learn it. Such a list is data: a string, and a method that gives the list.
- **`in` or `const` at an enum of an answer.** It promises that no other value ever comes. To keep out the zero, write `not_in: [0]`.
- **A secret in the comment of a service.** Every agent that sees one of its tools or events is told the whole comment, so what only some may know does not stand there.
- **A permission without those of the neighbours.** A method that calls another one needs what that asks for too, in the name of the same caller. Tell whoever gives out the permissions, or the caller hears "internal".
- **`to_see` to keep somebody out.** It only hides: whoever knows the name of a method can call it, and then `to_call` alone counts.
- **Everything as a tool.** An agent gets whole tasks, not the steps of one.
- **A method that waits for a person, or for minutes.** The call ends before. It begins the work and says so.
- **An error for work that has ended badly.** The end is a state, also a bad one. An error of the method that tells how the work stands only means that it could not tell.
- **A mark of events that is a time.** Two things happen in one moment, and one of them is never told. The mark is a place in the order in which it was written down, and it moves on also past what whoever asks may not hear of or has not chosen.
- **A pattern at the mark that a question takes.** An agent may bring one from an older version. A longest length is enough, and the method answers `out_of_range` for what it does not know.
- **A method for neighbours in the service that is open.** It belongs into a service of its own.
- **One question for each item.** The neighbour may be in another program, so a method takes the whole list.
- **An option whose extension the program does not have.** It does not start, and says which.
