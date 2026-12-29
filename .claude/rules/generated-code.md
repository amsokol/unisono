# Generated files

- **They are committed,** and written only by `mise run gen`. Never edit one by hand: change the contract, or the program that writes it.
- **A build never generates:** no `build.rs`, no macro that reads a contract, no `go generate` as a step of a build.
- **After a change of a contract, of a tool or of `protoc/`** run `mise run gen` and commit the result with it. `mise run gen:check`, a part of the gate, fails when a file is not what the current tools write.
- **Read the difference.** What is generated is the product: a changed file is a change for every user, and may be a breaking one.
- **What a library writes is not mended afterwards.** If a description or the code is wrong, the cause is in the contract, in our program or in the library.
- **The same input gives the same bytes** on every machine. Nothing written depends on the time, on a path of the machine, on the order of a map or on the system.
- **All that is generated lies in folders with the name `generated`,** the code by its language, and nothing else does. In Rust it is the whole crate: `path = "generated/rust/lib.rs"` in its `Cargo.toml`. Only `tests/packaging` has a crate around it, to show that an application may lay the code out in its own way.
