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

### 11. Whoever decides is asked once for a call

- [x] **A call from outside asks once which permissions whoever calls has,** and its answer, the pass, goes along with it from component to component inside of the program. [How it works](ARCHITECTURE.md#who-may-do-what).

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
- **A foreign program subscribes as a component of ours does:** it calls the same method with any client of Connect or gRPC, or is called back, task 9. What comes whoever publishes decides, and we demand no field of them.
- **Events for agents,** tasks 6, 7 and 9, are read by a method of the contract, as MCP wants it: what is new since my mark. An agent chooses among three ways: to ask, to keep a connection open, to be called back. All three bring the same events of the same method. Whose events an agent hears the method decides, by the name in which it is asked.
  - **An answer has one mark, and it stands behind all of its events.** As long as not all of them have arrived, the mark before holds: a break brings some twice, and `event_id` tells them, but none is lost.

Each task is for Go and Rust, and ends with a commit of its own. The skills change in it too: whoever writes a component reads nothing else. The example is a book that comes back: Anna waits for it, Ben brings it back, and a letter to Anna is written.

Tasks 2 and 3, a mark of events apart from MCP and a listener that asks its neighbour again and again, are taken back by task 4. No release has had them.

### 4. A component subscribes to what another one publishes

- [x] **Inside one program.** Task 5 has put one way for memory and for the network in its place. No release has had it.

### 5. A component subscribes over the network as in memory

- [x] **A subscription is an ordinary method that streams its answers,** in one program and between two. [How it works](ARCHITECTURE.md#a-component-subscribes-to-another-one), and [how it looks](skills/unisono-component/SKILL.md#publishing-and-subscribing). Why it is so:
  - **We add no rule of our own to such a method.** Names, fields of the question, `callers`, `to_call` and limits are as for any other, and the code that Connect generates is the interface for a foreign program too.
  - **While a stream lasts, nothing is missing in it.** Whoever is too slow hears of it by the end of the stream, and not by a hole in the middle that only the log knows of.
  - **The messages are not held to the limits of the contract.** That would take as long as all the rest. It is the one exception to what we say of answers, and every document that promises the check names it.
  - **In one program the message does not go through Connect,** which would pack it into an envelope and read it again, and take twice as long as all the rest. It is the one place where memory has a way of its own.
  - **The price in memory,** against a queue for each subscriber without a method in between, measured on 2027-01-02: a message to one subscriber takes 2.1 microseconds in Go and 1.3 in Rust, where it took 1.8 and 0.9, and as many of them go through. With 20 subscribers the first has it after 5 to 7 and 6 microseconds instead of 12 and 16, and each gets 1.6 and 3 times as many a second.
  - **If we are wrong,** the contract is what is hard to take back: after a release a method that streams stays until a new version of the package. The rest is the loop in the method and the line where the program is put together.

  **Done when** tests show for memory, HTTP/1.1, HTTP/2 and gRPC, in Go and in Rust: the letter is written at once; the order holds; a stream lives longer than a call may; a break and three copies are heard again; one that takes nothing slows nobody down; a stop loses nothing; and nobody hears without the right. Once by hand behind Envoy: 6 minutes of silence, and a stop.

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

### 9. An agent or a foreign program is called back

- [ ] _Show first:_ **whoever subscribes gives an address, and is called there,** signed by [Standard Webhooks](https://www.standardwebhooks.com/). An agent does so by `events/subscribe` of MCP and gets its events; ChatGPT [hears in no other way](https://modelcontextprotocol.io/extensions/client-matrix). A foreign program gets what the method of a subscription streams. The program switches it on.
  - **Look first what ChatGPT takes,** and try it. Its [documentation](https://developers.openai.com/plugins/build/mcp-events), read on 2027-01-01, follows a draft: the server says in another place that it has events, `webhook-id` is the `eventId`, which the specification now forbids, and an error has another number. If it hears nothing from a server that keeps to the specification, the owner decides whether this waits.
  - **How a foreign program subscribes,** the plan of this task says. What comes whoever publishes decides.
  - **How the events come to an agent, and whose they are,** is as the plan of task 6 decides it.
  - **That of an agent stands in memory,** and lives no longer than the token that it came with: the source asks the method in the name of whoever has subscribed. They renew it in time, with a new token and their mark. They end it with `events/unsubscribe`, and then nothing comes any more.
  - _Decide:_ where the subscriptions stand when the program runs in several copies. In memory alone each renewal may reach another copy: then all of them call, for as long as the subscription lives, and its end or a new secret reaches only one. Proposed: the application gives functions that keep the subscriptions. Without them a program that calls back runs in one copy, and its documents say so.
  - **The address is checked.** Only `https`, and no redirect is followed. The IP is looked at for each delivery, and the connection goes to that very one. An address inside of the network is refused unless the program names it. Before the first event the address has to confirm that it waits for us.
  - **A refusal is tried again a few times,** and not for ever. With `410` an agent refuses this one event, as MCP says it. A foreign program ends its subscription with it, as Standard Webhooks says it.

  **Done when** an agent gets the same events in all three ways, and a foreign program the same data as a component of ours, with breaks and refusals in the middle. With two copies of the program a subscription that is renewed at one and ended at the other brings each event once, and none after its end. And an inner address is refused, also one whose name points inside only after the subscription, and one that has not confirmed gets nothing.

### 12. In Rust a function that decides asks a neighbour as in Go

- [ ] **The function of `Authz::by` asks a component of its program in the name of whoever calls,** wherever the call comes from. In Go it does. In Rust it does so only when a component has called: for a call from outside it asks in nobody's name and hears `unauthenticated`, unless it asks in that of the program, `own.during(…)`. And when several neighbours wait for the same answer, it has the time of the first one who needed it, and all hear `unavailable` when that one was in a hurry. Found on 2027-01-02. The cause: what the work of a call knows of it is there only when its logic begins, and the function is asked before.

  **Done when** the same test passes in both languages: a function that asks a neighbour, for a call from outside, over the memory and from two neighbours at once of which the first has little time.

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
| A method that takes a stream from whoever calls | an application that needs one |
| A component hears the events of a foreign server of MCP, such as a mailbox or a payment system | an application that waits for events of a foreign system over MCP. It will probably come soon |
| A program that sleeps is woken by what it has subscribed to | an application with a program that sleeps |
| A check for the tests of an application: many write into the journal of a method for agents at once, and it fails when a reader with a mark has missed something. A number from a sequence of the database is given before the transaction ends, so a late one shows behind a mark that has gone past it | an application whose agents hear events out of a database |
| Subscriptions through a broker such as Kafka, or over a WebSocket | an application that needs one of them |
| Several addresses of MCP in one program, each with the components that the program names for it. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address. Different people need none of it: each sees [what is for them](ARCHITECTURE.md#an-extension) | two components with a tool of the same name, or a person who wants to give an agent only a part of what they may use themselves |
| Sign-in takes other algorithms than RS256 | an issuer that needs one |
| A program says how long it waits for an answer of the issuer, or of whoever decides about the rights. Now it is 3 seconds for each, a number in the code | one that needs longer, or calls that cannot wait so long |
| Whoever decides about the rights hears more than who asks, by which program and for what: the groups that stand in the token, or in the `context` of AuthZEN the time or the address | one that decides by it and does not know it itself |
| Whoever decides about the rights is asked first only for the permission of the method that is called, and for the others when a neighbour needs one. Refused on 2027-01-02: a call with neighbours would be two questions, also to a function of the application | a program with about 50 permissions that asks a service such as OpenFGA under load |
| _Show first:_ while a stream lasts, it is asked from time to time whether whoever has opened it still may, and only that of somebody who may not any more is ended. Now it is asked once, when the stream begins. What is missing: an extension cannot end a stream that is on its way. Refused: to end a stream with its token. A token lives for minutes, and at each seam messages would be lost or come twice. An agent that hears [events](#6-an-agent-hears-over-a-stream) is another case: it comes again with its mark and loses nothing | a method that streams is opened to people, or to programs of others |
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
