# unisono

A framework for programs that are made of components. _Unisono_ is Italian for "in unison": many voices, each on its own, that sound as one.

A component is described by a contract in [proto](https://protobuf.dev/): what it takes, what it gives, which limits hold and who may call it. The logic stands behind the contract, and other components call it by the contract alone. Whether they live in the same program or in another one is said when the program starts, and nothing in the logic changes.

```mermaid
flowchart LR
    agent(["an agent"]) -->|MCP| loans
    other(["a program"]) -->|"Connect, gRPC, gRPC-Web"| loans
    subgraph one ["one program, or two"]
        loans["<b>loans</b>"] -->|"in memory, or Connect"| books["<b>books</b>"]
    end
```

**Status: early.** It works for Rust and for Go, also with components of both languages side by side.

## Why it is made

For agents that write code, several of them at once on one program.

An agent begins each task knowing nothing of the program. It sees what it has read, and takes the shortest way that nothing stops it from taking. Asking it to be careful helps for a while. Then one component reaches into the code of another, whoever comes next has to read both, and a change in one place breaks the work of somebody else in another. So the borders have to be such that a machine holds them, and tells at once who has crossed one:

- **What to read is small and known.** To call a neighbour, an agent reads its contract and none of its code: what a method does, what it takes, how it fails. This does not grow with what lies behind it.
- **Work goes on side by side.** Once a contract is agreed, one agent writes the logic behind it and another the logic that calls it, each in a folder of its own. Until the neighbour is there, a stand-in with the same interface answers in its place.
- **A machine finds the mistake, and early.** `buf lint` refuses a contract that says too little, and `unisono borders` a component that takes the code of another one. Code that does not fit the contract does not compile. A program in which nobody carries out an option does not start, and an answer that breaks the contract goes to nobody. Only the messages of [a stream](ARCHITECTURE.md#a-component-subscribes-to-another-one) are not held to its limits, such as `required`, but to UTF-8 and to their size.
- **What everybody forgets is not in the logic.** Who calls and what they may do, the limits of the input and the log are settled around every call, and in the same way for a component that was written in a hurry.
- **An agent is also who calls.** The same contract gives it tools, with the descriptions and limits that the logic is held to.

What this does not give, and nobody should expect:

- **Good logic.** A contract says what goes in and out, and not whether the answer is right. Tests and a review do that, as before.
- **Good borders.** Where a program is cut in the wrong places, every task touches three contracts, and the agents wait for each other. That is decided by whoever leads the work, before the code.
- **Anything for a small program.** One component that one agent writes is done sooner without all this.

That agents do better work with it than without it is what it is made for, and it has not been measured yet.

## What it is made of

It is built on [Connect RPC](https://connectrpc.com/) and adds only what is missing there:

- **MCP as one more protocol.** A service answers over Connect, gRPC, gRPC-Web and MCP, all at one address. An agent gets as tools those methods that the contract marks for it, one that knows the tasks of MCP hears by itself how work ends that takes longer than a call, and one that knows its events hears what has happened. It is a package that works with Connect alone, without the rest of the framework: [for connect-rust](mcp/rust) and [for connect-go](mcp/go/connectmcp).
- **Options for contracts,** such as `(unisono.auth.v1.callers)`, and extensions that carry them out. Two come with the framework: [`auth`](proto/unisono/auth/v1/auth.proto), the sign-in by OAuth 2 and OpenID Connect, and [`authz`](proto/unisono/authz/v1/authz.proto), which asks by [AuthZEN](https://openid.net/specs/authorization-api-1_0.html) who may call a method, and whose agent hears of it. Your own ones are made the same way, and the framework need not know of them.
- **Calls between components.** The generated client of Connect goes through memory in one program and over the network between two, in the name of the same caller.
- **Subscriptions between components.** One publishes data, and whoever has subscribed gets them at once, in the same program as in another one. It is [a method that answers with a stream](ARCHITECTURE.md#a-component-subscribes-to-another-one) and nothing more, so a program in any language can listen too.
- **One chain.** With one more package every call can be seen on its way through all programs, with the lines of the log that belong to it, by [OpenTelemetry](ARCHITECTURE.md#the-chain-of-calls).
- **Descriptions.** From the same contract come a document of OpenAPI and a list of tools and events for MCP.

## What it does not do

It has no database, no migrations, no jobs and no broker, and it does not know who has which rights: it asks. How a component keeps its data, what it says to another one and what it does with a call is its own affair.

It hides no network either: every call of a neighbour can end with "unavailable", and no transaction reaches over two components.

It keeps no crowd away. A program limits how many calls it works on at once, but how many connections there are, and who has been silent on one for too long, is the work of a proxy. We recommend [Envoy](https://www.envoyproxy.io/) beside each program that strangers can reach: it holds the connections, lets the calls of a rush wait their turn and lets go whoever says nothing. [What a program without one does not keep off](ARCHITECTURE.md#a-program).

## How it looks

A method of a contract, with an option of an extension of the application's own:

```proto
// Lends a book to whoever calls.
rpc LendBook(LendBookRequest) returns (LendBookResponse) {
  option (unisono.auth.v1.callers) = CALLERS_SIGNED_IN;
  option (unisono.authz.v1.to_call).needs = "loans.lend";
  option (unisono.authz.v1.to_call).on = {
    type: "book"
    id: "book_id"
  };
  option (unisono.authz.v1.to_see).needs = "loans.see";
  option (unisono.mcp.v1.tool) = true;
  option (unisono.problem.v1.problems) = "BOOK_NOT_THERE";
  option (library.journal.v1.journaled) = "BOOK_LENT";
}
```

A program with two components, one of which calls the other:

```rust
let program = Program::new("library", "1.0.0", &contracts, extensions)?;
let books = program.component(shelf.books())?;
let copies = program.component(shelf.copies())?;
let loans = program.component(Desk::new(&program.nearby(&copies), lent).loans())?;
let open = program.open(&[books, loans])?;
```

The same in Go, each line without its `if err != nil`:

```go
program, err := unisono.NewProgram("library", "1.0.0", contracts, extensions)
books, err := program.Component(shelf.Books)
copies, err := program.Component(shelf.Copies)
loans, err := program.Component(NewDesk(program.Nearby(copies), lent).Loans)
routes, err := program.Open(books, loans)
```

When the books live in another program, one line is different: `program.at("http://books.internal:8080".parse()?)?` in place of `program.nearby(&copies)`. In Go the way there is a line of its own, `copies, err := program.At("http://books.internal:8080")`, and the desk takes it, `NewDesk(copies, lent)`. With `lent` the desk [publishes](ARCHITECTURE.md#a-component-subscribes-to-another-one) each loan that begins, for whoever has subscribed.

All of it is in [example/](example): a library with three components and an extension of its own. To see it work, install [mise](https://mise.jdx.dev/getting-started.html) and run:

```bash
mise install
cargo test --package library
mise run test:outside
```

The tests start the programs in every form and call them from outside, over every protocol. The last line does it with the programs in Go, and with one component in each language.

## How to take it

Everything has one version, and the [changelog](CHANGELOG.md) says what is in it.

- **The plugins, the protos with our options and the skills** come in an archive for Linux and Windows on x64 and ARM, and for macOS on ARM. [mise](https://mise.jdx.dev/) brings it, and nobody copies a file by hand. This goes into the `mise.toml` of the application once:

  ```toml
  [tools]
  buf = "latest"
  python = "latest"
  "github:amsokol/unisono" = "<version>"
  "http:protovalidate" = { version = "1.3.0", url = "https://github.com/bufbuild/protovalidate/releases/download/v{{ version }}/protovalidate-{{ version }}.tar.gz" }

  [tasks.protos]
  description = "Put the protos of others into .cache/proto, where buf and editors find them"
  shell = "python -c"
  run = '''
  import shutil, subprocess

  def copy(tool, inside, to):
      brought = subprocess.check_output(["mise", "where", tool], text=True).strip()
      shutil.copytree(f"{brought}/{inside}", to)

  shutil.rmtree(".cache/proto", ignore_errors=True)
  copy("github:amsokol/unisono", "proto", ".cache/proto")
  copy("http:protovalidate", "proto/protovalidate/buf/validate", ".cache/proto/buf/validate")
  '''

  [tasks.gen]
  description = "Write the descriptions and the code of the contracts"
  depends = ["protos"]
  # Each contract has a file that says what is made of it, and where it lies.
  run = [
    "buf generate --template books/api/buf.gen.yaml",
    "buf generate --template letters/api/buf.gen.yaml",
    "buf generate --template loans/api/buf.gen.yaml",
  ]

  [tasks."lint:breaking"]
  description = "Fail when a contract breaks whoever calls it as it was in the last release"
  depends = ["protos"]
  shell = "python -c"
  run = '''
  import shutil, subprocess, sys, tempfile

  last = ["git", "describe", "--tags", "--abbrev=0", "--match", "v*"]
  last = subprocess.check_output(last, text=True).strip()
  with tempfile.TemporaryDirectory() as folder:
      archive, before = f"{folder}/before.tar", f"{folder}/before"
      subprocess.run(["git", "archive", "--output", archive, last], check=True)
      shutil.unpack_archive(archive, before, filter="data")
      shutil.copytree(".cache/proto", f"{before}/.cache/proto")
      check = ["buf", "breaking", "--exclude-imports", "--against", before]
      sys.exit(subprocess.run(check).returncode)
  '''

  [tasks."lint:borders"]
  description = "Fail when anyone but a program takes the logic of a component"
  run = "unisono borders"

  [tasks.skills]
  description = "Put the skills of unisono into .claude/skills, where agents find them"
  run = "unisono skills"
  ```

  From then on `mise run gen` does it all. The two longer tasks are in Python because it does the same on Linux, macOS and Windows; any other language that the application has will do. The task `protos` runs by itself before it, because buf reads only what lies in the project. In `buf.yaml` the folder `.cache/proto` is one more of the modules, and git ignores it. The rules for contracts, and for [changes of them](ARCHITECTURE.md#when-it-changes), stand there too:

  ```yaml
  lint:
    use: [STANDARD, UNISONO_CALLERS, UNISONO_INPUT_LIMITS, UNISONO_PERMISSIONS, UNISONO_PRESENCE]
    ignore: [.cache/proto]
  breaking:
    use: [PACKAGE, UNISONO_BREAKING]
  plugins:
    - plugin: buf-plugin-unisono
  ```

- **The border between components** is held by `unisono borders`, the task `lint:borders` above, for components in Rust and in Go. Cargo lets any crate take any other, and Go any package. This command refuses whoever takes one with the logic of a component and is no program, also when one in between hands it on, and also when it is only for tests. Nobody has to write down a new component: a crate has logic when its code says `impl LoansService for …` of a service in a contract, and a package when it has a type with the methods of `LoansServiceHandler`. A program is a crate with a binary or a package `main`, and it has no logic of its own when it takes that of others. The command tells which logic and which programs it has found. What to know of it:
  - A library that puts a program together, and has no binary, is refused until the task names it: `unisono borders --program <crate or package>`.
  - Where nothing has logic, or no program takes it, there is nothing to hold, and it fails. An application that has only contracts so far takes the task with its first component and its program.
  - Stand-ins for the tests of several components, in a crate or a package of their own, are refused too: nobody can tell them from the neighbour. In Rust the function `stand_in` is no logic, in Go a mock is none that a program has written, and any other stand-in lies in the tests that need it.
  - In Go a type of your own around a client, with every method of the service, looks like logic too. It lies in the component that needs it, or has the client embedded and only those methods that it changes.
  - In Go what lies in the folders below a component belongs to it, such as its store and what helps its tests. A package there with a service of its own is a component of its own, unless the one above takes it. What has no service is refused to nobody: what others must not take lies below `internal/`, which Go itself holds.
  - It looks at the `Cargo.toml` and the `go.mod` or `go.work` of the folder where it runs, or above it. An application that has its languages in folders of their own runs it in each.
  - It does not see what a macro or a build script in Rust writes, nor what in Go is built only for another system or with a tag, or is put together inside of a function.

- **The crates** `unisono`, `unisono-auth`, `unisono-authz`, `unisono-telemetry` and `connectrpc-mcp` come by the tag:

  ```toml
  [dependencies]
  unisono = { git = "https://github.com/amsokol/unisono", tag = "v<version>" }
  ```

  The crate of a contract needs others too, the same for every contract, in the versions and with the features that the framework has: take them from the [Cargo.toml](example/books/api/Cargo.toml) of the books and the [one at the root](Cargo.toml).

- **The packages for Go** are one module: `library/go/unisono`, `extensions/auth/go/auth`, `extensions/authz/go/authz` and `extensions/telemetry/go/telemetry`. A program gets only what it takes of it: without `telemetry` nothing comes along that sends to a collector. The plugins that protobuf and Connect have for Go are tools of the module, in the versions that the framework has, and run as `[go, tool, protoc-gen-go]`:

  ```bash
  go get github.com/amsokol/unisono@v<version>
  go mod edit -tool=google.golang.org/protobuf/cmd/protoc-gen-go -tool=connectrpc.com/connect/v2/cmd/protoc-gen-connect-go
  go list -mod=mod tool
  ```

  When a neighbour names one error more, a `match` in Rust does not compile any more, but a `switch` in Go does. [golangci-lint](https://golangci-lint.run/) finds it, with this in its settings, the `.golangci.yaml`:

  ```yaml
  version: "2"
  linters:
    enable: [exhaustive]
  ```

- **MCP for connect-go,** without the rest of the framework: `go get github.com/amsokol/unisono/mcp/go/connectmcp@v<version>`. It checks no limits of protovalidate: an interceptor of your server does that, for every protocol.

- **Skills for the agents that write the application** say how a contract, a component and an extension are written, and what is easily done wrong. They come in the archive too, in the form of [Agent Skills](https://agentskills.io), each with all that it links to, so that an agent needs no network for them, and `mise run skills` puts them where Claude Code looks for them, `.claude/skills`. `unisono skills <folder>` takes another folder of the application. What begins with `unisono-` in there belongs to the framework: a skill that a new version has no more is taken out. Run it again with each new version, and commit what it brings, so that every agent has them from the start. It says when a `go.mod` or a `Cargo.lock` of the application still has the library in another version, for the two are brought up to date in different places.

- **What agents had better not read** is the generated code. All that they need of a contract stands in its `.proto`, and what is made of it is many times as long: of the three contracts of the example, 565 lines, come 39,000 lines of Rust. With this in the `.claude/settings.json` of the application, Claude Code does not open, search or change a file in any folder `generated`:

  ```json
  { "permissions": { "deny": ["Read(generated/**)"] } }
  ```

  It is there against mistakes, not against intent: a command of the shell that reads a whole tree, such as `grep -r`, still finds what is in there. A review sees each change of it with `git diff`.

What makes the code of a contract, buf and the plugins of others, is in the [mise.toml](mise.toml) here, how they are run in the [buf.gen.yaml](example/books/api/buf.gen.yaml) of the books, which every contract has beside it, and all that `buf lint` looks at in the [buf.yaml](buf.yaml). The plugins of buffa and connect-rust are not made for Windows on ARM: there the code of a contract is not written for Rust, but all else works.

## How to call a component over the network

Nothing of unisono is needed for it. A program answers in all these ways at once, at one address, and whoever calls takes the first one that fits:

| Who calls | What they take | How the call goes | HTTP |
| --- | --- | --- | --- |
| A program in a language that has [Connect](https://connectrpc.com/docs/introduction/): Go, Rust, TypeScript, JavaScript, Python, Kotlin, Swift or Dart | the `.proto`; the plugin of Connect writes the client | Connect: a `POST`, in the binary form of proto or in JSON. Told to, the same client speaks gRPC or gRPC-Web, and in a browser all but gRPC | 1.1 or 2; for gRPC 2 |
| A program in a language that has only gRPC, such as Java | the `.proto`; the plugin of gRPC writes the client | gRPC | 2, all the way |
| A program that wants nothing to do with proto | `<name>.openapi.yaml`; a generator that reads OpenAPI 3.1 writes the client, or nobody does: `curl` is enough | the same `POST`, in JSON | 1.1 or 2 |
| An agent | nothing: it asks for the list of tools, those methods that the contract marks | MCP, at `/mcp` | 1.1 or 2 |

A call without any client:

```bash
curl http://books.internal:8080/library.books.v1.BooksService/FindBooks \
  --header 'Content-Type: application/json' --data '{"title": "dra"}'
```

- **Who calls** is said in the same way in all of them: `Authorization: Bearer <token>`.
- **The `.proto` alone is not enough:** it imports the options, ours and those of protovalidate. `buf export <folder of the contract> --output <folder>`, run where the contract lies and after `mise run protos`, puts it there with all that it needs. It is in edition 2024: `protoc` reads that from version 32 on, and the plugin for the language has to know it too.
- **A program speaks without TLS.** What stands in front of it adds that, and for gRPC it has to speak HTTP/2 with the program too.

Tried so far are clients in Rust and Go for the first row, in Rust for the second and in Java for the third, and Claude Code for the last.

### When a component is newer than its caller

A contract grows without a new version: a method, a field, a value of an enum. An older client goes on working. What is left to whoever writes the caller:

- **Every enum has a branch for a value that the caller does not know,** and it does something sensible: shows the name as it is, or passes the item over. By OpenAPI and MCP an enum in an answer is a string, and its description names the values that were known. In the code that is made from proto such a value is there as its number, `Unknown(9)` in Rust.
- **Code that is made from proto stays with the binary form.** Connect for Go and Rust takes it by itself, and for the web it is told `useBinaryFormat: true`. In JSON a value that is not known cannot be seen any more: Go and TypeScript leave the field empty, and Rust refuses the whole answer. MCP is JSON too.
- **The component goes first, then those who call it.** An older component does not know what is newer in a question. As a rule it refuses a value, but it passes over a field without a word.

A list that grows every week is no enum but data: a string in the contract, and a method that gives the list.

### In Java with Spring Boot 4

The [OpenAPI Generator](https://openapi-generator.tech/docs/generators/java) does it, tried with 7.29.0 on the books of the example. It makes a client over `RestClient`, which needs `spring-boot-starter-restclient`, and for the names of the errors `com.google.api.grpc:proto-google-common-protos`:

```xml
<plugin>
  <groupId>org.openapitools</groupId>
  <artifactId>openapi-generator-maven-plugin</artifactId>
  <version>7.29.0</version>
  <executions>
    <execution>
      <goals><goal>generate</goal></goals>
      <configuration>
        <inputSpec>${project.basedir}/books.openapi.yaml</inputSpec>
        <generatorName>java</generatorName>
        <library>restclient</library>
        <invokerPackage>example.books</invokerPackage>
        <apiPackage>example.books.api</apiPackage>
        <modelPackage>example.books.model</modelPackage>
        <generateApiTests>false</generateApiTests>
        <generateModelTests>false</generateModelTests>
        <!-- takeCopy, and not copiesServiceTakeCopy. -->
        <removeOperationIdPrefix>true</removeOperationIdPrefix>
        <configOptions>
          <useSpringBoot4>true</useSpringBoot4>
          <useJackson3>true</useJackson3>
          <openApiNullable>false</openApiNullable>
          <!-- `fromValue` gives it for a name that is newer than the client, and does not throw. -->
          <enumUnknownDefaultCase>true</enumUnknownDefaultCase>
        </configOptions>
      </configuration>
    </execution>
  </executions>
</plugin>
```

An enum in an answer is a string, and beside it stands the enum with the values that this client knows:

```java
var client = new ApiClient().setBasePath("http://books.internal:8080");
client.setBearerToken(() -> token);
var books = new BooksServiceApi(client);
for (var book : books.findBooks(new LibraryBooksV1FindBooksRequest().title("dra"), null, null).getBooks()) {
  switch (LibraryBooksV1Genre.fromValue(book.getGenre())) {
    case GENRE_NOVEL -> …
    case GENRE_POETRY -> …
    // One that is newer than this client. `book.getGenre()` has its name.
    case GENRE_UNSPECIFIED, UNKNOWN_DEFAULT_OPEN_API -> …
  }
}
```

The errors that the contract names for a method are an enum too, and the answer has the name of the one that happened. Connect puts it into a detail, as a message of protobuf:

```java
var copies = new CopiesServiceApi(client);
try {
  copies.takeCopy(new LibraryBooksV1TakeCopyRequest().id("dracula"), null, null);
} catch (RestClientResponseException e) {
  switch (LibraryBooksV1CopiesServiceTakeCopyError.fromValue(name(e))) {
    case BOOK_NOT_FOUND -> …
    case NO_COPY_LEFT -> …
    // It has no name, or one that this client does not know: only its status tells what it is.
    case UNKNOWN_DEFAULT_OPEN_API -> throw e;
  }
}

static String name(RestClientResponseException e) {
  try {
    for (var detail : new JsonMapper().readTree(e.getResponseBodyAsString()).path("details")) {
      if (detail.path("type").asString().equals("google.rpc.ErrorInfo")) {
        var info = Base64.getDecoder().decode(detail.path("value").asString());
        return ErrorInfo.parseFrom(info).getReason();
      }
    }
  } catch (JacksonException | InvalidProtocolBufferException other) {
    // The answer of something in between, such as a gateway, is no error of Connect.
  }
  return "";
}
```

What to know of it:

- **A new description is taken when the caller needs what is new,** and not at every build, or the same code would build today and not tomorrow. The caller keeps the file, or names the release that it comes from. It may wait as long as it likes: methods and fields are only added, and what would break a caller goes into [a new version of the package](ARCHITECTURE.md#when-it-changes), `v2` beside `v1`.
- **The last two arguments** are the version of the protocol, which may be left out, and how long the caller waits, in milliseconds.
- **`debug`,** which stands beside `value` in a detail, has the same as JSON, but it is there for people: Connect forbids a client to depend on it.
- **`ConnectError`,** the class for the whole error, needs one more setting: Connect writes the `value` of a detail in Base64 without padding, and Jackson refuses that. A mapper with `defaultBase64Variant(Base64Variants.MIME_NO_LINEFEEDS.withReadPadding(PaddingReadBehaviour.PADDING_ALLOWED))` reads it, and `ApiClient` takes one.
- **A `oneof` of proto** becomes a field for each choice, of which one is set. Java does not check that it is only one; the component does.
- **Nothing refers to the enums of the errors** in the description, nor to one that only answers have. A generator that leaves such schemas out has to be told to keep them; this one does by itself.
- **To try it,** start `books` of the example. The program `library` keeps `CopiesService` to itself.

## Read on

- [ARCHITECTURE.md](ARCHITECTURE.md): how to write a contract, a component and an extension, and why it is made so.
- [CLAUDE.md](CLAUDE.md): how to work on it, for people and for agents.

## Licence

[Apache 2.0](LICENSE).
