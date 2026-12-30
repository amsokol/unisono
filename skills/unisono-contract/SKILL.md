---
name: unisono-contract
description: Write or change the contract of a component, a .proto file with options of unisono. Use before adding a method, a field, an error or a limit, and before writing code against a contract that is not there yet.
license: Apache-2.0
---

# A contract

The contract comes before the code. Whoever leads the work agrees to it first, because others write against it at once.

1. Read the contracts of the neighbours, the `.proto` files alone. When one of them has the method already, call it and write none.
2. Write the methods as [loans.proto](../../example/loans/api/proto/library/loans/v1/loans.proto) does. What each option means: [ARCHITECTURE.md](../../ARCHITECTURE.md#a-contract).
3. For a new contract take the [buf.gen.yaml](../../example/loans/api/buf.gen.yaml) and the [Cargo.toml](../../example/loans/api/Cargo.toml) of a component that the application has, or these, and change the names in them; in an application the plugins of unisono have no path before their names. The folder with the `.proto` becomes one more of the modules in `buf.yaml`, and the crate one more of the workspace.
4. Run the tasks of the application that lint the contracts and write the code, as a rule `mise run gen`. Never edit what is written.
5. When the contract has been released, run the check for changes that break too. What breaks goes into a new version of the package.

## What a method says

- **Who may call it:** `(unisono.signin.v1.callers)`, always.
- **That it only reads:** `idempotency_level = NO_SIDE_EFFECTS`, and only when it changes nothing at all. Such a method is dropped in the middle when its caller hangs up.
- **What it is for:** the comment says what it does, when to use it, and which method gives what it asks for. An agent chooses by it.
- **The errors that a caller acts on,** and no others: `(unisono.problem.v1.problems)`. A name says what is wrong, `NO_COPY_LEFT`, and not what to do.
- **That its work goes on after the answer,** such as an order that a person has to approve. Two methods, as in [orders.proto](../../example/books/api/proto/library/books/v1/orders.proto): `(unisono.mcp.v1.goes_on_in)` at the one that begins names the one that tells how the work stands, and `(unisono.mcp.v1.goes_on)` marks each state in which it goes on. An agent then hears of the end by itself. The second method still answers when the work has ended, at least for an hour.
- **That it tells what has happened,** so that an agent hears of it by itself, also of what it has not begun. `(unisono.mcp.v1.event)` with a name and `delivery: [DELIVERY_POLL]`, as at `ListOrderDecisions` in the same file. The method is asked every few seconds for each agent that has subscribed, so it is quick, and tells everybody only what is theirs. What each event says is enough to know what it is about, and no more: the rest a tool gives.

## What is easily done wrong

- **A text, a list or a map without a longest length,** also deep inside of a message. A `pattern` alone does not count.
- **A default that nobody tells of.** The comment of the field says it: "14, when it is not said".
- **A field of an answer that is always there, without `required`.** Every caller then handles its absence, and nobody notices when it is gone.
- **An enum for a list that grows all the time.** One more value breaks nobody, but every caller has to learn it. Such a list is data: a string, and a method that gives the list.
- **`in` or `const` at an enum of an answer.** It promises that no other value ever comes. To keep out the zero, write `not_in: [0]`.
- **Everything as a tool.** An agent gets whole tasks, not the steps of one.
- **A method that waits for a person, or for minutes.** The call ends before. It begins the work and says so.
- **An error for work that has ended badly.** The end is a state, also a bad one. An error of the method that tells how the work stands only means that it could not tell.
- **A mark of events that is a time.** Two things happen in one moment, and one of them is never told. The mark is a place in the order in which it was written down, and it moves on also past what whoever asks may not hear of.
- **A pattern at the mark that a question takes.** An agent may bring one from an older version. A longest length is enough, and the method answers `out_of_range` for what it does not know.
- **A method for neighbours in the service that is open.** It belongs into a service of its own.
- **One question for each item.** The neighbour may be in another program, so a method takes the whole list.
- **An option whose extension the program does not have.** It does not start, and says which.
