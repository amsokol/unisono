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
- **Three ways, and whoever subscribes chooses:** to ask, to wait on a connection that stays open, to be called back. All three bring the same events of the same method, to an agent, to a component and to a foreign program. Whose events somebody hears the method decides, by the name in which it is asked.
- **An answer has one mark, and it stands behind all of its events.** As long as not all of them have arrived, the mark before holds: a break brings some twice, and `event_id` tells them, but none is lost. A mark of its own for each event was looked at and left out: it is one more field in every event, and can still be added as one that may be missing.
- **Each task is for Go and Rust, and ends with a commit of its own.** The skills change in it too: whoever writes a component reads nothing else.
- **The example is a book that comes back:** Anna waits for it, Ben brings it back, Anna hears of it.
- **If we are wrong,** it costs most at the options of task 2, for every contract with an event has to change then, and at the functions of tasks 3 and 5, for components are written against them. The way out is a release that breaks, and there are few applications yet. All of it stands on the journal as a method, and that one is the cheapest to leave: it is an ordinary method, and somebody who passes events on to a broker reads it like any other listener. A stream, a call back or the checks can be taken out again without touching a contract or a component.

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

### 4. Two checks for the tests of an application

- [ ] _Show first:_ **a bad source and a check of a journal.** The bad source tells events twice, breaks off and forgets what was, and a listener is tried on it, also in two copies at once. The check writes into a journal from many sides at once, and fails when a reader with a mark has missed something.
  - **Why the second one:** a number from a sequence of the database is given before the transaction ends. A late one shows behind a mark that has gone past it, and nobody ever hears of it. The skill says how a place is given after the event can be seen.

  **Done when** the bad source finds a listener that keeps its mark apart from its work, and one that moves the mark without looking whether another copy has moved it, and the check finds a journal that is numbered from a sequence.

### 5. A question that waits

- [ ] _Show first:_ **whoever asks what is new can wait for it,** with the header [`Prefer: wait=20`](https://www.rfc-editor.org/rfc/rfc7240#section-4.3). The answer comes as soon as there is something, or says after that time that there is nothing. A listener does so by itself.
  - **The library waits, and not the method.** A question gives its place back while it waits, and takes one again to ask the method. The source rings when something is new, or the library looks into its journal, once for all who wait.
  - **To look into the journal for all is a function of its own.** The method cannot do it, for it gives each caller only what is theirs. A ring is heard only in its own copy of the program. In another one the event is found when the library looks, and how often it does is a number that the documents tell.
  - **A component may say whether an event concerns a question,** by a function with the same condition as its method. It gets the event as the journal has it, the question and who asks: the message of the contract often does not say whose it is. Then only those are woken whom it concerns. Without the function all are.
  - **Those who are woken stand back behind ordinary calls.** They take only a part of the places, and what rings while a question is on its way to the method counts once.
  - **First a trial:** whether a function for each pair of event and question bears the numbers below. If not, the owner hears of it before the interface is shown.
  - **A mistake in that function may make an event late, and never lose it.** So the mark that somebody gets comes only from an answer of the method, and never from what was read for all.
  - **Those who wait have a limit of their own,** for the program and for each caller: they take no place, so one caller could open as many as they like. Whoever comes above it is answered at once, without an error. Who the caller is only an extension knows, so how it says that is shown too.
  - **A program of our own may need a higher limit.** One that listens for a thousand organisations is one caller with a thousand questions for its source. To be answered at once would make it ask with pauses, and nobody would notice. So it is shown how the source gives a caller a higher limit, and both sides say in the log when somebody has come to it.
  - **An answer says whether the source has waited,** with the header [`Preference-Applied`](https://www.rfc-editor.org/rfc/rfc7240#section-3). When it has not, because it cannot or lets nobody wait any more, the listener asks again after a pause, not without end.

- [ ] _Show first:_ **a program lets go of those who wait, before its proxy stops.** Now [the proxy stops first](ARCHITECTURE.md#a-program) and waits until no call is left, and with streams that stay open that never comes. So the program needs an earlier word. Those who wait then hear "nothing new" at once, new questions do not wait, and a listener ends the work that it has and asks no more. An answer that gets lost does no harm: the mark has not moved.
  - **Everybody who runs a program sees this,** so nothing of it is written before the owner's yes.
  - **ARCHITECTURE.md says which times of Envoy have to be longer.** By itself it ends an answer after 15 seconds.

  **Done when** these pass:
  - 5000 wait, each for a book, and 500 books come back that none of them waits for: the method is not asked again for anybody who waits, and an ordinary call is answered as if nobody waited.
  - 5000 wait for all that is theirs, and one of them gets something: only that one is woken.
  - Without the function one event wakes all 5000, and an ordinary call is answered all the same.
  - With a function that always says no, a listener hears every event all the same, only later.
  - The source runs in two copies, and an event of one is heard by whoever waits at the other.
  - One caller above their limit is answered at once, and another one still waits.
  - A listener at a source that cannot wait asks with pauses.
  - A program with waiting questions and a listener in the middle of its work stops as soon as that work is done, and after the start nothing is lost or done twice.

  **Measured by hand, no part of the gate,** in Go and in Rust: the numbers of task 3 with the same settings, and then 10,000 events in a second while 5000 wait. The function is called for each pair then, 50 million times in a second.

### 6. An agent hears over a stream

- [ ] **`events/stream` of [MCP](https://modelcontextprotocol.io/extensions/events/overview):** the agent keeps a connection open, and the events come into it. [Claude Code](https://code.claude.com/docs/en/mcp#mcp-events) asks or takes a stream, and no call back.
  - **Each question goes to the method in the name of the agent,** through all extensions, and only then the stream takes a place. When the token has run out, the stream ends, and the agent comes again with a new one.
  - **The stream asks now and then without a ring too.** The mark in its heartbeat is the last one that the method gave.
  - **It counts in the limit of those who wait.** The specification takes streams out of a general limit of requests and has an error for one of their own, `ResourceExhausted`.
  - **Its time is not that of a call,** which is 60 seconds at most.
  - **In Go we answer it ourselves.** By their code, rmcp turns an answer into a stream by itself and go-sdk 1.9.1 does so for none of our methods: look first whether that is still so, and try it.
  - **When the program lets go of those who wait,** each stream gets its last message.

  **Done when** Claude Code hears over the stream that the book is back, and goes on from its mark after the connection has broken. With a function that always says no, every event comes all the same. A program with open streams stops as in task 5.

### 7. An event has a name for people

- [ ] _Show first:_ **a contract gives an event a title,** beside its name in `unisono.event.v1.tells`. MCP has [`title`](https://github.com/modelcontextprotocol/ext-events/blob/main/specification/beta/events/events.mdx) for it, and a client that gets none shows the `name`, such as `order.decided`. We write none.
  - **Look first whether Claude Code shows it at all,** where a person allows a subscription. Seen once, on 2026-12-30, that window had the name of the event, that of the server, a line by Claude itself and the fields with their values. If it does not show a title, this waits until it does.

  **Done when** a person reads the title in that window, and an event without one is described as it is now.

### 8. A foreign program hears over a stream

- [ ] _Show first:_ **the address of the method answers with [Server-Sent Events](https://html.spec.whatwg.org/multipage/server-sent-events.html)** to whoever accepts `text/event-stream`. After a break the client sends the last mark by itself, in `Last-Event-ID`.
  - **The mark comes first,** before any event, and then with the last event of each answer and with each answer that is empty. Else a client whose connection breaks before the first event would begin with what is new then.
  - **What task 6 says of the mark, the limit, the token and the stop** holds here too.

  **Done when** a program without unisono breaks the connection again and again, also before the first event and in the middle of an answer, and gets every event, gets none without a token, and gets every one with a function that always says no.

### 9. An agent or a foreign program is called back

- [ ] _Show first:_ **whoever subscribes gives an address, and the events come there,** signed by [Standard Webhooks](https://www.standardwebhooks.com/): `events/subscribe` of MCP, and the same for a program without it. ChatGPT [hears in no other way](https://modelcontextprotocol.io/extensions/client-matrix). The program switches it on.
  - **Look first what ChatGPT takes,** and try it. Its [documentation](https://developers.openai.com/plugins/build/mcp-events), read on 2027-01-01, follows a draft: the server says in another place that it has events, `webhook-id` is the `eventId`, which the specification now forbids, and an error has another number. If it hears nothing from a server that keeps to the specification, the owner decides whether this waits.
  - _Decide:_ how a program that knows no MCP subscribes. What it gets is the same.
  - **A subscription stands in memory,** and lives no longer than the token that it came with: the source asks the method in the name of whoever has subscribed. They renew it in time, with a new token and their mark. They end it with `events/unsubscribe`, and then nothing comes any more.
  - _Decide:_ where the subscriptions stand when the program runs in several copies. In memory alone each renewal may reach another copy: then all of them call, for as long as the subscription lives, and its end or a new secret reaches only one. Proposed: the application gives functions that keep the subscriptions, as it does with a mark. Without them a program that calls back runs in one copy, and its documents say so.
  - **The address is checked.** Only `https`, and no redirect is followed. The IP is looked at for each delivery, and the connection goes to that very one. An address inside of the network is refused unless the program names it. Before the first event the address has to confirm that it waits for us.
  - **A refusal is tried again a few times,** and not for ever. With `410` an agent refuses this one event, as MCP says it. A foreign program ends its subscription with it, as Standard Webhooks says it.

  **Done when** all three ways bring the same events to an agent, to a component and to a foreign program, with breaks and refusals in the middle. With two copies of the program a subscription that is renewed at one and ended at the other brings each event once, and none after its end. And an inner address is refused, also one whose name points inside only after the subscription, and one that has not confirmed gets nothing.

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
