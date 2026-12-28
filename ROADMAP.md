# Roadmap

What comes in which order. How the framework works is in [ARCHITECTURE.md](ARCHITECTURE.md); the programs of the generator had [a roadmap of their own](generator/ROADMAP.md) before they came here.

- **A task is ticked in the commit that finishes it.**
- **_Decide_ marks a choice of the owner,** made before the code.

## 1. The base in Rust

**Done when** the example gives the same answers as one program and as two, over HTTP and over MCP, and nothing between the contract and the logic is written by hand.

- [x] The example with its contracts, and tests that look from outside.
- [x] Calls in memory and over HTTP by one client, which knows only the contract of the neighbour.
- [x] HTTP and MCP open outside as the application says; operations for neighbours are not there.
- [x] Extensions around both sides of a call. Sign-in with the framework, the journal with the example.
- [x] The generator writes the client, and one command does the whole way from the contract.
- [x] The cost of a call is measured.

## 2. The first real application

**Done when** an application runs on the framework and works around nothing in it.

- [x] _Decide:_ the name.
- [x] _Decide:_ whether the repository is open. It is.
- [ ] _Decide:_ one version for all of it, as the framework is one thing, in place of one for each program of the generator. Until then the framework has no release.
- [ ] The times and sizes of [call.md](call.md#times-and-sizes) can be set.
- [ ] An address by which a system that runs programs sees that one is alive and ready.
- [ ] A call that waits for a neighbour of a neighbour has one time for all of it. Now each waits up to 30 seconds by itself.
- [ ] In an application of its own, editors know the files in Smithy of the framework. Now they show its names as unknown there, since only the command brings them along. In this repository `smithy-build.json` names them.
- [ ] A change of a contract that breaks its callers is found before it is committed, by `smithy diff`.
- [ ] Sign-in takes other algorithms than RS256, when an issuer needs one.

## 3. More languages

**Done when** a component in the new language calls one in Rust and is called by it, and its example passes the tests from outside.

- [ ] Go: the library, sign-in, and what the generator writes.
- [ ] Java, when there is an application for it.

## Later

- [ ] Calls in the name of a component, when no person is behind them.
- [ ] Clients take answers that are not JSON, have headers that count, or come in several good forms. Now such an operation is refused by the generator.
