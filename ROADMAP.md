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

### Events between components

Tasks 2 to 9 are one work, decided by the owner on 2027-01-01. What holds for all of them stands here:

- **An event is a line in the journal of its source,** read by a method of the contract: what is new since my mark. The listener keeps the mark, together with its own work. unisono still has no database and no broker.
- **Three ways for an agent and for a foreign program, and whoever subscribes chooses:** to ask, to keep a connection open, to be called back. All three bring the same events of the same method. Whose events somebody hears the method decides, by the name in which it is asked.
- **A component has one way,** its function that is called with the events in it: at once when the source is in the same program, and over the network as often as the library asks for it.
- **Events are a simple transport, and no broker.** Promised: no event is lost as long as the source keeps its journal, the order within one journal holds, and an event may come twice. Never: copies of a program that agree among themselves, a library that chooses which of them gets an event, that keeps events or divides a journal.
- **An answer has one mark, and it stands behind all of its events.** As long as not all of them have arrived, the mark before holds: a break brings some twice, and `event_id` tells them, but none is lost. A mark of its own for each event was looked at and left out: it is one more field in every event, and can still be added as one that may be missing.
- **Each task is for Go and Rust, and ends with a commit of its own.** The skills change in it too: whoever writes a component reads nothing else.
- **The example is a book that comes back:** Anna waits for it, Ben brings it back, Anna hears of it.
- **If we are wrong,** it costs most at the options of task 2, for every contract with an event has to change then, and at the functions of tasks 3 and 4, for components are written against them. The way out is a release that breaks, and there are few applications yet. All of it stands on the journal as a method, and that one is the cheapest to leave: it is an ordinary method, and somebody who passes events on to a broker reads it like any other listener. A stream, a call back or the checks can be taken out again without touching a contract or a component.

### 2. An event without MCP

- [x] **A contract says that a method tells an event, and says apart from it whether agents may subscribe.** Before, `unisono.mcp.v1.event` said both, so an event that only a neighbour hears could not be written. The owner has agreed to this form:

  ```proto
  option (unisono.event.v1.tells) = { name: "order.decided" };
  option (unisono.mcp.v1.event) = true; // only when agents may subscribe too
  ```

  - **`delivery` goes out of the contract.** To be asked and to keep a connection open the library can do for every event. To call back needs a way out of the program, so the program switches it on. Whoever subscribes still reads in `events/list` what there is.

  - **It breaks every contract with an event,** so it comes before the others. The rules for the form of such a method move to `tells`, and `unisono.mcp.v1.event` without it is refused.

  **Done when** a neighbour hears an event that is not marked for agents, and an agent finds it in no list. An agent hears those that are marked as it does now.

### 3. A component listens to another one

- [x] _Show first:_ **a component hears the events of another one,** in the same program or in another, by asking. It gives three functions: where its mark is, what to do with what is new, and how to begin. The library asks, goes on, tries again and stops.
  - **The mark moves in the same transaction as the work.** The function gets the mark that was asked with and the new one. Of two copies that got the same events, the one that moves the mark first has done the work. The other one finds another mark there than the one that it has asked with, and leaves it.
  - **Each listener has a mark of its own,** for its event and for its choice. Two that share one lose events in silence: one moves the mark, and the other takes that for a copy of itself. Another choice is another mark, and begins anew.
  - **When two copies meet at the mark,** a database may send one of them away, with `40001` or `40P01`. That is no failure. The code of the component tells it from one, because unisono knows no database, and does the same transaction once more. The trial has shown that it is not enough to say there that the mark has not moved: somebody else who changes the same rows may be in the way too, and then the library waits longer and longer for a copy that is not there.
  - **The first mark is kept before anything else.** To begin is the same as to go on when the source no longer knows the mark: the library takes a fresh one, and the function then looks how things stand and keeps that together with the mark. The other way round it would miss what happens in between. A mark that only moves, without an event, is given to be kept too. If it stood in memory alone, a restart would lose what came before the first event.
  - **After a failure it asks for one event,** and for twice as many after each success. So what comes before a bad event is done, and is not done again with it. The pause grows from a second to a minute while it fails.
  - **The program says in whose name it listens,** with its [own token](ARCHITECTURE.md#an-extension), for nobody has called. What happens without one is shown too: a source for callers who are signed in refuses it.
  - **Not every event is one for components.** `order.decided` gives each caller only what is theirs, so a component hears nothing of it, and no error says so. `book.returned` belongs to nobody and hides nothing, so whoever is signed in hears it. One that says something of a person and is for components asks for a [permission](ARCHITECTURE.md#who-may-do-what), and who does not have it is refused. That also keeps others out when the source is open because the listener lives in another program. The skill says it.
  - **The listener says which events it wants,** with the other fields of the question, in the types of the contract. `after` and `limit` belong to the library: whoever sets them is told so at the start.
  - **Listeners come and go while the program runs.** An application for many organisations has the same listener once for each, with a mark of its own. So there is a function that listens until it is told to stop, and `listen` is the short form of it, for as long as the program answers. What the application puts around it, a `context` in Go and a `task_local` in Rust, is there for the question and for all three functions. One that stops or fails touches no other, and a program that stops waits for all of them.
  - **A question that the source refuses ends the listener with that error:** there is no such book, or the choice is wrong, and to ask again changes nothing. When the source is away, or has not got the permission or the method yet, as while programs are replaced, the listener goes on trying. The short form has nobody to give the error to, so it says it in the log and tries again after a minute.
  - **The listener says how many events it takes at once and how often it asks.** By itself it takes as many as the contract allows, and asks a second after an answer that was not full, and at once after a full one.
  - **The program says who listens to whom,** and writes it into the log when it starts. To listen to a method that tells no event does not compile in Rust, and keeps a program in Go from starting.
  - **The work of a listener does not pass the extensions,** for nobody has called. It gets a line in the log, a step in the chain, an end in time and a guard against a panic all the same.
  - **On an event that fails again and again the listener stays,** and says so loudly in the log. Only the logic may pass over it.
  - **In the example** come `ReturnCopy`, the return of a book in the loans, and two events. `ListReturnedBooks` tells `book.returned`, with the number of a book to choose by, to agents and to components. `ListNewLoans` of the loans tells `loan.begun`, who has which book, and asks for the permission `loans.hear`: it is for components only. A new component, the notices, hears both. It writes to those who wait for a book, and to those who have got one until when they have it. Its letters are an event for the agent of each reader, for those who wait long. It keeps the marks and the letters together in a file.
  - **The skill shows in code how the work and the mark are kept in one transaction of a database,** for the example has none, and how a second copy finds that it was too late. What stands there is tried against a real database first.
  - **README.md** no longer says that there are no events between components.

  **Done when** these pass, with source and listener in one program, in two, and in two of different languages:
  - Ben brings the book back, and a letter to Anna is written.
  - The listener is stopped in the middle and starts again: nothing is lost, and nothing is done twice.
  - Two copies of the listening program run at the same time, and each piece of work is done once.
  - The listener is stopped before it has heard of anything, Ben brings the book back, and after the start the letter is written.
  - Anna waits for one book with its number, and her agent hears of that one and of no other.
  - A listener for a book that is not there ends with the error of the source. One whose source is away, refuses it or has not got the method goes on, and hears as soon as that is over.
  - The same listener runs for two organisations, and a third one comes while the program runs. Each has its own mark, and sees in the question and in its functions whose it is. One stops and one fails, and the third hears on.
  - A book that the library does not have is an error at once. Nobody hears anything without a token, and a listener without the permission is refused and does not wait in silence.

  **Measured by hand, no part of the gate:** one listener with the same settings keeps up with 10 events in a second and with 10,000, with up to 1000 in an answer, in Go and in Rust. Two copies of it keep their marks in PostgreSQL and in YugabyteDB as the skill shows, and under that load each event is done once. Done on 2027-01-01, with PostgreSQL 18.7 and YugabyteDB 2026.1.3.3, while one of the two copies was stopped and started again and something else changed the same rows: each event once, at every isolation level but one. At 10,000 a second 99 of 100 events were done within 30 ms with PostgreSQL and within 120 ms with YugabyteDB. The one is `SERIALIZABLE` in YugabyteDB while something else changes the same rows all the time: nothing is lost or done twice, but hardly anything gets through.

### 4. Inside one program an event comes at once

- [ ] _Show first:_ **a listener in the program of its source is called at once, with the events in its hands.** One step, and not a signal and then a question. Decided by the owner on 2027-01-01, in place of a question that waits. In the source it is one line:

  ```go
  returned, err := program.Teller("book.returned") // where the program is put together
  shelf := books.NewShelf(returned)

  err = tx.Commit(ctx) // in ReturnCopy
  s.returned.Tell()
  ```

  ```rust
  let shelf = Shelf::new(program.teller::<ListReturnedBooks>()?); // where the program is put together

  let committed = transaction.commit().await; // in return_copy
  self.returned.tell();
  ```

  - **The source says in one line, after its commit, that something has happened.** It gets a small value for it from the program, which only sets a mark for the library: it waits for nobody, gives no error, and the source does not know whether anybody hears. The empty value tells nobody, for the tests of a component.
    - **It tells before it looks at what came of the commit:** that may have gone through although its answer was lost. To tell for nothing costs one question.
    - **It tells when the event can be read,** and with the journal of the skill that is from the commit on. With a journal that holds an event back, as long as an older transaction is open, whoever makes it readable tells, also after a transaction that came to nothing.
    - **What counts is the name of the event.** When a program answers two versions of a contract, both of their methods tell it, and the listeners of both are called.
  - **The component that listens stays as it is, word for word,** wherever its neighbour lives. `heard` has the events, and there is nothing more to call. Only the program and the library know whether the neighbour is near, and the log says it at the start. In Go the question itself finds it out, on its way through the client that the program has given. A function that is no such client is asked as over the network.
  - **The library takes the events from the journal of the source, from the mark of the listener on,** and not out of the hand of the source. One copy of the program writes event 6 and is killed, and another one writes event 7: if only the 7 were handed on and the mark moved, nobody would ever hear of the 6. For the same reason a listener gets first, when its program starts, what has come since its mark.
  - **There is no timer inside a program,** not even to be safe. While nothing happens the library does not ask the source once. After an error of `heard` it tries again after a pause, as now, and a new event does not make that pause shorter.
  - **What comes while `heard` works is not lost:** the next call of it brings all that there is by then, up to `limit`, and then at once the rest. Whoever tells twice meanwhile is heard once.
  - **An event that does not concern a listener costs it a question, and no work.** One event asks for all who listen to it, and each may have chosen others. Now `heard` is called without an event too, only to move the mark, and with a database that is a transaction for each. So the library keeps that later mark in memory and goes on from it, and gives it to `heard` once a minute at most, when it is asked anyway. This holds over the network too.
  - **A program that stops hears to the end what it has written itself.** Its listeners in memory end only when no call from outside and no listener is at work any more, at none of its addresses, and nothing that was told is unheard. At the stop an answer that is not full, or one failure, ends a listener, and so does the time to finish. Else each change of version would leave events lying: the new copy has looked before they were written, and nobody tells it. `ListenUntil` ends with the `ctx` that it gets, so that is one of the organisation, and not the one of the signal that stops the program: the skill says so. An application with a server of its own ends its calls first, and then its listeners.
  - **A listener that wants what is written elsewhere too says so:** `FromElsewhere` in Go, `fn from_elsewhere` in Rust. That is one with a mark for each copy, such as a cache in memory, one that runs in only one of several copies, and one whose source gets its events from another program. Only then the library looks into the journal every `Every`, and calls it at once all the same. By itself it does not.
  - **What remains without that, and ARCHITECTURE.md says it:** an event of which its own copy of the program was not told, or which that one could not work on, lies until one of the copies that hear starts or is told of the next one. It is late, without a bound, and not lost. So it is when a program is killed right after its commit while another copy with the same journal has started before, and when a job or another program writes into the journal.
  - **A source in this program that has never asked for its `Teller` makes `listen` an error,** unless the listener looks by itself: else its events would never come, and nobody would know. One that has it and does not tell, or tells before its commit, the check of task 5 finds.
  - **Over the network nothing else changes:** the library asks every so often, and the answer has the events in it. `every` may be some tens of milliseconds. When a copy of the source falls, the next question goes to another one, by any ordinary balancer, and the listener goes on from its mark.
  - **A component that hears may tell too:** the notices say that a letter is written.
  - **ARCHITECTURE.md** gets the border of it, as above, and "Listening to a neighbour" is written anew: that it asks, after a second, and that no new work begins at the stop is then true only over the network.
  - **The skill says first that each copy of a listening program gets every event over the network,** and three ways out when a thing is to be done once: a mark that all share, moved in one transaction with the work; the listener as a program of its own in one copy, which at a change of version may be two for a moment; or no event but a task, which the event only tells of and a call takes, as `TakeCopy` does, and for a time only when whoever has taken it may fall. This third one it shows in code, two statements of SQL and nothing in the library: to take gives free rows to one for a time and steps over those that somebody else is taking, `FOR UPDATE SKIP LOCKED`, and done deletes a row only for the one who has it now. And it says what that costs: whoever falls after the work and before "done", or is too slow, loses the task to another one, who does it again. So the work has to bear being done twice. When nothing of it fits, or a stream has to be divided among copies, the component takes Kafka inside of its own logic. And a mark of a journal in memory is good only for the copy that has given it.
  - **If we are wrong,** what is dear is the one line in each source. It names no event and no data, and what it is called on is a type of ours, so more can be added without touching it, such as whose journal it is.

  **Done when** these pass, in Go and in Rust:
  - Ben brings the book back, `heard` is called at once with the event in it, and the letter to Anna is written.
  - While nothing happens, the source in the same program is not asked once.
  - Events that come while `heard` works are not lost, and a slow listener does not hold up `ReturnCopy`.
  - A program ends after an event is written and before anybody is told, with a journal that outlives it. After the start the listener hears it.
  - A program is told to stop while a call writes an event: the letter is there before it ends. So it is when the work of one listener is the event of another, with `ListenUntil`, and with two addresses. A listener that fails does not hold up the stop.
  - The same component hears its neighbour in the same program and over the network.
  - A source that has not asked for its `Teller` keeps the program from starting.
  - Two copies of a program have one journal. A listener that wants what is written elsewhere hears the events of both, and another one is not called for those of the other copy until it is told of one of its own.
  - A thousand listeners have each chosen something else, and one event comes: one `heard` is called, and the others none.

  **Tried by hand, no part of the gate,** with PostgreSQL and with YugabyteDB, and killed in the middle of their work: three copies of the source with one journal behind a balancer that gives each question to the next one, and three of the listener; and three copies of one program with both in it. With one mark for all nothing is lost or done twice. With a mark of its own each copy gets everything in its order, for as long as it lives.

### 5. Two checks for the tests of an application

- [ ] _Show first:_ **a bad source and a check of a journal.** The bad source tells events twice, breaks off and forgets what was, and a listener is tried on it, also in two copies at once. The check writes into a journal from many sides at once, and fails when a reader with a mark has missed something, or when the source has not told the library of an event, or has told of it before it could be read.
  - **Why the second one:** a number from a sequence of the database is given before the transaction ends. A late one shows behind a mark that has gone past it, and nobody ever hears of it. The skill says how a place is given after the event can be seen.

  **Done when** the bad source finds a listener that keeps its mark apart from its work, and one that moves the mark without looking whether another copy has moved it, and the check finds a journal that is numbered from a sequence, a source that does not tell, and one that tells before its commit.

### 6. An agent hears over a stream

- [ ] **`events/stream` of [MCP](https://modelcontextprotocol.io/extensions/events/overview):** the agent keeps a connection open, and the events come into it. [Claude Code](https://code.claude.com/docs/en/mcp#mcp-events) asks or takes a stream, and no call back.
  - **Each question goes to the method in the name of the agent,** through all extensions, and only then the stream takes a place. When the token has run out, the stream ends, and the agent comes again with a new one.
  - **A new event goes into the open streams at once,** by the `Teller` of task 4. What is written elsewhere a stream finds itself: it asks the method every so often, and the documents tell how often. A source without a `Teller` is heard only so, and the log says it. The mark in its heartbeat is the last one that the method gave.
  - **Those who are woken stand back behind ordinary calls.** One event wakes every stream that hears it, and each asks the method. So they take only a part of the places.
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

- [ ] _Show first:_ **a contract gives an event a title,** beside its name in `unisono.event.v1.tells`. MCP has [`title`](https://github.com/modelcontextprotocol/ext-events/blob/main/specification/beta/events/events.mdx) for it, and a client that gets none shows the `name`, such as `order.decided`. We write none.
  - **Look first whether Claude Code shows it at all,** where a person allows a subscription. Seen once, on 2026-12-30, that window had the name of the event, that of the server, a line by Claude itself and the fields with their values. If it does not show a title, this waits until it does.

  **Done when** a person reads the title in that window, and an event without one is described as it is now.

### 8. A foreign program hears over a stream

- [ ] _Show first:_ **the address of the method answers with [Server-Sent Events](https://html.spec.whatwg.org/multipage/server-sent-events.html)** to whoever accepts `text/event-stream`. After a break the client sends the last mark by itself, in `Last-Event-ID`.
  - **The mark comes first,** before any event, and then with the last event of each answer and with each answer that is empty. Else a client whose connection breaks before the first event would begin with what is new then.
  - **What task 6 says of the mark, the limit, the token and the stop** holds here too.

  **Done when** a program without unisono breaks the connection again and again, also before the first event and in the middle of an answer, and gets every event, and gets none without a token.

### 9. An agent or a foreign program is called back

- [ ] _Show first:_ **whoever subscribes gives an address, and the events come there,** signed by [Standard Webhooks](https://www.standardwebhooks.com/): `events/subscribe` of MCP, and the same for a program without it. ChatGPT [hears in no other way](https://modelcontextprotocol.io/extensions/client-matrix). The program switches it on.
  - **Look first what ChatGPT takes,** and try it. Its [documentation](https://developers.openai.com/plugins/build/mcp-events), read on 2027-01-01, follows a draft: the server says in another place that it has events, `webhook-id` is the `eventId`, which the specification now forbids, and an error has another number. If it hears nothing from a server that keeps to the specification, the owner decides whether this waits.
  - _Decide:_ how a program that knows no MCP subscribes. What it gets is the same.
  - **What wakes it is the same as with a stream:** the `Teller`, and a question every so often.
  - **A subscription stands in memory,** and lives no longer than the token that it came with: the source asks the method in the name of whoever has subscribed. They renew it in time, with a new token and their mark. They end it with `events/unsubscribe`, and then nothing comes any more.
  - _Decide:_ where the subscriptions stand when the program runs in several copies. In memory alone each renewal may reach another copy: then all of them call, for as long as the subscription lives, and its end or a new secret reaches only one. Proposed: the application gives functions that keep the subscriptions, as it does with a mark. Without them a program that calls back runs in one copy, and its documents say so.
  - **The address is checked.** Only `https`, and no redirect is followed. The IP is looked at for each delivery, and the connection goes to that very one. An address inside of the network is refused unless the program names it. Before the first event the address has to confirm that it waits for us.
  - **A refusal is tried again a few times,** and not for ever. With `410` an agent refuses this one event, as MCP says it. A foreign program ends its subscription with it, as Standard Webhooks says it.

  **Done when** all three ways bring the same events to an agent and to a foreign program, and a component hears the same ones, with breaks and refusals in the middle. With two copies of the program a subscription that is renewed at one and ended at the other brings each event once, and none after its end. And an inner address is refused, also one whose name points inside only after the subscription, and one that has not confirmed gets nothing.

### 10. The checks say the same on a busy machine

- [ ] **Nothing of the gate fails because something else runs beside it.** Seen on 2027-01-01, and not mended yet, because the cause comes first:
  - `mise run protos` deletes `.cache/proto` and writes it anew. Whoever reads it at that moment, from another session in the same folder, finds nothing there.
  - Some tests fail now and then when the machine is busy, also with `mise run --jobs 3 gate`. They come when the tests of a package run three times side by side and 40 loops without an end beside them.
    - `TestNothingIsDoneForACallerWhoLeavesBeforeThereIsAPlace`, mostly. Its caller has 600 milliseconds and hangs up after 150, and a busy machine notices that only when the time is over. So the program rightly says `deadline_exceeded`, and the test expects `canceled`. Proposed: the test tries again with more time, as it does already for a call that has not even arrived.
    - `TestAnAgentGetsNoListWhenNobodyCanSayWhatItSees`, `TestTheLogSaysOfACallThatIsOverOnlyWhatHasFailed`, `TestWhoeverCallsHearsInTimeOfAnExtensionThatDoesNotLookAtItsContext`, and in Rust `nothing_is_done_for_a_caller_who_leaves_before_there_is_a_place` and `a_chain_of_calls_ends_in_the_time_of_the_first`. The cause of these is not known yet.

- [ ] **`lint:breaking` names a package that has lost all its messages.** buf 1.76.0 compares them only when the package still has one, so it was silent when `Event` and `Delivery` went out of `unisono.mcp.v1`.

  **Done when** the gate is green ten times one after the other at full width, also with a second `mise run protos` beside it, and a contract that loses its last message is refused.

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
| A component listens to the events of a foreign server of MCP, such as a mailbox or a payment system: the same mark, and the same three functions as with a neighbour | an application that waits for events of a foreign system over MCP. It will probably come soon |
| The source and the listeners of many organisations live in one program, and each event wakes all of them: every one looks into its journal once, and only one of them finds something. Proposed: `Tell` and the listener may say whose journal it is, and then only those are woken | an application in which that can be noticed |
| A program that sleeps between events is woken by a call of the source, and then asks by itself | an application with a program that sleeps |
| Events through a broker such as Kafka, or over a WebSocket | an application that needs one of them |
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
| Agents can subscribe to the event of a method, and only a method that tells one has an event | Two options, and proto does not know that one of them means nothing without the other, so our program looks | The selector of a trait, which refuses it where the other trait is missing | the example |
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
