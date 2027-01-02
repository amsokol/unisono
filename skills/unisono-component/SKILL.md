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

A component lets others hear at once what happens in it by a method that answers with a stream, `rpc WatchReturns(WatchReturnsRequest) returns (stream WatchReturnsResponse)`. Another one subscribes to this method: its function is called with each message, whether the neighbour lives in the same program or in another one. In the example the shelf tells of each book that comes back, and the letters have subscribed.

In Go, [the shelf](../../example/books/go/books/books.go), [the letters](../../example/letters/go/letters/letters.go) and [the program](../../example/library/go/programs/library/main.go):

```go
s.returned.Publish(returned)                     // the shelf has a unisono.Publisher[*booksv1.ReturnedBook]
for returned := range s.returned.All(ctx) {      // in WatchReturns(ctx, request, to)
	if err := to.Send(booksv1.WatchReturnsResponse_builder{Returned: returned}.Build()); err != nil {
		return err
	}
}
return nil

shelf := books.NewShelf(program.Publisher[*booksv1.ReturnedBook]())
err := program.Subscribe(ctx, toBooks.WatchReturns, &booksv1.WatchReturnsRequest{}, letters.Returned)
// toBooks := booksv1.NewBooksServiceClient(program.Nearby(readers)), or what program.At gives
// func (l *Letters) Returned(ctx context.Context, one *booksv1.WatchReturnsResponse) error
```

In Rust, [the shelf](../../example/books/rust/src/lib.rs), [the letters](../../example/letters/rust/src/lib.rs) and [the program](../../example/library/rust/src/bin/library.rs):

```rust
self.returned.publish(returned);                 // the shelf has a Publisher<ReturnedBook>
Response::stream_ok(self.returned.all().map(|one| Ok(WatchReturnsResponse { returned: one.into(), ..WatchReturnsResponse::default() })))

let shelf = Shelf::new(program.publisher());
program.subscribe::<WatchReturns>(&to_books, WatchReturnsRequest::default(), letters).await?;
// let to_books = program.nearby(&books), or program.at(address)?
// impl Subscriber<WatchReturnsResponse> for Letters { async fn receive(&self, one: &WatchReturnsResponse) -> … }
```

What holds for it, [ARCHITECTURE.md](../../ARCHITECTURE.md#a-component-subscribes-to-another-one) says. What is easily done wrong:

- **Losing what must not be lost.** A subscription keeps nothing: what is published while nobody listens is gone, also between two streams. Whoever must not miss it puts it into their own database.
- **Doing in each copy what has to happen once.** Every copy of a program that has subscribed gets every message: five copies write five letters. To do it once is up to you, such as by the number of the message in your own database.
- **Waiting for a second try.** A subscriber that has given an error, or has broken, does not get the same message again.
- **Publishing too early.** Publish after the commit, and outside of a lock: whoever gets it may call you at the same moment.
- **Changing what was published.** All who listen get the same message and no copy, in Go too. Nobody changes it, neither whoever has published it nor the method that gets it from `All`.
- **Asking first how things stand, and listening then.** What happens in between is missing. The method calls `all()` first, then looks, and sends that before the rest.
- **Ending a stream well that should go on.** The one who has subscribed takes a good end for the last word and never asks again. Answer with an error when they shall: after `All` has ended, the library does it for you.
- **Working on several messages at once in the method,** with `buffered` or a goroutine for each. Those in hand are lost when the program stops. It sends one before it takes the next: in Go in the loop, in Rust by `then` when it has to look something up.
- **A stream in Go that does not say that it has begun.** The loop over `All` says it. A method with a source of its own calls `to.SendHeaders()` as soon as it listens, or nobody can subscribe to it from the same program before its first message.
- **Counting on the limits of an answer.** Nobody holds the messages of a stream to `required` and to what else the contract says of them.
- **Calling a neighbour that wants to know who calls.** A subscriber works in nobody's name, and so does the question, unless the program calls in its own: the file of your language says how.
- **Testing it through the program.** The test of the one that publishes gives it an empty publisher, `unisono.Publisher[…]{}`, in Rust `Publisher::default()`. That of the subscriber calls its function with a message: [in Go](../../example/letters/go/letters/letters_test.go), [in Rust](../../example/letters/rust/tests/letters.rs). Where both run together, `program.Finish(ctx)`, in Rust `program.finish().await`, comes back when all is done that was published.
