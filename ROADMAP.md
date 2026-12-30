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

### 1. Nobody holds a program up from outside

It comes first, because it takes no sign-in to do it, and a program that strangers can reach waits for it.

- [x] **A connection on which nothing moves is let go.** A caller who never reads the answer keeps the connection for as long as they like. When the program stops, one of them holds it up for the whole 20 seconds, though no call is at work any more. So does one that has sent half a request, and a client of HTTP/2 that has gone without a word. connect-rust 0.10 has times for the head of a request, for a connection without calls and for the pings of HTTP/2, and none for an answer that nobody takes.
  **Done when** a test with each of these callers sees the connection end by itself, and a program without a call at work stops at once.
- [x] **How many connections there are is limited.** Now ARCHITECTURE.md leaves that to a gateway. The checks of health come to the same address, so say to the owner what becomes of them when all connections are taken. A second port is no answer.
  **Done when** callers who only open connections do not keep out one who calls.
- [x] **The times and sizes of a program can be set.** _Show first._ They are constants: how long a call may take, waits for its place and may still finish when the program stops, how long a connection may be idle, how large a message may be. They become values in code beside `with_calls_at_once`, and those of today stay for whoever sets none.
  **Done when** a program can set every such number that ARCHITECTURE.md names.

### 2. Work that takes longer than a call

- [ ] **An agent hears by itself that long work is done, or that a person has approved it.** The contract has two methods, one that begins the work and one that tells how it stands, and says that they belong together. For an agent that knows [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) they are a task of MCP; for everybody else they stay two methods. The component keeps the state, and the framework none, so who calls is checked at every question. The owner has approved this form:

  ```proto
  rpc OrderBook(OrderBookRequest) returns (OrderBookResponse) {
    option (unisono.mcp.v1.goes_on_in) = "GetOrder";
  }

  enum OrderState {
    ORDER_STATE_WAITING = 1 [(unisono.mcp.v1.goes_on) = true];
    ORDER_STATE_APPROVED = 2;
  }
  ```

  Both answers have the same fields, because MCP wants the outcome in the form of the first one, and what does not fit is refused when the files are written.
  **Done when** Claude Code goes on by itself after a person has approved, and a caller that knows nothing of tasks works as before. The owner looks at it in Claude Desktop, for which the program has to be reached from the internet.

### 3. Answers hold nobody up

- [ ] **Answers that nobody takes hold no more memory than calls may.** A call gives its place back when its work is done, and its answer then waits for whoever calls, for up to 100 seconds. Over HTTP/2 one connection can leave 200 of them, each as large as the method makes it.
  **Done when** a caller who leaves all answers cannot make the program hold more of them than it has places.
- [ ] **An answer that is taken slowly but steadily is never cut off.** The program sees that it moves only when the system takes the next part of it, and Linux takes up to 4 MB at once. So whoever takes 500 KB in a second seems to rest for two of them, and loses the end of an answer of many megabytes when the program stops or another connection needs the place. The system can be told to take less at once, `TCP_NOTSENT_LOWAT`. For that `socket2` becomes a dependency of the library, which the owner has approved; tokio brings it already.
  **Done when** an answer of 8 MB arrives whole at 500 KB in a second, though the program is told to stop meanwhile, or another connection comes when there are as many as may be.

### 4. One time for a whole chain of calls

- [ ] **A neighbour gets no more time than the call that needs it has left.** Now each has 30 seconds by itself, or a change up to 60, so the last one may still work when the first caller has long had an error. A change is carried to its end although its caller has gone, and that stays: what counts for it is the time of its own work.
  **Done when** a chain of three ends in the time of the first call, in memory, over Connect and over MCP. It is wanted before an application has components that call each other.

### 5. A program has a token of its own

- [ ] **A program calls others in its own name,** when no person is behind the call, such as for a job of the night. It gets a token from the issuer by the client credentials of OAuth 2, and has a new one before the old one ends. The owner has approved that this is said for a piece of work, and never happens by itself:

  ```rust
  own.during(async { readers.remind_readers(request).await }).await?;
  ```

  Inside of it the name of the program lies where that of a person lies otherwise: not a token, but what gives one that still holds. `own.get().await` gives a token for what is no neighbour, and one that was refused there can be thrown away. The first application has written this by itself, and nothing in it is its own.
  **Done when** many calls at once ask the issuer only once, an issuer that is away for a moment stops nobody whose token still holds, the secret gets into no log, and the first application can throw its own code away.

### 6. An application is set up on every system

- [ ] **What the [README](README.md#how-to-take-it) gives an application needs no shell.** Its tasks are in bash, and the framework itself has left it, because it is not the same on Linux, macOS and Windows. The owner has decided: the archive brings one more program, and `unisono skills` puts the skills of its version into the application and takes out those that are no more. The protos of others an application puts into itself, and `buf breaking` it runs itself; the README says how, and the framework has no program for them.
  **Done when** an application on Windows without bash has the protos, the skills and the check for breaking changes.

## Agents side by side

It is [what the framework is made for](README.md#why-it-is-made), and nobody knows yet whether it succeeds. What helps them is built: names of errors that the compiler knows, stand-ins for neighbours that are not written yet, a check for changes that break callers, skills. The rest can only be seen in an application, so it is not on the list.

- [ ] **The skills are tried,** when several agents write the next components of an application. They are good when an agent that has nothing but them makes a component that passes every check. What goes wrong there comes back into the [skills](skills), or better into a check.
- [ ] **It is measured,** only on the word of the owner, because it costs money. The same task, several components that need each other, is given to several agents at once, with the framework and without it. What counts: which tests that they have not seen pass, what a review finds, how often one breaks the work of another, how long it takes and what it costs. When there is no difference, the framework has missed what it is made for, and that is said here.

## What waits for its case

Nothing here is begun before its case is there, or the owner asks for it.

| What | When |
| --- | --- |
| _Decide:_ how a program proves to its neighbours who it is. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. The [token of its own](#5-a-program-has-a-token-of-its-own) is one half of it | before an application has a second program |
| TLS to a neighbour, with the certificates that the system trusts. Now only `http://` is taken | a neighbour behind a network that is not trusted |
| _Decide:_ the word for a component that another one calls, now "neighbour". A new word breaks every program, so later is dearer | before a second application |
| In JSON a program in Rust refuses the whole answer when it holds a value of an enum that is newer than the program. In the binary form of proto it does not | a program in Rust that calls another over MCP |
| Go: the library, sign-in and the example, and the limits of the fields, which MCP for connect-go only tells to an agent. It is done when a component in Go calls one in Rust and is called by it, and its example passes the tests from outside | an application with a program in Go |
| Methods that stream | an application that needs one |
| [Events](https://modelcontextprotocol.io/extensions/events/overview) of MCP, by which an agent hears that something has happened. First those that the agent asks for: a method that tells what is new since a mark. It needs no stream. In December 2026 Claude Code takes them only in a terminal and as a trial, and Claude Desktop does not | an application that needs them, and an agent for people that takes them |
| Several addresses of MCP in one program, each with the components that the program names for it. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address | tools for different people that have to stand apart, such as those of an administrator |
| _Decide:_ rights as an extension. A method names the permission that it needs, the extension asks whoever decides, before the work and by the protocol of [AuthZEN](https://openid.net/specs/authorization-api-1_0.html), and no answer is a refusal. The kinds of callers, the roles and the rules about secrets stay with the application | a second application: with one alone its habits would pass for the standard |
| Sign-in takes other algorithms than RS256 | an issuer that needs one |
| The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again | options that others put beside theirs |
| _Decide:_ the crates on crates.io. The tag of git is enough to take them | somebody who cannot take them from git |
| _Decide:_ whether MCP is offered to the projects of Connect | it has proven itself in an application |

## Where proto gets in the way

_Decide:_ whether the contracts are written in Smithy, and one program of ours makes the proto from them. Everything below the proto stays as it is, so this can be done at any time, and now it would be one layer more for the same meaning. The table is what to decide by, when three or four real contracts are written. [How it is kept](.claude/rules/where-proto-hinders.md).

| What the contract wants to say | What proto needs for it | In Smithy | Where |
| --- | --- | --- | --- |
| Several fields have the same limits, such as the number of a book | The limits again at each field. protovalidate can give a rule a name; not tried yet, nor what the descriptions make of it | One type with its limits, used by its name | the example, an application |
| One of these values, and no other | A value zero that means nothing, and at each field a rule that refuses it | An enum has only the values that mean something | the example, an application |
| The field is always there | `(buf.validate.field).required = true` at almost every field of an answer, longer than the field itself. The code in Rust has an `Option` all the same, so the logic says what to do when it is not there, and that never happens. `features.field_presence = LEGACY_REQUIRED` gives plain types, and does not help: with buffa 0.9.2 a field that was not sent is then empty or zero, and no check finds it | `@required`, and code in which the field is always there | the example, an application |
| A list in an option, such as the errors of a method | The whole option again for each item | A list | the example, an application |

## What an agent can use

Claude Code is the measure for MCP: what it can take from a server, we want to give, or to know why not. Compared on 2026-12-29 with [its documentation](https://code.claude.com/docs/en/mcp), without what is experimental there. Whoever changes something here changes the table too.

| What Claude Code takes from a server | Here | When |
| --- | --- | --- |
| Tools with a description and the schemas of input and output | yes | |
| The marks "only reads" and "may be repeated": it makes such calls side by side, and again when a connection breaks | yes, from `idempotency_level` in the contract | |
| Sign-in: the server says where | yes | |
| What the server is about, `instructions`: at the start it sees only this and the names of the tools | yes, from the comment above a service | |
| Long work, [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) | no | [on the list](#2-work-that-takes-longer-than-a-call) |
| A question to the person in the middle of a call | no | together with tasks, which ask in the same way |
| A tool for which the person is asked every time | no | when an application needs it; an approval on a page of its own is safer |
| Resources by `@`, prompts by `/` | no | not without a real case: methods give the same |
| Skills from the server | no | not planned: when a skill is the same for everybody, Claude Code itself advises a plugin |
| Word that the list of tools has changed | no | not planned: here it changes only with a new version of the program |
