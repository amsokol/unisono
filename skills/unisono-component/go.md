# A component in Go

[This one](../../example/loans/go/loans/loans.go) answers a contract, calls a neighbour and tells its errors apart, and [its tests](../../example/loans/go/loans/loans_test.go) need no neighbour. Copy their form. The program puts it together with `program.Component(…)` and opens it with `program.Open(…)`: [as here](../../example/library/go/programs/library/main.go), with [what all programs have in common](../../example/library/go/programs/programs.go). [The test of the whole program](../../example/library/go/programs/library/main_test.go) calls it at its address, over Connect, gRPC and MCP. More on it: [ARCHITECTURE.md](../../ARCHITECTURE.md#a-program-in-go).

## What a name in the contract is called

| In the contract | In Go |
| --- | --- |
| `package library.loans.v1` | the package `loansv1`, with all names in it |
| `service LoansService` | the interface `LoansServiceHandler` for the logic, `RegisterLoansServiceHandler`, the client `NewLoansServiceClient(neighbour)` |
| `rpc LendBook` | `LendBook(ctx, request) (answer, error)` in both. Headers for a neighbour go into `connect.NewClientContext(ctx)` |
| `problems = "BOOK_NOT_THERE"` | `LoansServiceLendBookProblem_BOOK_NOT_THERE`: `.With(err)` gives it, `LoansServiceLendBookProblemOf(err)` tells it apart and is `""` when it is none of them |
| `string book_id` in what came | `request.GetBookId()`, and `request.HasBookId()` whether it was said |
| a message that you make | `loansv1.Loan_builder{…}.Build()` |
| `string book_id` in it | `BookId: proto.String("…")` |
| `Loan loan` | `Loan: loan` in what you make, `answer.GetLoan()` in what came |
| `repeated Loan loans` | `[]*loansv1.Loan` |
| `GENRE_NOVEL` of `enum Genre` | `booksv1.Genre_GENRE_NOVEL`, with `.Enum()` in what you make |

## What is easily done wrong in Go

- **An error of a neighbour that nobody has thought of.** A `switch` over `…ProblemOf(err)` compiles without it, so it has no `default`, and the linter `exhaustive` looks.
- **A function that several methods share and that names the error.** It gives the plain error, and each method the name: `booksv1.BooksServiceGetBookProblem_BOOK_NOT_FOUND.With(notFound())`. [The books](../../example/books/go/books/books.go) do so.
- **Giving away a message that is kept.** It is written for the caller after the method has ended, while another call changes it. Give a copy, `proto.CloneOf(book)`, or never change one.
- **One `connect.NewClientContext` for calls at the same moment,** in a test or in the logic. It has the headers of one call, and Go ends the whole program with `concurrent map writes`. Each call gets one of its own.
- **Something that waits without the `ctx`.** Go stops no goroutine. Whoever calls hears in time that it takes too long, but the work keeps its place in the program until it ends, and a hundred of them let nobody else in. So each query, each call and each `select` takes the `ctx`, and a long calculation looks at `ctx.Err()`.
- **Believing that a change ends when nobody waits.** The `ctx` of a method without `NO_SIDE_EFFECTS` does not end then, and the work is carried to its end. One that takes long stops where it is safe, when `<-unisono.HungUp(ctx)` says so.
- **A goroutine that outlives its call with the `ctx` of it.** That ends with the call. `context.WithoutCancel(ctx)` goes on in the name of the same person, and each call to a neighbour with it ends after 60 seconds by itself. When the program itself is the one who calls, such as in a job of the night, the program gives the component a `*auth.OwnToken`, and the calls take the `ctx` of `own.During(ctx)`. In the call of a person that would give them the rights of the program.
- **A panic in a goroutine of your own.** It ends the program, and not only the call.
- **A step of its own by `otel.Tracer(…)`.** Nobody gets it. Work that somebody may look for in the chain of calls, such as a question to a database, takes the tracer from the `ctx`: `ctx, step := trace.SpanFromContext(ctx).TracerProvider().Tracer("loans").Start(ctx, "read the loans")`, then `defer step.End()`. What is said of the step goes to the collector, so nothing that a person has asked for goes into it.
- **A line of the log without the `ctx`.** `slog.InfoContext(ctx, …)` belongs to its call, `slog.Info(…)` to none.
- **A secret in a line of the log that only the handler leaves out,** as with `ReplaceAttr`. The collector gets the line as it was written. A type that knows a secret has the method `LogValue`.
- **`unisono.LogCalls()` before `sends.Calls()`** in the list of extensions. Then no step goes to the collector, and nothing says so.
