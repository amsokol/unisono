# Roadmap

What comes next, and in which order. How the framework works is in [ARCHITECTURE.md](ARCHITECTURE.md), and what is done in the [changelog](CHANGELOG.md).

## How to go by it

- **The list goes from top to bottom.** The next task is the first one without a tick. "Go on with the list" from the owner means: take it, bring it to its commit on the local `main`, then take the one after it. A push and a release need a word of their own; say when a release is worth it.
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

### 10. The checks say the same on a busy machine

- [x] **Nothing of the gate fails because something else runs beside it.** The cause was in the tests each time, and never in the library:
  - All tests of the library in Go write one log, and each look at it read the whole of it while every call waited to write its line. So they were slow by themselves: with it five of six runs were red beside 40 loops without an end, and without it none.
  - Some gave a call a short time although they look for something else, or let the work of another call end by the clock while they looked at the one that waits. One caller gave up after 50 milliseconds, before the work had begun for which the test waited, and that wait had no end. Now a call has a short time only where its end is looked for, work goes on until the test lets it go, and a time that has to be short is tried again with two times as much.
  - One counted in the log of all tests what only its own call should have written. Another wanted ten connections where `net/http` makes one more, once in thousands of calls, when it hears too late that a request is out.
  - `mise run protos` deleted the files before it wrote them anew. Now it touches only what is different, and puts a whole file in the place of the old one.

- [x] **`lint:breaking` names a package that has lost all its messages.** buf 1.76.0 compares them only when the package still has one, so it was silent when all of them went out of `unisono.mcp.v1` on trial.

- [x] **The tests from outside see that a program waits for its subscribers.** Programs that stop without waiting passed them, because a letter is written at once. In the example the post takes its time now, when a test says so.

  **Done when** the gate is green ten times one after the other at full width, also with a second `mise run protos` beside it, a contract that loses its last message is refused, and a program that does not wait for its subscribers fails from outside.

### Subscriptions between components, and events for agents

Decided by the owner on 2027-01-01. A subscription and an event for an agent are two things, and neither needs the other:

- **A subscription is a transport between components,** tasks 4 and 5. One publishes data, and whoever has subscribed gets them. What the data are the authors of the components decide, and unisono does not know it: any message of a contract goes, no field has to be in it, and nothing looks inside. Nothing is read in between, and nothing is kept: what must not be lost the author puts into a database of their own.
- **A foreign program subscribes as a component of ours does,** tasks 8 and 9, only by another transport. What comes whoever publishes decides, and we demand no field of them.
- **Events for agents,** tasks 6, 7 and 9, are read by a method of the contract, as MCP wants it: what is new since my mark. An agent chooses among three ways: to ask, to keep a connection open, to be called back. All three bring the same events of the same method. Whose events an agent hears the method decides, by the name in which it is asked.
  - **An answer has one mark, and it stands behind all of its events.** As long as not all of them have arrived, the mark before holds: a break brings some twice, and `event_id` tells them, but none is lost.

Each task is for Go and Rust, and ends with a commit of its own. The skills change in it too: whoever writes a component reads nothing else. The example is a book that comes back: Anna waits for it, Ben brings it back, and a letter to Anna is written.

Tasks 2 and 3, a mark of events apart from MCP and a listener that asks its neighbour again and again, are taken back by task 4. No release has had them.

### 4. A component subscribes to what another one publishes

- [x] _Show first:_ **inside one program, and the data come at once.** In Go:

  ```go
  // Who publishes, in ReturnCopy.
  if err := tx.Commit(ctx); err != nil {
      return nil, err
  }
  s.returned.Publish(ctx, returned) // *booksv1.ReturnedBook, with the whole book

  // Who has subscribed: one function.
  func (l *Letters) Returned(ctx context.Context, returned *booksv1.ReturnedBook) error { … }

  // The program.
  returned, err := program.Publisher[*booksv1.ReturnedBook]() // and books.NewShelf(returned)
  err = program.Subscribe(toBooks, letters.Returned)          // toBooks := program.Nearby(readers)
  ```

  And in Rust:

  ```rust
  // Who publishes, in return_copy.
  transaction.commit().await?;
  self.returned.publish(returned).await; // ReturnedBook, with the whole book

  // Who has subscribed: one function.
  impl Subscriber<ReturnedBook> for Letters {
      type Error = LettersError;
      async fn receive(&self, returned: &ReturnedBook) -> Result<(), LettersError> { … }
  }

  // The program.
  let shelf = Shelf::new(program.publisher::<ReturnedBook>()?);
  program.subscribe::<ReturnedBook>(&to_books, letters)?; // let to_books = program.nearby(&readers);
  ```

  - **The contract has the message, and no option for it.** What belongs together the type says: a publisher of another message does not compile. The name `book.returned` is a need of MCP, and so it goes back to where 0.9.2 had it, `(unisono.mcp.v1.event) = {name: "book.returned"}` at the method for agents. `unisono.event.v1` goes. `ListNewLoans` goes too, and its message `NewLoan` stays, without the number and the time that only a method for agents needs.
  - **Whoever publishes does not wait until anybody is done,** gets no error, and does not know whether anybody has subscribed. An empty publisher reaches nobody, for the test of a component alone.
  - **Each subscriber has a queue of its own in memory,** of 1000, and gets one message after the other, in the order in which they were published. When two calls publish at the same moment, either may be the first. Each gets its own copy in Go, and a shared one that nobody can change in Rust.
  - **When a queue is full, `Publish` waits for a place,** for a second at most and no longer than its `ctx` lasts. The others get the message before that. Then it is lost for this one subscriber, and the log says so as an error: who it was and how many they have lost, and nothing of what was in them. When there is a place, the message comes, also when `ctx` is over: whoever has called may have hung up right after the commit. When the second has brought no place, nobody waits for that subscriber again until it has one: one that is stuck stops neither the calls nor the program. Two that wait for each other go on after a second too.
  - **An error and a panic in a subscriber** are a line in the log, and the next message comes. Nothing is tried again.
  - **It works in nobody's name:** who has called stays with the call, and only the number of the chain goes along, so that the log and the steps of telemetry of both belong together.
  - **A program that stops ends its calls first,** and then the subscribers do what was published, within `WithTimeToFinish`. What is left then is said in the log. For a server of the application's own, and for tests, `Delivered(ctx)` waits for the same.
  - **A program that is killed after the commit** loses what was not done yet. ARCHITECTURE.md and the skill say so: a subscription keeps nothing, and what must not be lost the author puts into a database of their own.
  - **Who hears are the subscribers of this copy of the program,** and nobody else.
  - **A program does not start** when it subscribes to a neighbour in another program, which is task 5, or to something that nobody in it publishes. Nor when two components publish the same message: a subscriber names its neighbour, and would get what is not of that one.
  - **The listener that asks goes:** `Listen`, `ListenUntil`, `Mark`, `Begin`, `Heard` and `Identity`, out of the library, the example, the tests, the skills and the documents. In the example the notices are called letters, and need no file: nothing of theirs outlives the program.
  - **If we are wrong,** it costs one line in each component that publishes and one function in each that has subscribed.

  **Done when** these pass, in Go and in Rust:
  - Ben brings the book back: the subscriber gets the same message that was published, the letter to Anna is written, and `ListReturnedBooks` is not called once.
  - A slow subscriber does not hold up `ReturnCopy`, the order holds, and nothing is lost when its queue is full, as long as it has a place again within a second.
  - A subscriber that is stuck stops nothing. Its queue is full, and many calls publish at once: each is answered within two seconds, the other methods answer, the other subscribers get everything, and as soon as it goes on it gets what is new.
  - Two subscribers that wait for each other go on, and the log says what was lost.
  - An error and a panic in one disturb neither the others nor the next messages.
  - A program that is told to stop does what was published, also what a subscriber publishes meanwhile.
  - A program that subscribes to a neighbour over the network does not start and says why.
  - No search finds a mark or a journal in what lies between components.

### 5. A component subscribes to one in another program

- [ ] _Show first:_ **the same code of both authors, and the data come at once over the network too.** The contract says what one can subscribe to, by a method that streams. The library answers it out of the publisher, and nobody writes it:

  ```proto
  // What happens to the books, for the programs that want to hear of it at once.
  service ReturnsService {
    // Each book that comes back, from now on. What was before, or comes while nobody is connected, is not told.
    rpc WatchReturns(WatchReturnsRequest) returns (stream ReturnedBook) {
      option idempotency_level = NO_SIDE_EFFECTS;
      option (unisono.auth.v1.callers) = CALLERS_SIGNED_IN;
    }
  }

  message WatchReturnsRequest {}
  ```

  The shelf and the letters stay as they are. Only the programs change. In Go:

  ```go
  // The program with the books.
  returned, err := program.Publisher[*booksv1.ReturnedBook]()
  returns, err := program.Component(returned.Service) // new: it answers WatchReturns
  routes, err := program.Open(readers, returns)

  // The program with the letters. In one program this is program.Nearby(returns).
  toReturns, err := program.At("http://books-copies:9001", unisono.SubscribesAs(own.During))
  err = program.Subscribe(toReturns, letters.Returned)
  ```

  And in Rust:

  ```rust
  let returned = program.publisher::<ReturnedBook>()?;
  let returns = program.component(returned.service())?; // new

  let to_returns = program.at(books_copies)?.subscribes_as(&own)?;
  program.subscribe::<ReturnedBook>(&to_returns, letters)?;
  ```

  - **The method is there in one program too.** Whoever subscribes names the component that has it, so the neighbour that is named is the one that publishes, and a contract says from the beginning what can be heard. A message without such a method has no publisher. This changes task 4, so there is no release between the two.
  - **Who may subscribe the contract says,** by `callers` and `to_call` as for any method, and such a method gives everything to whoever may call it: no logic can choose by the caller. So data about persons want a permission, as the new loans in the example have it, or a listener that strangers do not reach. In one program nobody is asked: whoever puts it together decides.
  - **The extensions see how a subscription begins, and nothing after it.** For them it is a call that ends when the stream has begun. `InterceptUnary` gets an empty answer, and when it gives back another one the subscription is refused: an extension that takes something out of answers would do nothing here. Whether a method streams they can ask it.
  - **Such a method stands in a service with nothing but its like,** because connect-go and connect-rust want each method of a service from its author. Its question has no field, and a message has one such method. It is no tool and no event for an agent, and stands in neither description. Everything else that streams is refused as before: `UNARY_RPC` goes out of `buf.yaml`, `RPC_NO_CLIENT_STREAMING` stays, and a rule of our own holds the rest. It also takes the place of `RPC_RESPONSE_STANDARD_NAME`, which wants `WatchReturnsResponse` and knows no exception: a method that answers once keeps to that name.
  - **A subscriber hears every copy of the program that publishes.** The name in the address has to give the addresses of all of them, as a headless Service of Kubernetes does. It is looked up every 5 seconds and after each break, and each address has a connection of its own for each subscription. An address that has gone from the name is not tried again, and its stream stays until it ends: that copy may still be at its last calls. A lookup that fails or is empty changes nothing. Behind one address for all, such as an ordinary Service or an Envoy, one copy is heard and no more. Nobody can see that from here, so the log says at how many copies it is and at which addresses. With TLS the certificate has to be one for the name, not for the address.
  - **Who publishes never waits for a subscriber from outside.** In one program a slow subscriber is the author's own code, and holds a call up for a second at most. From outside it is a foreign program, and one that takes a message each 100 milliseconds made `Publish` take almost that second each time, for as long as it liked. So a message is packed once for all of them, and waits in memory until the last one has it: 64 MB for the whole program, `WithMemoryForSubscribers`. When that is full the oldest goes. Whoever has not had it yet is too far behind: their stream ends with `resource_exhausted`, the log says how many they have lost, and they may come again. 10 000 small messages at once are about 3 MB.
  - **A stream has no gaps, and the subscriber knows exactly what it has missed.** In the head of its answer each copy says its number, made at random at its start, and how many messages it had published before the first one of this stream. So after a break the log of the subscriber says how many were lost and from when until when. Only what a copy published that has gone for good nobody knows. A copy that has two addresses is heard once. In Go the head comes to the caller only with the first message, so the library reads it below connect-go, in its own `RoundTripper`.
  - **A stream lives for 4 minutes, and the next one goes on where it was.** After 2 minutes, a little less or more, the subscriber opens the next one with the token of then. Its head says with which message it begins. Up to that one the subscriber takes the old stream, and then the new one, so nothing is lost and nothing comes twice. So whoever may no longer subscribe hears nothing after 4 minutes at the latest, an end that nobody was told of shows by then, also behind a proxy, and a place is not held for ever. When the new stream is at another copy, it begins with what comes now, and the log says so.
  - **The numbers and the life of a stream are inside of the library.** The skill and the example say nothing of them to the author of a component. Whoever runs the program reads in ARCHITECTURE.md only of what they see: the log, the settings, Envoy and an update.
  - **A break is noticed at once, and a silent one after 25 seconds,** by the pings of HTTP/2 or those of TCP. Both reach only to the next proxy. What breaks behind Envoy the subscriber hears in the same time when Envoy asks there too, and else only with the next stream. Then it tries again after a random time of up to a second, and then up to twice as long each time, to 10 seconds at most.
  - **It tries again whatever has happened,** from the first time on: the program that publishes is not there yet, does not know the method yet, has no place, or refuses the right. Each is an error in the log, at the first time and then once a minute. What can be seen at the start stops the program: the neighbour is over MCP, or the method wants somebody who has signed in and nobody says in whose name.
  - **In whose name** a program subscribes it says at the address, `SubscribesAs`: a call to the same neighbour keeps the name of whoever calls. In Rust that takes a trait of the library, which `OwnToken` of the sign-in has.
  - **A program holds 500 subscribers at once from outside,** `WithSubscribersAtOnce`, in each copy. They take no place of the calls. The next one gets `resource_exhausted`, the log of both says so, and it tries again. What one of them costs, in memory and at work, is measured for both languages and stands beside the setting, so that the author knows how far it can go up.
  - **The program that has subscribed** is ready only when each address that it has found is connected or has failed, and after 5 seconds in any case. So an update of it may end the old copy when the new one hears. When it stops it goes on hearing until its own calls have ended, then ends its streams and does what has come.
  - **A program that stops** ends its calls, gives each subscriber what was published, and ends the connections itself. Its proxy waits until the calls are done, and a subscription is none, so it has a listener of its own there: the proxy stops both, waits for the number of the one with the calls, `http.<prefix>.downstream_rq_active`, then the program is told to stop, and the proxy goes last. The program needs no earlier word for it, as it does in task 6.
  - **Envoy needs a route and a cluster of its own for such a method.** The route has `timeout: 0s`: without it a stream ends after 15 seconds. The cluster is the same program once more, over HTTP/2 with `max_concurrent_streams: 1` and `connection_keepalive: {interval: 15s, timeout: 10s}`. Otherwise all that goes to one program shares one connection with one window: ten subscribers that took nothing stopped the calls of everybody. In a cluster of their own they stopped only the other subscribers, and with a connection for each nobody. By the pings a silent break behind Envoy was heard after 25 seconds, and without them not at all. Over HTTP/1.1 to the program each has a connection of its own anyway, and `tcp_keepalive` does the same, but there is no gRPC.
  - **What ends a call of ours after a minute must not end a stream.** In Go that is the time of an arrival, that of a call that goes out and that of a neighbour, in Rust the same three.
  - **Over MCP nobody can subscribe,** and a program that tries does not start.

  **What is different from one program:**
  - In one program `Publish` may wait for a full queue, for a second at most, and then loses the one message for that one subscriber. Over the network it never waits. When the memory for all is full, whoever is furthest behind loses all that they have not had yet.
  - Each copy of the program that has subscribed gets all data. Five copies of one program with everything write one letter to Anna, and five copies of a program with the letters alone write five. Whoever wants it done once sees to it in their own logic.
  - What is published while nobody is connected is lost. That is so when the way breaks, and **with each ordinary update of the program that publishes:** a new copy answers calls at once, and subscribers find it only when the name gives its address. In Kubernetes that takes up to 35 seconds, because its DNS keeps an answer for 30. Whoever does not want it gives the copy its address before its calls: `publishNotReadyAddresses: true` at the headless Service, and 40 seconds until the copy is ready, `initialDelaySeconds`. ARCHITECTURE.md and the skill say so, with the lines to copy.
  - The data of one copy come in its order, and those of several in any.
  - The chain of calls ends at the one that publishes. Each message begins one of its own.
  - A message that is larger than a call may be, or has text that is not UTF-8, is refused by the publisher, with a line in the log. So it is then in one program too. Whether it keeps the limits of its contract nobody checks, as in one program: it is the exception to what ARCHITECTURE.md says of answers, and stands there.

  **What else was looked at.** An option at the message and one address of the library for all: then a foreign program has to know our rule, and the options for who may subscribe are written once more. A question that waits for the next message: it goes through every proxy, but the publisher has to keep a queue between two questions, and it is asking again. That the publisher calls the subscribers: then it has to know them. A queue for each subscriber as in one program: 500 times the same message in memory. A stream that lives as long as its token: then the library has to learn from the sign-in when that ends, and without a token it never does.

  **Tried on 2027-01-01,** with connect-go 2.2.0, connect-rust 0.10.0 and Envoy 1.40.2: a stream from Go to Rust, back, and within each, over Connect with HTTP/1.1 and HTTP/2 and over gRPC, alone and behind Envoy. All of them lived through 65 seconds of silence, and a message took about a millisecond. A cable that was cut was noticed after 25 seconds in all four, and behind Envoy only when Envoy asked there itself. A name with three addresses gave all three in both languages. Streams that were open when Envoy was told to let go of its listeners lived on until the program ended them. connect-go takes a codec of ours, and connect-rust a message that is packed already, so one is packed once.

  **If we are wrong,** the contract is what is hard to take back: after a release a method that streams stays until a new version of the package. It is an ordinary method of gRPC, so it can go on being answered whatever takes its place. All else is inside: the numbers in the heads are between our own programs, and whoever does not know them gets a plain stream that ends after 4 minutes. The code of the authors does not change.

  Two commits: first the method, its rules and the component in one program, and then the network.

  **Done when** these pass from outside, with the books in Go and the letters in Rust, the other way round, and both in one:
  - Ben brings the book back to one program, and the letter to Anna is written in the other one, over HTTP/1.1, HTTP/2 and gRPC. The code of the shelf and of the letters is that of one program, and no method for agents is asked.
  - Two copies of the books run, and a book that comes back at either is heard once. A third one is heard within 10 seconds, and one that is killed disturbs nobody. A copy with two addresses is heard once. An address that leaves the name while a call is at work there is heard until its end. The same with two copies over TLS, whose certificate is for the name alone.
  - The letters start before the books, and while they have no right yet: the log says why, and when that has changed the next book is heard.
  - The way breaks in silence: within 30 seconds the log says so, and when it is back the next book is heard, and the log says how many were lost.
  - A subscriber that takes nothing and one that takes a message each 100 milliseconds make no call slower, with large messages too. The memory stays below its limit, and the log of the books says how many each has lost. One that falls behind, comes again and falls behind again, on and on, takes nothing from the others, and the log has no more than a line a second of it. 10 000 messages at once reach a subscriber that is well.
  - A stream lives for 3 seconds in a test, and for a minute a book comes back every 100 milliseconds: each is heard once. When the right is taken away, nothing comes after the end of the stream. When the next one is at another copy, nothing comes twice.
  - One stream is open for longer than 2 minutes in silence, and then the next book is heard.
  - The program with the books is told to stop, alone and behind Envoy: what was published is heard, and it ends. The program with the letters is told to stop: what it has heard is done. A new one of it is ready only when it hears.
  - 500 subscribers are connected, calls are answered, and the next one is refused. Behind Envoy 10 of them take nothing, and calls are answered as fast as without them.
  - A client without unisono hears the same data with nothing but the contract, and nothing without a token.
  - A contract is refused that puts such a method beside others, gives its question a field, makes it a tool, or has two for one message.

### 6. An agent hears over a stream

- [ ] **`events/stream` of [MCP](https://modelcontextprotocol.io/extensions/events/overview):** the agent keeps a connection open, and the events come into it. [Claude Code](https://code.claude.com/docs/en/mcp#mcp-events) asks or takes a stream, and no call back.
  - **Each question goes to the method in the name of the agent,** through all extensions, and only then the stream takes a place. When the token has run out, the stream ends, and the agent comes again with a new one.
  - **How the events come into the stream, and whose they are,** the plan of this task says. It is not decided, and a subscription between components has nothing to do with it.
  - **Streams stand back behind ordinary calls,** and take only a part of the places.
  - **One limit for the program says how many streams there are.** They take no place of the calls. There is none for each caller, so one may take them all. Whoever comes above it gets the error that the specification has for it, `ResourceExhausted`.
  - **Its time is not that of a call,** which is 60 seconds at most.
  - **In Go we answer it ourselves.** By their code, rmcp turns an answer into a stream by itself and go-sdk 1.9.1 does so for none of our methods: look first whether that is still so, and try it.

- [ ] _Show first:_ **a program lets go of its streams before its proxy stops.** Now [the proxy stops first](ARCHITECTURE.md#a-program) and waits until no call is left, and with streams that stay open that never comes. So the program needs an earlier word. Each stream then gets its last message, with its mark, and new ones are not taken any more.
  - **Everybody who runs a program sees this,** so nothing of it is written before the owner's yes.
  - **ARCHITECTURE.md says which times of Envoy have to be longer.** By itself it ends an answer after 15 seconds.

  **Done when** these pass:
  - Claude Code hears over the stream that the book is back, and goes on from its mark after the connection has broken.
  - The source runs in two copies, and an event of one comes into a stream that is open at the other.
  - As many streams are open as the limit allows, an event wakes all of them, and an ordinary call is answered all the same. One more stream gets the error.
  - A program with open streams stops as soon as its calls are done, and behind Envoy too. After the start nothing is lost.

### 7. An event has a name for people

- [ ] _Show first:_ **a contract gives an event a title,** beside its name in `(unisono.mcp.v1.event)`. MCP has [`title`](https://github.com/modelcontextprotocol/ext-events/blob/main/specification/beta/events/events.mdx) for it, and a client that gets none shows the `name`, such as `order.decided`. We write none.
  - **Look first whether Claude Code shows it at all,** where a person allows a subscription. Seen once, on 2026-12-30, that window had the name of the event, that of the server, a line by Claude itself and the fields with their values. If it does not show a title, this waits until it does.

  **Done when** a person reads the title in that window, and an event without one is described as it is now.

### 8. A foreign program subscribes over a stream

- [ ] _Show first:_ **a program without unisono gets the data of a subscription by [Server-Sent Events](https://html.spec.whatwg.org/multipage/server-sent-events.html),** the same that a component of ours gets. What comes whoever publishes decides. How a program subscribes, and what it gets after its connection has broken, the plan of this task says, after task 5.
  - **What task 5 says of the limit, the memory, the life of a stream and the stop** holds here too, and one limit counts the subscribers over every transport.

  **Done when** a program without unisono has subscribed and gets what a component of ours gets, also after its connection has broken and it has come again, and gets nothing without a token.

### 9. An agent or a foreign program is called back

- [ ] _Show first:_ **whoever subscribes gives an address, and is called there,** signed by [Standard Webhooks](https://www.standardwebhooks.com/). An agent does so by `events/subscribe` of MCP and gets its events; ChatGPT [hears in no other way](https://modelcontextprotocol.io/extensions/client-matrix). A foreign program gets the data of a subscription, as in task 8. The program switches it on.
  - **Look first what ChatGPT takes,** and try it. Its [documentation](https://developers.openai.com/plugins/build/mcp-events), read on 2027-01-01, follows a draft: the server says in another place that it has events, `webhook-id` is the `eventId`, which the specification now forbids, and an error has another number. If it hears nothing from a server that keeps to the specification, the owner decides whether this waits.
  - **How a foreign program subscribes,** the plan of this task says, after task 5. What comes whoever publishes decides.
  - **How the events come to an agent, and whose they are,** is as the plan of task 6 decides it.
  - **That of an agent stands in memory,** and lives no longer than the token that it came with: the source asks the method in the name of whoever has subscribed. They renew it in time, with a new token and their mark. They end it with `events/unsubscribe`, and then nothing comes any more.
  - _Decide:_ where the subscriptions stand when the program runs in several copies. In memory alone each renewal may reach another copy: then all of them call, for as long as the subscription lives, and its end or a new secret reaches only one. Proposed: the application gives functions that keep the subscriptions. Without them a program that calls back runs in one copy, and its documents say so.
  - **The address is checked.** Only `https`, and no redirect is followed. The IP is looked at for each delivery, and the connection goes to that very one. An address inside of the network is refused unless the program names it. Before the first event the address has to confirm that it waits for us.
  - **A refusal is tried again a few times,** and not for ever. With `410` an agent refuses this one event, as MCP says it. A foreign program ends its subscription with it, as Standard Webhooks says it.

  **Done when** an agent gets the same events in all three ways, and a foreign program the same data as a component of ours, with breaks and refusals in the middle. With two copies of the program a subscription that is renewed at one and ended at the other brings each event once, and none after its end. And an inner address is refused, also one whose name points inside only after the subscription, and one that has not confirmed gets nothing.

## Agents side by side

It is [what the framework is made for](README.md#why-it-is-made), and nobody knows yet whether it succeeds. What helps them is built: names of errors that the compiler knows, stand-ins for neighbours that are not written yet, a check for changes that break callers, skills. The rest can only be seen in an application, so it is not on the list.

- [ ] **The skills are tried,** when several agents write the next components of an application. They are good when an agent that has nothing but them makes a component that passes every check. What goes wrong there comes back into the [skills](skills), or better into a check.
- [ ] **It is measured,** only on the word of the owner, because it costs money. The same task, several components that need each other, is given to several agents at once, with the framework and without it. What counts: which tests that they have not seen pass, what a review finds, how often one breaks the work of another, how long it takes and what it costs. When there is no difference, the framework has missed what it is made for, and that is said here.

## What waits for its case

Nothing here is begun before its case is there, or the owner asks for it.

| What | When |
| --- | --- |
| _Decide:_ how a program proves to its neighbours who it is. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. The [token of its own](ARCHITECTURE.md#an-extension) is one half of it | before an application has a second program |
| _Decide:_ the word for a component that another one calls, now "neighbour". A new word breaks every program, so later is dearer | before a second application |
| In JSON a program in Rust refuses the whole answer when it holds a value of an enum that is newer than the program. In the binary form of proto it does not | a program in Rust that calls another over MCP |
| _Show first:_ a component says in its own words how its long work stands, such as "40 of 212 are done". Now an agent gets only the comment of the state. MCP has room for any text, `statusMessage` of a [task](https://modelcontextprotocol.io/extensions/tasks/overview), and Claude Code [shows it](https://code.claude.com/docs/en/mcp) in `/tasks`; whether the agent itself gets it is not tried. Proposed: an option marks one field of the answer, its text goes there while the work goes on, and without a text the comment does; a field that is no text or has no longest length is refused, and so is a second one | an application in which a person has to see how long work gets on |
| Methods that stream | an application that needs one |
| A component hears the events of a foreign server of MCP, such as a mailbox or a payment system | an application that waits for events of a foreign system over MCP. It will probably come soon |
| A program that sleeps is woken by what it has subscribed to | an application with a program that sleeps |
| A check for the tests of an application: many write into the journal of a method for agents at once, and it fails when a reader with a mark has missed something. A number from a sequence of the database is given before the transaction ends, so a late one shows behind a mark that has gone past it | an application whose agents hear events out of a database |
| Subscriptions through a broker such as Kafka, or over a WebSocket | an application that needs one of them |
| Several addresses of MCP in one program, each with the components that the program names for it. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address. Different people need none of it: each sees [what is for them](ARCHITECTURE.md#an-extension) | two components with a tool of the same name, or a person who wants to give an agent only a part of what they may use themselves |
| Sign-in takes other algorithms than RS256 | an issuer that needs one |
| A program says how long it waits for an answer of the issuer, or of whoever decides about the rights. Now it is 3 seconds for each, a number in the code | one that needs longer, or calls that cannot wait so long |
| Whoever decides about the rights hears more than who asks, by which program and for what: the groups that stand in the token, or in the `context` of AuthZEN the time or the address | one that decides by it and does not know it itself |
| _Show first:_ a function of the application that decides about the rights, `Authz::by`, gets all questions for a list at once. Now it is called once for each permission in the list, one after the other | an application whose function asks somebody over the network, who could answer them together |
| _Show first:_ the issuer, and whoever decides about the rights, get `traceparent` with each question, so that their own steps stand in the chain of the call. Now the issuer hears of no chain, and the other gets its number as `X-Request-ID`. This needs a new function of the library: the extensions do not know the number of their own step, only `unisono-telemetry` does | an application where one of them sends its steps to the same collector |
| _Show first:_ a program says for whom its [own token](ARCHITECTURE.md#an-extension) is meant and what it may do with it, `resource` of [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707) and `scope`. Now the issuer decides both by the client | an issuer that gives no token that the neighbours take unless it is told |
| The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again | options that others put beside theirs |
| _Decide:_ the crates on crates.io. The tag of git is enough to take them | somebody who cannot take them from git |
| _Decide:_ whether MCP is offered to the projects of Connect | it has proven itself in an application |

## Where proto gets in the way

_Decide:_ whether the contracts are written in Smithy, and one program of ours makes the proto from them. Everything below the proto stays as it is, so this can be done at any time, and now it would be one layer more for the same meaning. The table is what to decide by, when three or four real contracts are written. [How it is kept](.claude/rules/where-proto-hinders.md).

| What the contract wants to say | What proto needs for it | In Smithy | Where |
| --- | --- | --- | --- |
| Several fields have the same limits, such as the number of a book | The limits again at each field. protovalidate can give a rule a name, `(buf.validate.predefined).cel`, and that helps in part: both descriptions tell its words, but the longest length stands at each field all the same, the check for changes that break does not look into it, and for a program in Go it has to stand in the package of the contract | One type with its limits, used by its name | the example, an application |
| One of these values, and no other | A value zero that means nothing, and at each field a rule that refuses it | An enum has only the values that mean something | the example, an application |
| The field is always there | `(buf.validate.field).required = true` at almost every field of an answer, longer than the field itself. The code in Rust has an `Option` all the same, so the logic says what to do when it is not there, and that never happens. `features.field_presence = LEGACY_REQUIRED` gives plain types, and does not help: with buffa 0.9.2 a field that was not sent is then empty or zero, and no check finds it. In Go only what is made is longer, `proto.String("…")` at each field; what has come is read as it is, `GetTitle()` | `@required`, and code in which the field is always there | the example, an application |
| A list in an option, such as the errors of a method | The whole option again for each item | A list | the example, an application |
| A method tells events: it takes a mark and a limit, and gives the events and the next mark | The names of the fields, `after`, `limit`, `events`, `mark`, `event_id` and `happened_at`, stand in a comment of the option, and our program looks whether they are there | `@paginated` names the fields of the mark, of the limit and of the list, and is refused when they do not fit | the example |
| A permission is about one thing, whose number a field of the input has | The name of the field as a text in the option of the method. proto does not look whether it is there, so our rule and our extension do | `@resourceIdentifier` at the field itself | the example |
| A method needs a permission, or says that it needs none | A `oneof` of a name and a `bool`, of which `false` says nothing and is refused by our rule | A union, in which "nothing" is a choice without a value | the example |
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
