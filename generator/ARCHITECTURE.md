# Architecture

How the programs of the generator work and why. What the framework makes of them is in [its own document](../ARCHITECTURE.md). What is built already, and in which order the rest comes, is in [ROADMAP.md](ROADMAP.md); a part that is not built yet is described here as it is meant to be, and marked so.

## Three conditions

Everything else may change, these may not.

1. **The tools of MCP call the interface of the service directly,** in the same process, and not over the HTTP routes.
2. **An operation without `@http` stops the build.** An operation that has an address can be marked "only in MCP" or "only inside the program". Without a mark it can be called everywhere.
3. **Every mark of the contract reaches the code,** and so do `@readonly`, `@idempotent` and `@sensitive`. A mark that is lost or not known stops the build.

They are said in the words of Smithy. In an OpenAPI document an operation always has an address, and a mark is an extension, a key that begins with `x-`.

For a contract in Smithy `smithy-openapi-marks` holds the second and the third as far as the document. From there on all three are the work of `openapi-mcp-rust`.

## The chain

```text
OpenAPI document
   ├→ a ready generator: types, the interface of the service, HTTP routes
   └→ openapi-mcp-rust: the tools of MCP, and what the ready one lacks
```

**The generator of the tools knows nothing of Smithy.** It reads the document and its own settings, whatever the document was made of: the names of the marks stand in the settings, not in the code. So the [way from Smithy](#from-smithy-to-openapi), which is a part of this repository too, can be replaced or taken out, and the generator stays as it is.

One command runs all of it, and its results are committed. By hand are written only the logic behind the interface, and in the host, the program that uses the code, what it does around every call.

- **The ready generators** are [openapi-to-rust](https://crates.io/crates/openapi-to-rust) for Rust and [ogen](https://github.com/ogen-go/ogen) for Go. One document in OpenAPI 3.1 serves both.
- **No fork.** What a ready generator lacks is written beside its code until its authors have it.
- **Why not a proxy.** Generators that make tools of MCP from OpenAPI exist, but those we found send each call over HTTP to the service. That is a second program or a second way in, with rights and errors of its own.

## The code in Rust

`openapi-mcp-rust generate` runs openapi-to-rust, reads what it wrote, and writes one module:

```text
src/api/
├── service/             by openapi-to-rust: the types, the interface of the logic, the routes
├── mod.rs               Service, which joins the logic and the host; with six files beside
│                        it the same for every document
├── contract.rs          each operation with its marks and with who may call it
├── calls.rs             from the arguments of a tool to the logic
├── defaults.rs          the defaults of the document
├── secrets.rs           what is printed of a type that holds a secret
├── tools.json           what a client is told of the tools
└── REQUIRED_DEPS.toml   the crates that the module needs
```

**Its code is read, not guessed.** Each name of a type, a field or a method comes from the code of openapi-to-rust and is held against the document. If something does not fit, the program stops. So it knows one line of versions, 0.26.

For this openapi-to-rust gets a copy of the document with a number as each description. By the number a comment leads back to its schema, and then the words are put in its place. So other words in a description never give a type another name. The words stand in comments, and there a block of code that names no other language gets the name `text`, or `cargo test` would run it; signs that turn the direction of a text are left out, since Rust refuses them.

**Schemas that are the same are one type.** A document that was made of another contract often has one schema under many names. Those that differ only in descriptions become one type, that of the shortest name, and of several the first by the alphabet. Every other name is an alias, `pub type RenewBookResponse = Book;`, and so are the names of the types inside, such as that of a member `code`, and of the builders. The type has the words of the schema that stays; those of the others stand only in the tools. In the copy that openapi-to-rust gets, a reference stands in place of each such schema; the tools are made of the document as it is. These stay apart:

- schemas with different marks: a secret stays one under each name;
- plain values and lists of them, which are aliases already: a `Title` does not become an `Isbn`;
- those that stand side by side in one `oneOf` or `anyOf`, or in a list or an `allOf` there, since the logic chooses between them;
- those of a choice with a `discriminator`, or that its `mapping` names, which may go by their names.

The variants of a `oneOf` are named after the schemas that stay.

**It can be a private module.** The code has no warning when the program does not show it to others, with `unreachable_pub` on too, and `rustfmt` leaves it as it is, whatever its settings are.

**The folder is the program's own.** It takes files out of it that it no longer writes, and stops when it finds one that it did not write, or a link.

`openapi-mcp-rust check` makes the same files, writes nothing, and names those that are not up to date.

### The way of a call

It is the same over HTTP and over MCP:

1. **A layer of the program** around both finds out who calls and puts it into the extensions of the request.
2. **`Host::call`** gets the operation, its marks, its `security`, those extensions and `Proceed`, the rest of the way. It refuses the call with an answer of its own, or runs the rest and gets its answer. So a journal sees every call, and a transaction begins before the logic and ends by the status.
3. **The arguments** are held against the limits of the document. An argument that a tool does not have is refused.
4. **The defaults** are put in. A body that may be left out, and was, counts as `{}` when its members have defaults and the contract surely takes an empty one: no member is required, and the schema has no choice or condition. Any other body that was left out stays `None`. A `null` that the contract allows as the body counts as left out. An optional object inside of a body does too: the defaults in it hold only when it is there.
5. **The logic** is called. It gets by `from_request` what `Host::call` has handed on.
6. **The answer** of a tool is made of the answer over HTTP, so the two cannot differ: a good one is a structure, with its headers beside the body; an error is a text with the status, the headers and the body.

**The rest can be run again** in the same call, such as after a conflict in a database, with the same arguments. For this what was read of the body of a request is kept, up to 2 MiB; a longer one is refused. The body is read only when the host lets the call go on and an operation needs it.

**A call comes to its end** even when the caller is gone, over both ways, so it cannot stop between the logic and the end of a transaction. For this it runs in a task of its own. What a layer has said of its task, such as a span of `tracing`, the host has to hand on in the extensions.

**The list of tools** has those for which `Host::shows` says yes, so it is marked as private to the caller. That is no protection: a tool that is not shown can be called, and `Host::call` decides.

**`Host::refuse`** makes the answer when the logic gave none, so the answer has the form that the contract promises. It gets a `Refusal`: a status, a code, and for each wrong argument the code, the place and words. The words never repeat the value. A limit of the document has the same status and code over both ways. The place is named as the caller knows it, `/query/limit` in a request and `/limit` for a tool, and over MCP the words say more, since a model corrects its call by them. A value that is none of an enum is told all that are, over both ways and also when it may be null. One of a wrong type gets the error `type` alone, not `enum` for the same place as well. A value that passes the schema and that its type cannot hold is named with its place too, or with the nearest one around it that is known, such as the `oneOf` that it is in.

**A panic** in the logic or in the host comes to `refuse` as 500, `internal_error`, without its text; one in `refuse` itself is a bare 500. So is an answer of the logic that HTTP cannot carry, such as a line break in a header: `refuse` is not asked, and the host sees the status. The first needs `panic = "unwind"`, which is what Cargo does by itself.

Some requests do not come to the host, since they belong to no operation: an address or a method that does not exist, an unknown tool, and a message that MCP does not allow.

A refusal differs where openapi-to-rust judges in a way of its own:

| What is wrong                                                                        | Over HTTP                | Over MCP                 |
| ------------------------------------------------------------------------------------ | ------------------------ | ------------------------ |
| a word in the address where a number belongs                                         | 400, `malformed`         | 422, `type`              |
| a number in the body that its type cannot hold, such as a too large one              | 500                      | 422, `format`            |
| `5.0` for an integer in the body, which JSON Schema allows                           | 500                      | taken as `5`             |
| a rare limit, such as `contains` or `propertyNames`                                  | 422, `invalid_value`     | 422, a code of its own   |

Over stdio there is no request, so the extensions are empty.

### The settings

`openapi-mcp-rust.toml` has the path of the document, `document`, the folder for the code, `output`, and `[marks]`: what is done with each key of the document that begins with `x-`. One that is not named there stops the program.

With `neighbours = true` the module has a second set of routes, `Service::routes_to_neighbours`, which leads to every operation, whatever its marks say. They are for programs of one's own and must never be open to others.

| Action                                             | What it does                                                                        |
| -------------------------------------------------- | ----------------------------------------------------------------------------------- |
| `"pass"`                                           | hands the mark to the program: of an operation to the host, all others as a list    |
| `{ web = "http", tool = "mcp", none = "inside" }`  | says for each value of the mark from where alone the operation can be called; `true` and numbers are written as keys too: `{ true = "mcp" }` |
| `"secret"`                                         | prints `***` for the value in `Debug`                                               |
| `"read-only"`, `"idempotent"`, `"destructive"`, `"open-world"` | becomes a [hint of the tool](#how-a-tool-is-made)                       |
| `"host-answers"`                                   | hands the mark of an operation to the host as `"pass"` does, and says that [the host may answer itself](#how-a-tool-is-made) |
| `"values"`                                         | adds the words about the values of an enum to its description                       |
| `"input"`                                          | describes an input that has no body                                                 |
| `"ignore"`                                         | leaves the mark out                                                                 |

An operation without such a mark can be called everywhere. One that cannot be called over HTTP is no route at all, so nothing opens it by mistake. Two marks that say different things of one operation are refused.

**In the code** a mark that is passed on is a text, a number, a `bool`, or a list of one of them, such as `&'static [&'static str]`. A structure and a mixed list are a text in JSON.

A secret keeps its type, so logic that prints the one field itself still shows it.

### How a tool is made

- **Its name** is that of the operation: `list_books` for `ListBooks`. Two operations that get one name are refused.
- **Its arguments** are the parameters and the members of the body, side by side. The body becomes one argument, `body`, when a name would stand twice, when it is no plain object, or when it can be left out while a member of it is required.
- **Its hints:** `GET` only reads, `PUT` and `DELETE` can be repeated. A mark goes before the method. The two others are written only when the settings name a mark for them, and then an operation without the mark is not destructive, but for `DELETE`, and keeps to its own world. Without such a mark in the settings nothing is said, and a client takes the worst.
- **Its result** has a schema when every good answer has a body. A client refuses a result that does not fit it. So there is none for an operation with a mark for `"host-answers"`, unless the mark is `false`: there `Host::call` can answer with something of its own, such as 202 and where to approve the call. The result itself is made as always.

**The code compiles only with its own `tools.json`:** it holds a number for the file, so a change in it by hand is an error of the compiler. If the tools cannot be read all the same, such as with another version of `rmcp`, a client gets an error and not an empty list.

### The client for a neighbour

Another module, which calls a component by its document. Only [`unisono`](command) writes it, by the settings of the framework, since it stands on its library: a request goes in memory or over HTTP, and the client does not know which.

- **Only the operations that are named,** with the types that they need.
- **The errors are an enum for each operation:** a variant for each error of the contract that the caller can act on, named by its `code`, `BookNotFound`, or by its status when it has none. Every error of the server and every answer that the contract does not have is `Unavailable`.
- **Refused are** answers that are not JSON, several good answers of one operation, headers of an answer, cookies, and answers without a status of their own, such as `4XX`.

### What is not taken

The program stops and says what to do:

- **OpenAPI 3.0, and YAML:** they are in [ROADMAP.md](ROADMAP.md).
- **A body that is not JSON,** such as an uploaded file: MCP cannot carry it. Such an operation can be marked "only over HTTP".
- **A body or an answer of several types,** since openapi-to-rust would take one of them and say nothing.
- **A document without a title or a version:** a client of MCP gets both as those of the server.
- **Webhooks and callbacks,** the requests that a service itself sends.
- **A reference out of the document,** one into the middle of another schema, and one that leads back to itself.
- **What the code would lose:** a pattern that Rust does not take, such as one that looks ahead; a default in a place where it cannot be put in; a parameter whose type openapi-to-rust does not understand.
- **What the code could not tell apart:** a schema or an operation with a name that the code has already, and two addresses that differ only in the name of a parameter.

### What is mended of openapi-to-rust

| What openapi-to-rust 0.26 does                                              | What is done                                                                    |
| --------------------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| leaves the defaults out, and gives the logic an `Option`                    | the logic gets the default, though the type stays an `Option`                   |
| writes for each `oneOf` how it is read, long code even where the program only writes it | taken out for types that stand only in answers                        |
| writes the summary alone over a method of the logic, and empty lines when there is none | the summary and the description stand there; without both, only the address |
| says only that a value is none of an enum                                    | the check of a request names all that are, by the function that the tools use    |
| derives `Debug` for types with secrets                                      | `Debug` of our own takes its place                                              |
| takes a parameter whose schema is a reference to a number for a text        | it gets a copy of the document with the schema itself in that place             |
| gives some marks a meaning of its own, such as that of `pattern` to `x-pattern` | its copy has no marks but `x-enum-varnames` and `x-enum-descriptions`       |
| makes a route of every operation                                            | the routes of those that are not open over HTTP are taken out                   |
| asks for `jsonschema` 0.49, for which it writes its code                    | the list of crates has 0.67, with many bugs mended: the code works with it too  |
| writes times with `chrono`, which [is no longer maintained][chrono]         | `jiff` takes its place, the crate that the author of `chrono` recommends        |

Both write times as RFC 3339 has them, but `jiff` leaves out the zeros at the end of a fraction: `.5Z`, not `.500Z`.

[chrono]: https://rustsec.org/advisories/RUSTSEC-2026-0543

### The crates of a host

The code needs three crates outside the list of licences: `matchit` (BSD-3-Clause), `foldhash` (Zlib) and `borrow-or-share` (MIT-0), and some crates in two versions. `deny.toml` allows each by its name for the examples, and keeps them out of the programs.

## From Smithy to OpenAPI

An extra for those whose contract is in Smithy.

```text
contract in Smithy
   ↓  smithy build, with its plugin openapi
model.json and an OpenAPI document
   ↓  smithy-openapi-marks: writes in what the plugin has lost, or stops
the whole OpenAPI document
```

### What the plugin loses

Found with version 1.75.1 of the plugin, by [a contract](marks/tests/carried/contract.smithy) with marks, words and defaults in every place that has them.

| In the contract                                                                  | What the plugin does                       | What `smithy-openapi-marks` writes                                    |
| -------------------------------------------------------------------------------- | ------------------------------------------ | --------------------------------------------------------------------- |
| A trait of the contract itself, such as `@allowedTo("staff")`                    | drops it                                   | `x-allowed-to: staff`; `true` for a trait without members             |
| The same with `@specificationExtension`                                          | writes it, but not beside a reference      | the same name and value in the other places                           |
| `@readonly`, `@idempotent`, `@sensitive`, `@internal`, `@retryable`, `@tags`, …  | drops them, or keeps a hint for some types | `x-readonly: true` and so on                                          |
| The description, title or default of a member whose type is a reference          | drops it, or puts the default into `allOf` | `description`, `title`, `default` beside `$ref`                       |
| The description of an input without a body                                       | drops it                                   | `x-input` of the operation                                            |
| The description and the marks of a value of an enum                              | drops them                                 | `x-enum-values` of the enum                                           |
| `@sensitive` on a structure, a list, a number or a time                          | writes `format: password`, which is for a text | takes it out where the type is not `string`                      |
| The message of `@deprecated`, and the trait on a service or an answer             | drops it, or adds it to the description    | `x-deprecated`                                                        |
| The title of an operation                                                        | drops it                                   | `summary`                                                             |
| A limit of a member that takes the place of that of its shape                    | mixes the two                              | the limit of the member alone                                         |
| `= null`, by which a member says that it has no default                           | writes `default: null`                     | nothing: it takes the default out, and that of the shape too          |
| `@optionalAuth`                                                                  | drops it, so that everyone has to show who they are | `{}` in `security` of the operation: nothing has to be shown |
| `Byte`, `Short`, `BigInteger`                                                    | writes any number                          | `minimum` and `maximum`, or `type: integer`                           |
| `Blob`                                                                           | names an encoding that does not exist      | `contentEncoding: base64` and `format: byte`, which generators expect |

How a mark is written:

- **Its name** is that of the trait, in small letters with dashes. Two traits that would get one name are refused.
- **Its place** is the operation, the schema of the member or of the shape. A mark of a member goes before the same mark of its shape, as in Smithy.

**The code of an error.** With `--constant 'example.library#errorCode=code'` the value of the trait becomes the only value, `const`, of the member `code` in the schema of the shape that has the trait. It can be given several times, each time with another trait. For a member of the type `String` openapi-to-rust then makes a type with this one value, which nobody can mistake; one that is an enum keeps the type of the enum, and the logic says which value. The mark itself stays in the document too.

What stops the program:

- **A constant that does not fit:** a trait that the contract does not have or whose value is no text, a shape without the member, a member that can be left out, that is no text, whose enum or `@length` does not allow the value, or that has another default; and two traits that give it different values. The trait has to stand on a structure. A `@pattern` is not held against the value.
- **A trait of Smithy that it does not know,** since what it says could be lost.
- **A way in that the plugin does not know,** such as `@httpDigestAuth`. It writes `@httpBearerAuth`, `@httpBasicAuth` and `@httpApiKeyAuth` as `security`, and that is held against the contract.
- **Two errors of one operation with one status that nobody could surely tell apart** over HTTP. They can be told apart when one has a required member that the other does not have at all, or when a member that both require never has the same value in both: a constant, or two enums without a common value. A member that can be left out tells nothing.
- **A limit, a member, an error or an operation that is not in the document** as the contract has it. The plugin leaves out a limit that stands on a member whose type is a reference: put it on the shape.
- **What OpenAPI has no room for:** an operation without `@http`, a query written into the address, a label of several segments, a header with a name that OpenAPI passes over, and a header of an error that shares its status with another.
- **What the ready generators or MCP cannot carry:** a time in another format than `date-time`, and bytes as a whole payload. Resources are not known yet and are refused too.
- **A number with more digits than can be kept,** about 17 of them beside a decimal point.

What is not looked at: an operation that the service does not name, as it is no part of the service. And `@required` on the whole payload of an answer leaves no trace, since OpenAPI takes a body of an answer to be always there.

The keys of the document stand by the alphabet: no generator goes by their order.

After the walk through both files a second one goes through the contract alone and looks whether a shape or a member was passed by.

### The settings of Smithy

`smithy-build.json` of [the example](examples/library/smithy-build.json) has them all.

| Setting                               | Why                                                                   |
| ------------------------------------- | --------------------------------------------------------------------- |
| transform `flattenAndRemoveMixins`    | without it `model.json` has mixins, which are refused                 |
| `"version": "3.1.0"`                  | before 3.1 nothing may stand beside a reference                       |
| `"useIntegerType": true`              | without it a whole number becomes any number, which is refused        |
| `"onErrorStatusConflict": "oneOf"`    | without it one of two errors with one status is lost, which is refused |

`smithy lock` writes `smithy-lock.json`, which holds the plugins and their checksums. Commit it.

## What is told to the user

- **Everything at once:** a refusal names every problem that was found, in an order that depends on nothing but them. Each says where it is, what it is and what to do.
- **The place** in a document is its pointer, such as `#/components/schemas/Book`. In a contract it is the ID of a shape or a member, since `model.json` does not say from which line it came.
- **The exit status** is 1 when the contract is refused, and then nothing is written, and 2 when the program could not do its work.
- **The checks of Smithy are not made again.**

## The folders

```text
command/    the crate unisono-generator, with the program unisono
contract/   the crate openapi-mcp-contract: reading a file and refusing one
examples/   contracts made up to show and to test the programs, each with its OpenAPI document and
            a program made from it
marks/      the crate smithy-openapi-marks
rust/       the crate openapi-mcp-rust; parts/ holds the files that are the same for all
```

Every program is written in Rust, whatever it writes. The library `contract` holds what has to be the same in all of them. It has no version of its own that anybody sees: a change in it stands in the changelog of every program.

## The releases

Each program is released by itself, by [one workflow](../.github/workflows/release.yml) of GitHub.

1. **`mise run release -- rust 0.1.0`** sets the version and makes its part of the changelog from the records of changes. That is a commit of its own on `main`.
2. **A rehearsal:** the workflow, started by hand for a program, does all of the below but publish and install.
3. **A tag starts the release** and names the program and the version: `openapi-mcp-rust-v0.1.0`.

What the workflow does:

- **It checks first:** the tag stands on `main` and agrees with the version and the changelog of the program, and the gate passes.
- **It builds five files,** each on a machine of that system: Linux on x64 and arm64, macOS on arm64, Windows on x64 and arm64. There the tests run, and the ready program is tried. `openapi-mcp-rust` checks the code of the examples, so every system writes the same bytes.
- **It publishes** the files with their checksums and with attestations of GitHub, which say from which commit they were built. What is published cannot be changed any more: the repository has immutable releases.
- **It installs the program** from the release on each system with mise, as a user does.

A program needs no library that has to be installed. For Linux it is built with musl and needs none at all, so it runs on every distribution. For Windows and macOS it needs only what is a part of the system.
