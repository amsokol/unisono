---
name: unisono-component
description: Write or change the logic behind a contract of unisono in Rust or in Go, call another component, publish data to others or subscribe to them, or test a component alone. Use before touching a type that carries out a generated service, calls a generated client, or has a publisher or a subscription.
license: Apache-2.0
---

# A component

**Read the file of your language too,** [rust.md](rust.md) or [go.md](go.md): which component to copy, what a name in the contract is called in the code, and what is easily done wrong in that language alone. Where the rules of the application say otherwise, such as how its program is put together or how its tests stand in for a neighbour, they hold.

1. Read the contract of the component and those of its neighbours. They say all that is needed. The code in `generated` is many times as long and says nothing more; when it is not there yet, `mise run gen` writes it, as the skill for contracts says.
2. Write a test for each rule of the contract and see it fail. In place of a neighbour stands a stand-in, also when the neighbour is there.
3. Write the logic until the tests pass.
4. Put the component into the program, and among those that it opens only when somebody outside may call it.

## What is easily done wrong

- **Checking the input again.** Its limits are checked before the logic. Only what needs data is checked here.
- **Passing on an error that a neighbour names.** The caller hears "internal" and learns nothing. Say for each of them what it means in this contract. Any other you may hand on, and the program changes it: only `unavailable` and `deadline_exceeded` keep their code, every other one becomes "internal", also `permission_denied`, and the text of the neighbour never goes out. The log has the code. When your caller should hear more, such as which right they lack, answer with an error of your own contract.
- **An error of another method.** It compiles, and the callers of a method that does not declare it hear "internal". So what several methods share does not name the error: each method gives it the name that stands in its own contract.
- **An answer that breaks the contract,** such as one without a title that is `required`. The caller hears "internal", and the log says which field it was.
- **A test without the extensions of a neighbour.** The program in it carries out the options of every contract in its list, also of those that a stand-in answers. The error names the option that nobody carries out.
- **A tool that is not for everybody, sorted out in the logic.** Who may call a method, and whose agent gets to see it in the list of tools, the contract says, by `(unisono.authz.v1.to_call)` and `to_see` or by an option that the application has for it, and an extension asks whether they may. The logic decides only what depends on the data, such as whose loan it is.
- **Checking first and changing later.** Calls come at the same moment, and two of them see the same last piece. Check and change in one step: under one lock, or in one statement or with the row locked in a database. When a neighbour has to change something in between, take the place first and give it back when the neighbour refuses. One that is only asked is asked before. The test makes many such calls at once, many times, because this mistake shows only now and then.
- **Half of a change.** The program may be killed at any moment: what has to happen as a whole is one transaction.
- **Work that takes longer than its call.** That has 30 seconds, when its caller does not say how long they wait, and never more than 60. What has begun when the program stops has 20. [The program can set other numbers](../../ARCHITECTURE.md#a-program), but what takes minutes goes on after the answer. How the others hear of its end, you decide. Only a method for agents has a form for it, which the skill for contracts names.
- **Calling a neighbour while the program is put together.** It may not be there yet.
- **The logic of a neighbour.** Only a program takes its crate or its package, and no component, also not for a test: `unisono borders` finds it by itself and refuses it. A test of several components lies beside the program, so that what puts them together is a function that the test can call.

## Publishing and subscribing

One component publishes data, and others in the same program get them at once: the function of each subscriber is called with them. Any message of a contract goes. In the example the shelf publishes the whole book that came back, and the letters have subscribed.

In Go, [the shelf](../../example/books/go/books/books.go), [the letters](../../example/letters/go/letters/letters.go) and [the program](../../example/library/go/programs/library/main.go):

```go
s.returned.Publish(ctx, returned)                            // the shelf has a unisono.Publisher[*booksv1.ReturnedBook]
func (l *Letters) Returned(ctx context.Context, returned *booksv1.ReturnedBook) error { … }

returned, err := program.Publisher[*booksv1.ReturnedBook]()  // for books.NewShelf(returned)
err = program.Subscribe(toBooks, letters.Returned)           // toBooks is program.Nearby(readers)
```

In Rust, [the shelf](../../example/books/rust/src/lib.rs), [the letters](../../example/letters/rust/src/lib.rs) and [the program](../../example/library/rust/src/bin/library.rs):

```rust
self.returned.publish(returned).await;                       // the shelf has a Publisher<ReturnedBook>
impl Subscriber<ReturnedBook> for Letters { type Error = …; async fn receive(&self, returned: &ReturnedBook) -> … }

let shelf = Shelf::new(program.publisher::<ReturnedBook>()?);
program.subscribe::<ReturnedBook>(&to_books, letters)?;      // to_books is program.nearby(&books)
```

- **A subscription keeps nothing,** and what must not be lost the author puts into their own database.
- **Publish after the commit, and outside of a lock.** Whoever gets the data may call you at the same moment.
- **Whoever publishes hears nothing of the subscribers,** neither that one has failed nor that there is none.
- **An error and a panic of a subscriber are a line in the log,** and the next message comes. Nothing is tried again.
- **Messages come one after the other.** While a subscriber works at one, up to 1000 wait. Then whoever publishes waits for a place too, a second at most, and after that the data are lost for this subscriber, which the log says. It has as much time for one as a call at most.
- **A subscriber works in nobody's name.** A neighbour that wants to know who calls refuses it, unless it calls in the name of the program: the file of your language says how a task of its own does that.
- **Only the subscribers in the same copy of the program get the data.** A program that subscribes to a neighbour in another one does not start, and says so.
- **The test of the one that publishes** gives it an empty publisher, `unisono.Publisher[…]{}`, in Rust `Publisher::default()`. **That of a subscriber** publishes what it likes and waits with `program.Delivered(ctx)`, in Rust `program.delivered().await`: [in Go](../../example/letters/go/letters/letters_test.go), [in Rust](../../example/letters/rust/tests/letters.rs).
