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
- [x] CI runs the tests on all five: Linux and Windows on x64 and ARM, macOS on ARM.
- [ ] The checks have run green on all five. Until the first push only Linux on x64 is known.
- [ ] _Decide:_ where the crates are given out. The tag of git is enough to take them, and crates.io can come later.
- [ ] A change of a contract that breaks its callers is found before it is committed: `buf breaking` in the gate, as soon as the contracts are on `main`.

## 3. The first real application

**Done when** an application runs on the framework and works around nothing in it.

- [ ] The times and sizes of a program can be set, and how many calls it answers at once. Over MCP one call may take 100 MB of memory.
- [ ] _Decide:_ how a service for neighbours only stays closed to others when the components live in two programs. Now everyone who is signed in can call it.
- [ ] An address by which a system that runs programs sees that one is alive and ready.
- [ ] A call that waits for a neighbour of a neighbour has one time for all of it. Now each waits up to 30 seconds by itself.
- [ ] TLS to a neighbour in another program, with the certificates that the system trusts. Now only `http://` is taken.
- [ ] Sign-in takes other algorithms than RS256, when an issuer needs one.

## 4. Go

**Done when** a component in Go calls one in Rust and is called by it, and its example passes the tests from outside.

- [x] MCP as one more protocol of connect-go.
- [ ] The library, sign-in and the example.
- [ ] The limits of the fields are checked by an interceptor with protovalidate, as in Rust. MCP for connect-go only tells them to an agent.

## Later

- [ ] Methods that stream.
- [ ] Calls in the name of a component, when no person is behind them.
- [ ] The numbers of our options are registered with proto. Now they are from the range for private use. A contract names an option and not its number, so whoever takes the new version only writes the files again.
- [ ] _Decide:_ whether MCP is offered to the projects of Connect.
