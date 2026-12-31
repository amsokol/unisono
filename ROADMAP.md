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

### 2. An event has a name for people

- [ ] _Show first:_ **a contract gives an event a title.** MCP has [`title`](https://github.com/modelcontextprotocol/ext-events/blob/main/specification/beta/events/events.mdx) for it, and a client that gets none shows the `name`, such as `order.decided`. We write none.
  - **Look first whether Claude Code shows it at all,** where a person allows a subscription. Seen once, on 2026-12-30, that window had the name of the event, that of the server, a line by Claude itself and the fields with their values. If it does not show a title, this waits until it does.

  **Done when** a person reads the title in that window, and an event without one is described as it is now.

### 3. An extension gives no words of a neighbour on

- [ ] **In Rust an error of a neighbour that `intercept_head` gives on goes out in other words,** as one that the logic gives on does, and the log says which it was. Now whoever calls reads what the neighbour has said to this program, and gets its headers, such as where to sign in. Seen on 2026-12-31 with an extension that asks a neighbour before the call is read. In Go it is so already, and in Rust for `visible_in_mcp`.

  **Done when** an extension asks a neighbour that refuses, and whoever calls hears "internal" and nothing of the neighbour, for a method over each protocol and at the address of MCP. An error of the extension itself goes out as it does now.

### 4. A method that panics is answered over MCP

- [ ] **`connectrpc-mcp` answers "internal" when a service panics,** as `connectmcp` for Go does. Now rmcp loses its task, and whoever asks waits for ever. Seen on 2026-12-31 with a service of the tests. A program of the framework is not touched: it makes an error of a panic itself, next to the logic. What says which tools are shown, `Visible`, is caught already.

  **Done when** a call of a tool whose service panics is answered in time, for an answer, for a task and for an event.

### 5. JSON of many small parts takes no more memory than proto

- [ ] **In Rust a message in JSON is held to the limit of its parts too.** What a program allows, eight times the largest message and at least 32 MiB, holds for proto alone: `decode_json` of connect-rust 0.9.1 takes no limit. Measured on 2026-12-31 with an answer of empty books, 4 MiB of JSON took 150 MiB, for each of the calls that are answered at once. In Go a message is weighed before it is read, in both forms.
  - **Look first whether connect-rust has a limit for it by then.** A codec of our own cannot be given to it.

  **Done when** a call in JSON of many empty parts is refused, `resource_exhausted`, as one in proto is, and [ARCHITECTURE.md](ARCHITECTURE.md#a-program) is right in what it says of such a call.

### 6. All of `tracestate` goes over MCP

- [ ] **In Rust a program that calls over MCP writes every header `tracestate` into the message,** joined with a comma. Now it writes the first one alone, and the server takes that in place of all of them. W3C allows several, and `connectmcp` for Go joins them.

  **Done when** a call with two such headers comes to its method with both, over MCP as over Connect.

### 7. The time of a call begins with its head

- [ ] **In Rust the time that a caller gives counts from the first extension on.** connect-rust reads it only behind `intercept_head`, so what an extension waits for there, the keys of the issuer or a word on a permission, comes on top: whoever waits 0.3 seconds can hear only after 3 that nobody could say it. Seen on 2026-12-31. In Go the `context` of `InterceptHead` ends in time already.

  **Done when** a call that waits in `intercept_head` ends with `deadline_exceeded` when its caller has said how long they wait, over each protocol and at the address of MCP, and what is behind it has only the rest of the time.

### 8. A contract says which permission a method needs

**Before the tasks above, and in the release after 0.8.0.** For Rust and for Go at once.

- [x] **An extension has one name everywhere:** the folder, the crate, the package in Go and the option. `auth` is the authentication, by OAuth 2, `authz` the authorization, by AuthZEN, and `telemetry` what goes to a collector of OpenTelemetry. The description of each says at its head which standard it is. The change breaks every contract in one word, so it goes out together with `authz`, in one release.

- [x] **`authz` is an extension in a package of its own, as `auth` is.** A method names its permission in an option, the program puts the extension into its list inside of `auth`, and the rest happens by itself. [AuthZEN](https://openid.net/specs/authorization-api-1_0.html) is the standard for the question "may they do this?", final since January 2026, as OAuth is that for the sign-in.
  - **Decided: there are two rights, and neither is a part of the other.** One is to call a method, the other is to know that it is there. Over Connect a caller knows the methods from the contract. Over MCP they learn from the program what there is, by themselves, and most calls will come that way. So the contract has a place for both, a check holds that a tool never leaves open who sees it, and the tests hold the second right as they hold the first.
  - **Decided: when only the permission to call is named, and it needs no field, whoever may call the method also sees it.** The question says whether it is to see or to call. A permission on one thing, such as a book, cannot be asked for a list, where nobody has named a book yet: AuthZEN wants the `id` of a resource. What an agent gets to see, the extension says by [`visible_in_mcp`](ARCHITECTURE.md#an-extension), with all questions for a list at once.
  - **Decided: both are written in the same way,** `(unisono.authz.v1.to_call)` and `(unisono.authz.v1.to_see)`. `to_call` names the permission, `needs`, and the thing that it is about, `on`, by its kind and the field with its number. A tool or an event whose permission is on one thing has to say `to_see`, or the contract is refused.
  - **Decided: a method that needs no permission says so,** `needs_nothing`. As soon as one method of a contract names a permission, every other one says which it needs or that it needs none, except those for `CALLERS_ANYONE`, where a permission is refused: nobody is known there who could have it.
  - **Decided: the option holds what is known when the contract is written.** The action is the permission, such as `loans.lend`. The subject comes from the sign-in, and the number of the thing from the call. The `context` of AuthZEN is left out until somebody needs it. Where the question goes, the settings of the program say, and never the contract.
  - **Decided: an application can put its own answer in the place of AuthZEN, and only the answer.** By itself the extension asks at the address from the settings. Where nobody there speaks AuthZEN, the application gives a function that gets the same question and says yes or no, such as by the groups of a directory. So the same contracts serve everywhere, and what refuses a call is written and tested once.
  - **Decided: no answer is a refusal,** and neither is an error a yes, nor an answer that comes too late. Whoever calls hears only that they may not. The reason, and what whoever decides has said of an error, goes into the log.
  - **Decided: no answer is kept.** A permission that is taken away is gone at once, for the price of one question for each call.
  - **Decided: the kinds of callers, the roles and the rules about secrets stay with the application.** No contract says who holds a permission.
  - **Decided with it:** the program proves to whoever decides who it is with the [token of its own](ARCHITECTURE.md#an-extension), when its settings name one. Whoever has not signed in finds what needs no permission. A permission for everything is asked for before the input is read, and one on a thing after it has been checked.
  - **Who speaks it:** on 2026-12-31 Keycloak did [since 26.7](https://www.keycloak.org/securing-apps/authzen-authorization) and [OpenFGA](https://openfga.dev/docs/interacting/authzen) too, both as an experiment. Only the endpoint for a single question has to be there, the one for many at once does not. The [profile for the tools of MCP](https://openid.github.io/authzen/authzen-coaz-mcp-binding-1_0.html) is a draft, so nothing here is built on it.

  **Done when** all of this holds in both languages. Whoever lacks the permission to call is refused before the work, over every protocol. Whoever lacks the one to see finds neither the tool nor the event, nor the words of a service of which they see nothing; each of the two can be had without the other. A server of AuthZEN that is made up for the tests gets the question as the standard has it, and one that is not ours was tried once. A function of the application answers in its place, and no contract changes for that. No answer, an error and a late answer are refusals. An option that names a field which is not there keeps the program from starting.

## Agents side by side

It is [what the framework is made for](README.md#why-it-is-made), and nobody knows yet whether it succeeds. What helps them is built: names of errors that the compiler knows, stand-ins for neighbours that are not written yet, a check for changes that break callers, skills. The rest can only be seen in an application, so it is not on the list.

- [ ] **The skills are tried,** when several agents write the next components of an application. They are good when an agent that has nothing but them makes a component that passes every check. What goes wrong there comes back into the [skills](skills), or better into a check.
- [ ] **It is measured,** only on the word of the owner, because it costs money. The same task, several components that need each other, is given to several agents at once, with the framework and without it. What counts: which tests that they have not seen pass, what a review finds, how often one breaks the work of another, how long it takes and what it costs. When there is no difference, the framework has missed what it is made for, and that is said here.

## What waits for its case

Nothing here is begun before its case is there, or the owner asks for it.

| What | When |
| --- | --- |
| _Decide:_ how a program proves to its neighbours who it is. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. The [token of its own](ARCHITECTURE.md#an-extension) is one half of it | before an application has a second program |
| TLS to a neighbour, with the certificates that the system trusts. Now only `http://` is taken | a neighbour behind a network that is not trusted |
| _Decide:_ the word for a component that another one calls, now "neighbour". A new word breaks every program, so later is dearer | before a second application |
| In JSON a program in Rust refuses the whole answer when it holds a value of an enum that is newer than the program. In the binary form of proto it does not | a program in Rust that calls another over MCP |
| _Show first:_ a component says in its own words how its long work stands, such as "40 of 212 are done". Now an agent gets only the comment of the state. MCP has room for any text, `statusMessage` of a [task](https://modelcontextprotocol.io/extensions/tasks/overview), and Claude Code [shows it](https://code.claude.com/docs/en/mcp) in `/tasks`; whether the agent itself gets it is not tried. Proposed: an option marks one field of the answer, its text goes there while the work goes on, and without a text the comment does; a field that is no text or has no longest length is refused, and so is a second one | an application in which a person has to see how long work gets on |
| Methods that stream | an application that needs one |
| The two other ways in which MCP delivers [events](https://modelcontextprotocol.io/extensions/events/overview): a stream, and a call to an address of the agent. In a contract each is one more value of `unisono.mcp.v1.Delivery`, and the method that tells what is new stays as it is. The rule for changes that break has to learn then that a way is gone | an agent that does not ask, or for which every 5 seconds is too late |
| Several addresses of MCP in one program, each with the components that the program names for it. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address. Different people need none of it: each sees [what is for them](ARCHITECTURE.md#an-extension) | two components with a tool of the same name, or a person who wants to give an agent only a part of what they may use themselves |
| Sign-in takes other algorithms than RS256 | an issuer that needs one |
| A program says how long it waits for an answer of the issuer, or of whoever decides about the rights. Now it is 3 seconds for each, a number in the code | one that needs longer, or calls that cannot wait so long |
| Whoever decides about the rights hears more than who asks, by which program and for what: the groups that stand in the token, or in the `context` of AuthZEN the time or the address | one that decides by it and does not know it itself |
| A program limits how many questions it has at whoever decides about the rights at once. Now there are as many as calls that need a permission for everything | one that breaks down under them, and has no proxy before it that keeps them off |
| _Show first:_ the issuer, and whoever decides about the rights, get `traceparent` with each question, so that their own steps stand in the chain of the call. Now the issuer hears of no chain, and the other gets its number as `X-Request-ID`. This needs a new function of the library: the extensions do not know the number of their own step, only `unisono-telemetry` does | an application where one of them sends its steps to the same collector |
| _Show first:_ a program says for whom its [own token](ARCHITECTURE.md#an-extension) is meant and what it may do with it, `resource` of [RFC 8707](https://www.rfc-editor.org/rfc/rfc8707) and `scope`. Now the issuer decides both by the client | an issuer that gives no token that the neighbours take unless it is told |
| The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again | options that others put beside theirs |
| _Decide:_ the crates on crates.io. The tag of git is enough to take them | somebody who cannot take them from git |
| _Decide:_ whether MCP is offered to the projects of Connect | it has proven itself in an application |

## Where proto gets in the way

_Decide:_ whether the contracts are written in Smithy, and one program of ours makes the proto from them. Everything below the proto stays as it is, so this can be done at any time, and now it would be one layer more for the same meaning. The table is what to decide by, when three or four real contracts are written. [How it is kept](.claude/rules/where-proto-hinders.md).

| What the contract wants to say | What proto needs for it | In Smithy | Where |
| --- | --- | --- | --- |
| Several fields have the same limits, such as the number of a book | The limits again at each field. protovalidate can give a rule a name; not tried yet, nor what the descriptions make of it | One type with its limits, used by its name | the example, an application |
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
