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
- [ ] A change of a contract that breaks its callers is found before it is committed: `buf breaking` in the gate, against the last release.

## 3. The first real application

**Done when** an application runs on the framework and works around nothing in it.

- [x] A change whose caller hangs up is carried to its end, and the logic learns of it.
- [x] How many calls a program answers at once can be set, and at which address it answers MCP.
- [ ] **Next, before everything else here:** a message is unpacked once and not twice. Now the check of the limits unpacks it, and then the logic does so again; either the check gives on what it has unpacked, or the logic gets what was checked. Measured on 2026-12-29 between two components of one program: a call with an answer of 50 KB takes 412 microseconds, and the second unpacking about 95 of them; with 48 bytes the whole call takes 3. The packing itself stays, because the generated client speaks in bytes, and by it the same client works in memory and over the network. Done when the measurement shows the difference and stands in the repository.
- [ ] The check of the input is an extension in the list of the program, as the sign-in and the log are, so the application says where it stands. Now it always stands beside the logic: what the application has around a call, such as a transaction, begins before anybody has seen that the input is wrong. A contract with limits that nobody in the list checks stops the start, as any option does that nobody carries out. The check of the answer stays beside the logic: an answer that breaks the contract has to end the work while it can still be undone. It is the same code as in the item above, and it breaks every program, so both come at once.
- [ ] The library writes nothing into the log that nobody knows of. The check of the input is silent: its error says which field is wrong and which rule it breaks, and `log::Calls` writes both, never the value, when the program asks it to. The few lines that the library writes by itself, such as that the keys of the issuer cannot be read, stand in a list in ARCHITECTURE.md, and a program can choose among them.
- [ ] A program gets a token of its own from the issuer, by the client credentials of OAuth 2, and has a new one before the old one ends. With it it calls others in its own name, when no person is behind the call. It is one half of how a program proves who it is; the other half, how the one that is called takes it, is decided below. The first application has written this part by itself, and nothing in it is its own.
- [ ] A caller who never reads an answer is let go. Now such a connection stays open for as long as the caller likes, nobody has to sign in for one, and how many connections there are is not limited either. When the program stops, one of them holds it up for the whole 20 seconds, though no call is at work any more. So does a connection that has begun to say something and then falls silent: half a request, or a client of HTTP/2 that has gone without a word. Found on 2026-12-29 by a test of the first application.
- [ ] Every call leaves its line in the log, also one that breaks off before its work. Now none is written, and the extensions hear nothing, when a caller hangs up while an extension still looks at the head of the call, such as to ask another service about rights. Over Connect it is the same with a call that is let in and whose body then does not arrive, is too large or cannot be unpacked. Found on 2026-12-29 by a review of the first application.
- [ ] An agent hears that it has named a field which is not there. The schema of a tool says that there are no others, and yet such a field is passed over in silence, in Rust and in Go. So an agent that writes `day` for `days` gets the usual number of days and never learns why. Over Connect it stays as it is, because there a caller may be newer than the program. Found on 2026-12-29 by a test of the first application.
- [ ] A new contract needs nothing beside it that nobody has told of. Now the crate of a contract with a `Timestamp` does not build until somebody adds `buffa-types` with the right features, and `cargo fmt` changes the generated code unless a `rustfmt.toml` beside it says otherwise. Either the generator sees to it, or its message says what to add.
- [ ] The times and sizes of a program can be set.
- [ ] _Decide:_ how a program proves to its neighbours who it is, before an application has a second program. Two things wait for it. A service for neighbours only has to stay closed to others when the components live in two programs; now everyone who is signed in can call it. And a component has to call a neighbour in its own name when no person is behind it, as a job of the night does.
- [ ] An address by which a system that runs programs sees that one is alive and ready.
- [ ] A call that waits for a neighbour of a neighbour has one time for all of it. Now each has its 30 seconds, or a change up to 60, by itself.
- [ ] TLS to a neighbour in another program, with the certificates that the system trusts. Now only `http://` is taken.
- [ ] Sign-in takes other algorithms than RS256, when an issuer needs one.
- [ ] Work that takes longer than a call may, or that waits for a person. A contract has two methods for it, one that begins the work and one that tells how it stands, and says that they belong together. For an agent that knows [tasks](https://modelcontextprotocol.io/extensions/tasks/overview) they are a task of MCP; for everybody else they stay two methods. The component keeps the state, and the framework none.
- [ ] OpenTelemetry as a package of its own, `unisono-otel`: an extension that measures each call and describes it as the [conventions for Connect](https://opentelemetry.io/docs/specs/semconv/rpc/connect-rpc/) say, over every protocol. A program that wants it puts it into its list, and says what is sent and where; whoever does not want it gets none of its dependencies. The number of the call in the log is then that of the trace. Connect has such packages for Go and Python, and none was found for Rust on 2026-12-29. After the check of the input, and before the first application goes to a place where others work with it.
- [ ] Skills for the agent of whoever develops a service: how a contract, a component and an extension are written, and what is easily done wrong, as the first application has shown it. They come with each version and fit it, and say nothing twice that a document says. They are ready when an agent that has nothing but them makes a component that passes every check.
- [ ] _Decide:_ how the skills are given out: in the archive with the plugins, or as a plugin for the agent.

## 4. Go

**Done when** a component in Go calls one in Rust and is called by it, and its example passes the tests from outside.

- [x] MCP as one more protocol of connect-go.
- [ ] The library, sign-in and the example.
- [ ] The limits of the fields are checked by an interceptor with protovalidate, as in Rust. MCP for connect-go only tells them to an agent.

## Later

- [ ] Methods that stream.
- [ ] [Events](https://modelcontextprotocol.io/extensions/events/overview) of MCP, by which an agent hears that something has happened, when an application needs them. First those that the agent asks for: a method that tells what is new since a mark. It needs no stream.
- [ ] Several addresses of MCP in one program, each with the components that the program names for it, when tools for different people have to stand apart, such as those of an administrator. Now one address has all that is open, and two tools of one name keep the program from starting. Sign-in has to know every address.
- [ ] Where the two descriptions lie, and how they are called, is said for each by itself: `openapi=<file>` and `mcp=<file>` for `protoc-gen-unisono`, and whoever needs one alone names one. Now there is only `name=`, which puts both into one folder with endings that nobody can change, while the folders of all else are the application's own choice. It breaks every `buf.gen.yaml`, so it comes together with the next item.
- [ ] What the sign-in gives to the tests of others is called `test_support` and not `testing`, which stands beside `tests` and says nothing. It breaks whoever uses it, so it comes with the next change that breaks something anyway.
- [ ] The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again.
- [ ] _Decide:_ rights as an extension, when a second application needs them. A method names the permission that it needs, the extension asks whoever decides, before the work and by the protocol of [AuthZEN](https://openid.net/specs/authorization-api-1_0.html), and no answer is a refusal. The kinds of callers, the roles and the rules about secrets stay with the application. With one application alone its habits would pass for the standard: it has taken from AuthZEN the form of the question and not the protocol.
- [ ] _Decide:_ whether MCP is offered to the projects of Connect.

## Where proto gets in the way

_Decide:_ whether the contracts are written in Smithy, and one program of ours makes the proto from them. Everything below the proto stays as it is, so this can be done at any time, and now it would be one layer more for the same meaning. The table is what to decide by, when three or four real contracts are written. [How it is kept](.claude/rules/where-proto-hinders.md).

| What the contract wants to say | What proto needs for it | In Smithy | Where |
| --- | --- | --- | --- |
| Several fields have the same limits, such as the number of a book | The limits again at each field. protovalidate can give a rule a name; not tried yet, nor what the descriptions make of it | One type with its limits, used by its name | the example, an application |
| One of these values, and no other | A value zero that means nothing, and at each field a rule that refuses it | An enum has only the values that mean something | the example, an application |
| The field is always there | `(buf.validate.field).required = true` at almost every field of an answer, longer than the field itself | `@required` | the example, an application |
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
