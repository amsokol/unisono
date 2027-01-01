# A component in Rust

[This one](../../example/loans/rust/src/lib.rs) answers a contract, calls a neighbour and tells its errors apart, and [its tests](../../example/loans/rust/tests/loans.rs) need no neighbour. What they depend on is in their [Cargo.toml](../../example/loans/rust/Cargo.toml). Copy their form. The program puts it together with `program.component(…)`, and opens it with the list of `open`: [as here](../../example/library/rust/src/bin/library.rs).

## What a name in the contract is called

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

## What is easily done wrong in Rust

- **A `_` in the `match` over the errors of a neighbour.** Without it the compiler tells you when the neighbour has one more.
- **A function that several methods share and that names the error.** It takes the error as a parameter, `problem: impl Problem`, and each method gives its own, `GetBook::BOOK_NOT_FOUND`: one that is not in its contract does not compile. [The books](../../example/books/rust/src/lib.rs) do so.
- **`unwrap` on a field that is `required`.** It is there, and still an `Option`: `unwrap_or_default` is enough.
- **Compressing what is small already,** such as a picture or a PDF. An answer goes out with gzip when whoever calls asks for it, and for these that costs time and saves nothing: `Response::ok(answer).map(|one| one.compress(false))`.
- **`tokio::spawn`.** A task of its own calls neighbours in nobody's name, and they refuse it. When the program itself is the one who calls, such as in a job of the night, the program gives the component an `OwnToken`, and the task says `own.during(async { … }).await`. In the call of a person that would give them the rights of the program. Each call of the task ends by itself, with `deadline_exceeded` after 60 seconds, when the program says nothing else. Its lines in the log belong to the call only with `tokio::spawn(work.in_current_span())`.
