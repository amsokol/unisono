---
name: unisono-component
description: Write or change the logic behind a contract of unisono in Rust or in Go, call another component, or test a component alone. Use before touching a type that carries out a generated service or calls a generated client.
license: Apache-2.0
---

# A component

[This one](../../example/loans/rust/src/lib.rs) answers a contract, calls a neighbour and tells its errors apart, and [its tests](../../example/loans/rust/tests/loans.rs) need no neighbour. What they depend on is in their [Cargo.toml](../../example/loans/rust/Cargo.toml). Copy their form. Where the rules of the application say otherwise, such as how its program is put together or how its tests stand in for a neighbour, they hold.

1. Read the contract of the component and those of its neighbours. They say all that is needed. The code in `generated` is many times as long and says nothing more; its names are in the table below.
2. Write a test for each rule of the contract and see it fail. In place of a neighbour stands a stand-in, also when the neighbour is there.
3. Write the logic until the tests pass.
4. Put the component into the program, `program.component(…)`, and into the list of `open` only when somebody outside may call it: [as here](../../example/library/rust/src/bin/library.rs).

**In Go** the steps and the mistakes are the same, and the form to copy is [this one](../../example/loans/go/loans/loans.go) with [its tests](../../example/loans/go/loans/loans_test.go). What is different there comes [at the end](#in-go).

## What a name in the contract is in Rust

| In the contract | In Rust |
| --- | --- |
| `package library.loans.v1` | the crate of the contract, with all names at its root: `use loans_api::…` |
| `service LoansService` | the trait `LoansService` for the logic, `LoansServiceExt::register`, the client `LoansServiceClient` |
| `rpc LendBook` | `lend_book` in both, and `lend_book_with_options` in the client, for headers |
| `problems = "BOOK_NOT_THERE"` | `loans_service::LendBook::BOOK_NOT_THERE` |
| `string book_id` in what came | `request.book_id`, an `Option<&str>` |
| `string book_id` in what you make | an `Option<String>`, set by `.with_book_id("…")` |
| `Loan loan` | `loan.into()` puts it in, `.into_option()` takes it out |
| `repeated Loan loans` | `Vec<Loan>` in what you make |
| `GENRE_NOVEL` of `enum Genre` | `Genre::GENRE_NOVEL` |
| a message of any kind | a literal ends with `..Loan::default()`, because a message has a field for what it does not know |

## What is easily done wrong

- **Checking the input again.** Its limits are checked before the logic. Only what needs data is checked here.
- **Passing on an error of a neighbour.** The caller hears "internal" and learns nothing. Say what it means in this contract, in a `match` without `_`.
- **An error in a function that several methods share.** Taken from one of them it compiles, and the callers of a method that does not declare it hear "internal". So the function takes it as a parameter, `problem: impl Problem`, and each method gives its own, `GetBook::BOOK_NOT_FOUND`: one that is not in its contract does not compile. [The books](../../example/books/rust/src/lib.rs) do so.
- **`unwrap` on a field that is `required`.** It is there, and still an `Option`: `unwrap_or_default` is enough.
- **An answer that breaks the contract,** such as one without a title that is `required`. The caller hears "internal", and the log says which field it was.
- **A test without the extensions of a neighbour.** The program in it carries out the options of every contract in its list, also of those that a stand-in answers. The error names the option that nobody carries out.
- **`tokio::spawn`.** A task of its own calls neighbours in nobody's name, and they refuse it. When the program itself is the one who calls, such as in a job of the night, the program gives the component an `OwnToken`, and the task says `own.during(async { … }).await`. In the call of a person that would give them the rights of the program. Each call of the task ends by itself, with `deadline_exceeded` after 60 seconds, when the program says nothing else. Its lines in the log belong to the call only with `tokio::spawn(work.in_current_span())`.
- **A tool that is not for everybody, sorted out in the logic.** Who may call a method, and whose agent gets to see it in the list of tools, an extension of the application says by an option in the contract. Look which options the application has for it. The logic decides only what depends on the data, such as whose loan it is.
- **Checking first and changing later.** Calls come at the same moment, and two of them see the same last piece. Check and change in one step: under one lock, or in one statement or with the row locked in a database. When a neighbour has to be asked in between, take the place first and give it back when the neighbour refuses. The test makes many such calls at once, many times, because this mistake shows only now and then.
- **Half of a change.** The program may be killed at any `await`: what has to happen as a whole is one transaction.
- **Calling a neighbour while the program is put together.** It may not be there yet.
- **The crate with the logic of a neighbour.** Only a program takes it, and no component, also not for a test: `unisono borders` finds it by itself and refuses it. A test of several components lies in the crate of the program.

## In Go

[ARCHITECTURE.md](../../ARCHITECTURE.md#a-program-in-go) says how a component and a program look. Easily done wrong:

- **Something that waits without the `ctx`.** Go stops no goroutine. Whoever calls hears in time that it takes too long, but the work keeps its place in the program until it ends, and a hundred of them let nobody else in. So each query, each call and each `select` takes the `ctx`, and a long calculation looks at `ctx.Err()`.
- **Believing that a change ends when nobody waits.** The `ctx` of a method without `NO_SIDE_EFFECTS` does not end then, and the work is carried to its end. One that takes long stops where it is safe, when `<-unisono.HungUp(ctx)` says so.
- **A goroutine that outlives its call with the `ctx` of it.** That ends with the call. `context.WithoutCancel(ctx)` goes on in the name of the same person, and each call to a neighbour with it ends after 60 seconds by itself.
- **An error of a neighbour that nobody has thought of.** A `switch` over `…ProblemOf(err)` compiles without it, so the linter `exhaustive` has to look.
- **A step of its own by `otel.Tracer(…)`.** Nobody gets it. Work that somebody may look for in the chain of calls, such as a question to a database, takes the tracer from the `ctx`: `ctx, step := trace.SpanFromContext(ctx).TracerProvider().Tracer("loans").Start(ctx, "read the loans")`, then `defer step.End()`. What is said of the step goes to the collector, so nothing that a person has asked for goes into it.
- **A line of the log without the `ctx`.** `slog.InfoContext(ctx, …)` belongs to its call, `slog.Info(…)` to none.
- **A secret in a line of the log that only the handler leaves out,** as with `ReplaceAttr`. The collector gets the line as it was written. A type that knows a secret has the method `LogValue`.
- **`unisono.LogCalls()` before `sends.Calls()`** in the list of extensions. Then no step goes to the collector, and nothing says so.
