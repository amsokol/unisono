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

### 1. Connections are the work of a proxy

The owner has decided it: how many connections there are, and which of them has to go, is nothing that a framework does. A program that strangers can reach has a proxy such as Envoy beside it, one for each program and never one for all. That holds for every language, and here it would be written again for each. What was built for it is in no release, so it goes out again before one has it.

- [x] **The times and sizes of a program can be set.** They stay: `with_time_for_a_call`, `with_time_to_wait`, `with_time_to_finish`, `with_time_to_rest`, `with_largest_message` and `with_largest_message_over_mcp`.
- [x] **connect-rust takes the connections again,** by `connectrpc::axum::serve` as in 0.6.0, in a new commit that leaves the history as it is.
  - **What goes:** `with_connections_at_once`, `connections.rs`, `moves.rs`, the feature `io` of tokio-util, `unisono::connections` in the log, and the tests that nothing else needs, in the example and from outside.
  - **What stays, with its tests:** `with_calls_at_once` and the wait for a place, because only the program knows of a change that goes on when its caller has left, and a proxy takes that place for free. `with_time_to_rest` sets the times that connect-rust has itself: for the head of a request and for a connection without a call. The log says that calls did not finish only when there were some: `Places` knows it.
  - **The documents:** ARCHITECTURE.md names the proxy, and says what a program without one does not keep off: whoever opens very many connections, and whoever never takes an answer, who may also hold up its end for as long as `with_time_to_finish` has it. The records of the two changes come out of `.changes/unreleased/`, because nobody has had them, and the one about times says of a connection that it is one without a call.
  **Done when** no accept loop is left in the library, what stays is green, and a stop still waits for a change whose caller has left.

### 2. Work that takes longer than a call

- [x] **An agent hears by itself that long work is done, or that a person has approved it.** The contract has two methods, one that begins the work and one that tells how it stands, and says that they belong together. For an agent that knows [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) they are a task of MCP; for everybody else they stay two methods. The component keeps the state, and the framework none, so who calls is checked at every question. The owner has approved this form:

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

### 3. One time for a whole chain of calls

- [x] **A neighbour gets no more time than the call that needs it has left.** Each had 30 seconds by itself, or a change up to 60, so the last one could still work when the first caller had long had an error. A change is carried to its end although its caller has gone, and that stays: what counts for it is the time of its own work.
  **Done when** a chain of three ends in the time of the first call, in memory, over Connect and over MCP. It is wanted before an application has components that call each other.

### 4. A program has a token of its own

- [x] **A program calls others in its own name,** when no person is behind the call, such as for a job of the night. It gets a token from the issuer by the client credentials of OAuth 2, and has a new one before the old one ends. The owner has approved that this is said for a piece of work, and never happens by itself:

  ```rust
  own.during(async { readers.remind_readers(request).await }).await?;
  ```

  Inside of it the name of the program lies where that of a person lies otherwise: not a token, but what gives one that still holds. `own.get().await` gives a token for what is no neighbour, and one that was refused there can be thrown away. The first application has written this by itself, and nothing in it is its own.
  **Done when** many calls at once ask the issuer only once, an issuer that is away for a moment stops nobody whose token still holds, the secret gets into no log, and the first application can throw its own code away.

### 5. An application is set up on every system

- [x] **What the [README](README.md#how-to-take-it) gives an application needs no shell.** Its tasks were in bash, and the framework itself has left it, because it is not the same on Linux, macOS and Windows. The owner has decided: the archive brings one more program, and `unisono skills` puts the skills of its version into the application and takes out those that are no more. The protos of others an application puts into itself, and `buf breaking` it runs itself; the README says how, and the framework has no program for them.
  **Done when** an application on Windows without bash has the protos, the skills and the check for breaking changes. `mise run test:application` sets one up as the README says: the gate where it runs, and a release on every system.

## Agents side by side

It is [what the framework is made for](README.md#why-it-is-made), and nobody knows yet whether it succeeds. What helps them is built: names of errors that the compiler knows, stand-ins for neighbours that are not written yet, a check for changes that break callers, skills. The rest can only be seen in an application, so it is not on the list.

- [ ] **The skills are tried,** when several agents write the next components of an application. They are good when an agent that has nothing but them makes a component that passes every check. What goes wrong there comes back into the [skills](skills), or better into a check.
- [ ] **It is measured,** only on the word of the owner, because it costs money. The same task, several components that need each other, is given to several agents at once, with the framework and without it. What counts: which tests that they have not seen pass, what a review finds, how often one breaks the work of another, how long it takes and what it costs. When there is no difference, the framework has missed what it is made for, and that is said here.

## What waits for its case

Nothing here is begun before its case is there, or the owner asks for it.

| What | When |
| --- | --- |
| _Decide:_ how a program proves to its neighbours who it is. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. The [token of its own](#4-a-program-has-a-token-of-its-own) is one half of it | before an application has a second program |
| _Decide:_ whether a call that a task of its own makes ends by itself, after the 60 seconds that a call may take at most. Now it [has no time](ARCHITECTURE.md#a-component) unless its client is given one, and a neighbour over the network that never answers holds it for ever | an application with work that no call has begun, such as a job of the night |
| TLS to a neighbour, with the certificates that the system trusts. Now only `http://` is taken | a neighbour behind a network that is not trusted |
| _Decide:_ the word for a component that another one calls, now "neighbour". A new word breaks every program, so later is dearer | before a second application |
| In JSON a program in Rust refuses the whole answer when it holds a value of an enum that is newer than the program. In the binary form of proto it does not | a program in Rust that calls another over MCP |
| Go: the library, sign-in and the example, and the limits of the fields, which MCP for connect-go only tells to an agent, and the tasks and events of MCP, which go-sdk 1.9 does not know. It is done when a component in Go calls one in Rust and is called by it, and its example passes the tests from outside. Look first at [dedo](https://github.com/raveesh-me/dedo) 0.42.0, a framework in Go with nearly the same idea, open under Apache 2.0 and no longer developed in the open. Two of its checks are worth having: `dedo modules` finds modules that need each other in a circle, and `dedo vet` an error that the code gives and the contract does not name, which in Rust the compiler finds | an application with a program in Go |
| Methods that stream | an application that needs one |
| The two other ways in which MCP delivers [events](https://modelcontextprotocol.io/extensions/events/overview): a stream, and a call to an address of the agent. In a contract each is one more value of `unisono.mcp.v1.Delivery`, and the method that tells what is new stays as it is. The rule for changes that break has to learn then that a way is gone | an agent that does not ask, or for which every 5 seconds is too late |
| Several addresses of MCP in one program, each with the components that the program names for it. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address | tools for different people that have to stand apart, such as those of an administrator |
| _Decide:_ rights as an extension. A method names the permission that it needs, the extension asks whoever decides, before the work and by the protocol of [AuthZEN](https://openid.net/specs/authorization-api-1_0.html), and no answer is a refusal. The kinds of callers, the roles and the rules about secrets stay with the application | a second application: with one alone its habits would pass for the standard |
| Sign-in takes other algorithms than RS256 | an issuer that needs one |
| _Show first:_ a program says for whom its [own token](#4-a-program-has-a-token-of-its-own) is meant and what it may do with it, `resource` of [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707) and `scope`. Now the issuer decides both by the client | an issuer that gives no token that the neighbours take unless it is told |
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
| A method tells events: it takes a mark and a limit, and gives the events and the next mark | The names of the fields, `after`, `limit`, `events`, `mark`, `event_id` and `happened_at`, stand in a comment of the option, and our program looks whether they are there | `@paginated` names the fields of the mark, of the limit and of the list, and is refused when they do not fit | the example |
| One method tells how the work of another one stands | The name of the method as a text. proto does not look whether it is there, so our program does | A trait that takes an operation and is refused without it, `@idRef`. Its own `@waitable` says the same of work that goes on | the example |

## What an agent can use

Claude Code is the measure for MCP: what it can take from a server, we want to give, or to know why not. Compared on 2026-12-29 with [its documentation](https://code.claude.com/docs/en/mcp), without what is experimental there, except for events. Whoever changes something here changes the table too.

| What Claude Code takes from a server | Here | When |
| --- | --- | --- |
| Tools with a description and the schemas of input and output | yes | |
| The marks "only reads" and "may be repeated": it makes such calls side by side, and again when a connection breaks | yes, from `idempotency_level` in the contract | |
| Sign-in: the server says where | yes | |
| What the server is about, `instructions`: at the start it sees only this and the names of the tools | yes, from the comment above a service | |
| Long work, [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) | yes, from `goes_on_in` in the contract; in Go not yet | |
| What has happened, [events](https://modelcontextprotocol.io/extensions/events/overview): a trial there, switched on with `CLAUDE_CODE_EXPERIMENTAL_MCP_EVENTS=1` | yes, from `event` in the contract, when the agent asks for it; in Go not yet | |
| A question to the person in the middle of a call | no | when an application needs it; a task can ask in the same way |
| A tool for which the person is asked every time | no | when an application needs it; an approval on a page of its own is safer |
| Resources by `@`, prompts by `/` | no | not without a real case: methods give the same |
| Skills from the server | no | not planned: when a skill is the same for everybody, Claude Code itself advises a plugin |
| Word that the list of tools has changed | no | not planned: here it changes only with a new version of the program |
