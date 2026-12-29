# Roadmap

What comes in which order. How the framework works is in [ARCHITECTURE.md](ARCHITECTURE.md).

- **A task is ticked in the commit that finishes it.**
- **_Decide_ marks a choice of the owner,** made before the code.

## 1. The base in Rust, on Connect RPC

**Done when** the example gives the same answers as one program and as two, over every protocol, and nothing between the contract and the logic is written by hand.

- [x] The contracts in proto, with options of our own and rules for `buf lint`.
- [x] MCP as one more protocol, for the side that answers and for the side that calls.
- [x] Calls between components in memory, over Connect and over MCP by one generated client.
- [x] Extensions as interceptors. Sign-in with the framework, the journal with the example.
- [x] The descriptions for OpenAPI and MCP from the contract.
- [x] The names of the errors of a method, in the standard form and in both descriptions.
- [x] The crate of a contract is generated whole, with the file that takes in the code of the other plugins.
- [x] The name, after a look at the whole: it stays unisono.

## 2. The first release

**Done when** a project outside takes the library, MCP and the plugins by one version, and builds a contract with them.

- [x] One version for the whole repository: a tag of git such as `v0.1.0`, the same number in `Cargo.toml`, and each of our plugins says it with `--version`.
- [x] An archive for each of five systems, with our plugins and protos, which an application takes through mise.
- [x] A release is made only when the tests are green on all five: Linux and Windows on x64 and ARM, macOS on ARM.
- [ ] _Decide:_ where the crates are given out. The tag of git is enough to take them, and crates.io can come later.

## 3. The first real application

**Done when** an application runs on the framework and works around nothing in it.

- [x] A change whose caller hangs up is carried to its end, and the logic learns of it.
- [x] How many calls a program answers at once can be set, and at which address it answers MCP.
- [x] A message is not unpacked for the check of its limits: proto is checked where it lies. What it saves is [measured](ARCHITECTURE.md#the-limits), by `mise run measure`. JSON from outside is still unpacked twice, until connect-rust lets the logic have what was checked.
- [x] The check of the input is an extension in the list of the program, so the application says where it stands, such as before a transaction. A contract with limits that nobody in the list checks stops the start. The check of the answer stays beside the logic.
- [x] Whatever a caller sends has a longest length: a rule for `buf lint`.
- [x] The library writes nothing into the log that nobody knows of. The check of the input is silent, `log::Calls` writes the wrong fields when it is asked to, and a program can choose among [the few lines](ARCHITECTURE.md#the-log) that the library writes by itself.
- [x] Each of the two descriptions has a place and a name of its own: `openapi=<file>` and `mcp=<file>`.
- [ ] A program gets a token of its own from the issuer, by the client credentials of OAuth 2, and has a new one before the old one ends. With it it calls others in its own name, when no person is behind the call. It is one half of how a program proves who it is; the other half, how the one that is called takes it, is decided below. The first application has written this part by itself, and nothing in it is its own.
- [ ] A caller who never reads an answer is let go. Now such a connection stays open for as long as the caller likes, nobody has to sign in for one, and how many connections there are is not limited either. When the program stops, one of them holds it up for the whole 20 seconds, though no call is at work any more. So does a connection that has begun to say something and then falls silent: half a request, or a client of HTTP/2 that has gone without a word. Found on 2026-12-29 by a test of the first application.
- [ ] Every call leaves its line in the log, also one that breaks off before its work. Now none is written, and the extensions hear nothing, when a caller hangs up while an extension still looks at the head of the call, such as to ask another service about rights. Over Connect it is the same with a call that is let in and whose body then does not arrive, is too large or cannot be unpacked. Found on 2026-12-29 by a review of the first application.
- [ ] The times and sizes of a program can be set.
- [ ] _Decide:_ how a program proves to its neighbours who it is, before an application has a second program. Two things wait for it. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. And a component has to call a neighbour in its own name when no person is behind it, as a job of the night does.
- [x] A system that runs programs sees that one is alive and ready, at the addresses that the program says.
- [ ] A call that waits for a neighbour of a neighbour has one time for all of it. Now each has its 30 seconds, or a change up to 60, by itself.
- [ ] TLS to a neighbour in another program, with the certificates that the system trusts. Now only `http://` is taken.
- [ ] Sign-in takes other algorithms than RS256, when an issuer needs one.
- [ ] Work that takes longer than a call may, or that waits for a person. A contract has two methods for it, one that begins the work and one that tells how it stands, and says that they belong together. For an agent that knows [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) they are a task of MCP; for everybody else they stay two methods. The component keeps the state, and the framework none.
- [ ] OpenTelemetry as a package of its own, `unisono-otel`: an extension that measures each call and describes it as the [conventions for Connect](https://opentelemetry.io/docs/specs/semconv/rpc/connect-rpc/) say, over every protocol. A program that wants it puts it into its list, and says what is sent and where; whoever does not want it gets none of its dependencies. The number of the call in the log is then that of the trace. Connect has such packages for Go and Python, and none was found for Rust on 2026-12-29. Before the first application goes to a place where others work with it.

## 4. Agents side by side

It is [what the framework is made for](README.md#why-it-is-made), so it comes before what is still open above.

**Done when** several agents, who have nothing but the repository, write components that call each other at the same time, and it is known whether they do it better than without the framework.

- [x] The names of the errors of a method are code that is made from the contract, `TakeCopy::NO_COPY_LEFT`. A wrong one does not compile, neither where it is given nor where a caller looks for it, and whoever handles every error of a neighbour hears from the compiler when there is one more.
- [x] A neighbour that is not written yet has a stand-in, which a test makes with only those methods that it needs. It is held to the contract as the neighbour will be: the limits, the names of the errors, who may call.
- [x] A change of a contract that breaks its callers is found before it is committed: `buf breaking` in the gate, against the last release, and beside it what buf does not know of, such as an error that has gone or a limit that has become narrower.
- [x] An agent does not read generated code by mistake. Of the first real component it is 40 times as much as its logic, and an agent that opens it has little room left for its work. What an agent needs of it stands in the contract, and the README has the [setting](README.md#how-to-take-it) that keeps the rest away. Whether it helps, or an agent now guesses at names, is seen when it is measured.
- [x] An agent hears that it has named a field which is not there. The schema of a tool says that there are no others, and such a field was passed over in silence, in Rust and in Go. So an agent that wrote `day` for `days` got the usual number of days and never learned why. Over Connect it stays as it is, because there a caller may be newer than the program. Found on 2026-12-29 by a test of the first application.
- [x] A new contract needs nothing beside it that nobody has told of. The crate of a contract with a `Timestamp` did not build until somebody added `buffa-types` with the right features, and `cargo fmt` changed the generated code unless a `rustfmt.toml` beside it said otherwise. Now the example has what every contract needs, and `cargo fmt` leaves the generated code as it is.
- [ ] Skills for the agent of whoever develops a service: how a contract, a component and an extension are written, and what is easily done wrong, as the first application has shown it. They come with each version and fit it, and say nothing twice that a document says. They are ready when an agent that has nothing but them makes a component that passes every check. They are [written](skills); no agent has been tried with them yet.
- [x] The skills are given out in the archive with the plugins, and a task of mise puts them into the repository of the application. A plugin for one agent would have a version of its own, everybody would have to install it, and other agents could not use it.
- [ ] It is measured. The same task, several components that need each other, is given to several agents at once, with the framework and without it. What counts: which tests that they have not seen pass, what a review finds, how often one breaks the work of another, how long it takes and what it costs. When there is no difference, the framework has missed what it is made for, and that is said here.

## 5. Go

**Done when** a component in Go calls one in Rust and is called by it, and its example passes the tests from outside.

- [x] MCP as one more protocol of connect-go.
- [ ] The library, sign-in and the example.
- [ ] The limits of the fields are checked by an extension with protovalidate, as in Rust. MCP for connect-go only tells them to an agent.

## Later

- [ ] Methods that stream.
- [ ] [Events](https://modelcontextprotocol.io/extensions/events/overview) of MCP, by which an agent hears that something has happened, when an application needs them. First those that the agent asks for: a method that tells what is new since a mark. It needs no stream.
- [ ] Several addresses of MCP in one program, each with the components that the program names for it, when tools for different people have to stand apart, such as those of an administrator. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address.
- [ ] The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again.
- [ ] _Decide:_ rights as an extension, when a second application needs them. A method names the permission that it needs, the extension asks whoever decides, before the work and by the protocol of [AuthZEN](https://openid.net/specs/authorization-api-1_0.html), and no answer is a refusal. The kinds of callers, the roles and the rules about secrets stay with the application. With one application alone its habits would pass for the standard: it has taken from AuthZEN the form of the question and not the protocol.
- [ ] _Decide:_ whether MCP is offered to the projects of Connect.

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
| Long work, [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) | no | [with the first real application](#3-the-first-real-application) |
| A question to the person in the middle of a call | no | together with tasks, which ask in the same way |
| A tool for which the person is asked every time | no | when an application needs it; an approval on a page of its own is safer |
| Resources by `@`, prompts by `/` | no | not without a real case: methods give the same |
| Skills from the server | no | not planned: when a skill is the same for everybody, Claude Code itself advises a plugin |
| Word that the list of tools has changed | no | not planned: here it changes only with a new version of the program |
