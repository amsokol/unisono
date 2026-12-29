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

**Status: early.** It works for Rust. For Go there is only MCP so far, and the rest comes later: [ROADMAP.md](ROADMAP.md).

## Why it is made

For agents that write code, several of them at once on one program.

An agent begins each task knowing nothing of the program. It sees what it has read, and takes the shortest way that nothing stops it from taking. Asking it to be careful helps for a while. Then one component reaches into the code of another, whoever comes next has to read both, and a change in one place breaks the work of somebody else in another. So the borders have to be such that a machine holds them, and tells at once who has crossed one:

- **What to read is small and known.** To call a neighbour, an agent reads its contract and none of its code: what a method does, what it takes, how it fails. This does not grow with what lies behind it.
- **Work goes on side by side.** Once a contract is agreed, one agent writes the logic behind it and another the logic that calls it, each in a folder of its own. Until the neighbour is there, a stand-in with the same interface answers in its place.
- **A machine finds the mistake, and early.** `buf lint` refuses a contract that says too little. Code that does not fit the contract does not compile. A program in which nobody carries out an option does not start, and an answer that breaks the contract goes to nobody.
- **What everybody forgets is not in the logic.** Who calls, the limits of the input and the log are settled around every call, and in the same way for a component that was written in a hurry.
- **An agent is also who calls.** The same contract gives it tools, with the descriptions and limits that the logic is held to.

What this does not give, and nobody should expect:

- **Good logic.** A contract says what goes in and out, and not whether the answer is right. Tests and a review do that, as before.
- **Good borders.** Where a program is cut in the wrong places, every task touches three contracts, and the agents wait for each other. That is decided by whoever leads the work, before the code.
- **Anything for a small program.** One component that one agent writes is done sooner without all this.

That agents do better work with it than without it is what it is made for, and it has not been measured yet.

## What it is made of

It is built on [Connect RPC](https://connectrpc.com/) and adds only what is missing there:

- **MCP as one more protocol.** A service answers over Connect, gRPC, gRPC-Web and MCP, all at one address. An agent gets as tools those methods that the contract marks for it. It is a package that works with Connect alone, without the rest of the framework: [for connect-rust](mcp/rust) and [for connect-go](mcp/go/connectmcp).
- **Options for contracts,** such as `(unisono.signin.v1.callers)`, and extensions that carry them out. [Sign-in](proto/unisono/signin/v1/sign_in.proto) by OAuth 2 and OpenID Connect comes with the framework. Your own ones are made the same way, and the framework need not know of them.
- **Calls between components.** The generated client of Connect goes through memory in one program and over the network between two, in the name of the same caller.
- **One chain.** With one more package every call can be seen on its way through all programs, with the lines of the log that belong to it, by [OpenTelemetry](ARCHITECTURE.md#the-chain-of-calls).
- **Descriptions.** From the same contract come a document of OpenAPI and a list of tools for MCP.

## What it does not do

It has no database, no migrations, no jobs, no events and no rights. How a component keeps its data and what it does with a call is its own affair.

It hides no network either: every call of a neighbour can end with "unavailable", and no transaction reaches over two components.

## How it looks

A method of a contract, with an option of an extension of the application's own:

```proto
// Lends a book to whoever calls.
rpc LendBook(LendBookRequest) returns (LendBookResponse) {
  option (unisono.signin.v1.callers) = CALLERS_SIGNED_IN;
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
let loans = program.component(Desk::new(&program.nearby(&copies)).loans())?;
let open = program.open(&[books, loans])?;
```

When the books live in another program, one line is different: `program.at("http://books.internal:8080".parse()?)?` in place of `program.nearby(&copies)`.

All of it is in [example/](example): a library with two components and an extension of its own. To see it work, install [mise](https://mise.jdx.dev/getting-started.html) and run:

```bash
mise install
cargo test --package library
```

The tests start the programs in every form and call them from outside, over every protocol.

## How to take it

Everything has one version, and the [changelog](CHANGELOG.md) says what is in it.

- **The plugins, the protos with our options and the skills** come in an archive for Linux and Windows on x64 and ARM, and for macOS on ARM. [mise](https://mise.jdx.dev/) brings it, and nobody copies a file by hand. This goes into the `mise.toml` of the application once:

  ```toml
  [tools]
  buf = "latest"
  "github:amsokol/unisono" = "<version>"
  "http:protovalidate" = { version = "1.3.0", url = "https://github.com/bufbuild/protovalidate/releases/download/v{{ version }}/protovalidate-{{ version }}.tar.gz" }

  [tasks.protos]
  description = "Put the protos of others into .cache/proto, where buf and editors find them"
  shell = "bash -euc"
  run = '''
  rm -rf .cache/proto
  mkdir -p .cache/proto/buf/validate
  cp -R "$(mise where github:amsokol/unisono)"/proto/* .cache/proto/
  cp "$(mise where http:protovalidate)"/proto/protovalidate/buf/validate/*.proto .cache/proto/buf/validate/
  '''

  [tasks.gen]
  description = "Write the descriptions and the code of the contracts"
  depends = ["protos"]
  run = "buf generate"

  [tasks."lint:breaking"]
  description = "Fail when a contract breaks whoever calls it as it was in the last release"
  depends = ["protos"]
  shell = "bash -euc"
  run = '''
  before=$(mktemp -d)
  trap 'rm -rf "$before"' EXIT
  git archive "$(git describe --tags --abbrev=0 --match 'v*')" | tar -x -C "$before"
  cp -R .cache "$before"
  buf breaking --exclude-imports --against "$before"
  '''
  ```

  From then on `mise run gen` does it all. The task `protos` runs by itself before it, because buf reads only what lies in the project. In `buf.yaml` the folder `.cache/proto` is one more of the modules, and git ignores it. The rules for contracts, and for [changes of them](ARCHITECTURE.md#when-it-changes), stand there too:

  ```yaml
  lint:
    use: [STANDARD, UNISONO_CALLERS, UNISONO_INPUT_LIMITS, UNISONO_PRESENCE]
    ignore: [.cache/proto]
  breaking:
    use: [PACKAGE, UNISONO_BREAKING]
  plugins:
    - plugin: buf-plugin-unisono
  ```

- **The crates** `unisono`, `unisono-otel`, `unisono-sign-in` and `connectrpc-mcp` come by the tag:

  ```toml
  [dependencies]
  unisono = { git = "https://github.com/amsokol/unisono", tag = "v<version>" }
  ```

  The crate of a contract needs others too, the same for every contract, in the versions and with the features that the framework has: take them from the [Cargo.toml](example/books/api/Cargo.toml) of the books and the [one at the root](Cargo.toml).

- **MCP for connect-go:** `go get github.com/amsokol/unisono/mcp/go/connectmcp@v<version>`. It checks no limits of protovalidate: an interceptor of your server does that, for every protocol.

- **Skills for the agents that write the application** say how a contract, a component and an extension are written, and what is easily done wrong. They come in the archive too, in the form of [Agent Skills](https://agentskills.io). This task puts them where Claude Code looks for them; run it again with each new version, and commit what it brings, so that every agent has them from the start:

  ```toml
  [tasks.skills]
  description = "Put the skills of unisono where agents find them"
  shell = "bash -euc"
  run = '''
  rm -rf .claude/skills/unisono-*
  mkdir -p .claude/skills
  cp -R "$(mise where github:amsokol/unisono)"/skills/* .claude/skills/
  '''
  ```

- **What agents had better not read** is the generated code. All that they need of a contract stands in its `.proto`, and what is made of it is many times as long: of the two contracts of the example, 184 lines, come 13,000 lines of Rust. With this in the `.claude/settings.json` of the application, Claude Code does not open, search or change a file in any folder `generated`:

  ```json
  { "permissions": { "deny": ["Read(generated/**)"] } }
  ```

  It is there against mistakes, not against intent: a command of the shell that reads a whole tree, such as `grep -r`, still finds what is in there. A review sees each change of it with `git diff`.

What makes the code of a contract, buf and the plugins of others, is in the [mise.toml](mise.toml) here, how they are run in the [buf.gen.yaml](example/books/api/buf.gen.yaml) of the books, and all that `buf lint` looks at in the [buf.yaml](buf.yaml). The plugins of buffa and connect-rust are not made for Windows on ARM: there the code of a contract is not written, but all else works.

## How to call it from another language

Nothing of unisono is needed for it. Every method is a `POST` with JSON, whoever calls signs in with `Authorization: Bearer <token>`, and `<name>.openapi.yaml` says the rest, so a generator that reads OpenAPI 3.1 writes the client. At the same address answers gRPC, for which the client is made from the `.proto`.

**In Java with Spring Boot 4** the [OpenAPI Generator](https://openapi-generator.tech/docs/generators/java) does it, tried with 7.29.0 on the books of the example. It makes a client over `RestClient`, which needs `spring-boot-starter-restclient`, and for the names of the errors `com.google.api.grpc:proto-google-common-protos`:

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
          <!-- Without it the client breaks at the first value that is newer than itself. -->
          <enumUnknownDefaultCase>true</enumUnknownDefaultCase>
        </configOptions>
      </configuration>
    </execution>
  </executions>
</plugin>
```

The errors that the contract names for a method are an enum, and the answer has the name of the one that happened. Connect puts it into a detail, as a message of protobuf:

```java
var client = new ApiClient().setBasePath("http://books.internal:8080");
client.setBearerToken(() -> token);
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
- **Nothing refers to the enums of the errors** in the description. A generator that leaves such schemas out has to be told to keep them; this one does by itself.
- **To try it,** start `books` of the example. The program `library` keeps `CopiesService` to itself.

## Read on

- [ARCHITECTURE.md](ARCHITECTURE.md): how to write a contract, a component and an extension, and why it is made so.
- [CLAUDE.md](CLAUDE.md): how to work on it, for people and for agents.

## Licence

[Apache 2.0](LICENSE).
