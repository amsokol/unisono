# Generated files

- **They are committed,** and written only by `mise run gen`. Never edit one by hand: change the contract or the generator.
- **A build never generates:** no `build.rs`, no macro that reads a contract, no `go generate` as a step of a build, neither here nor in what the generator writes.
- **After a change of a contract or of the generator** run `mise run gen` and commit the result with it. `mise run gen:check`, a part of the gate, fails when a file is not what the current tools write.
- **Read the difference.** The generated code is the product: a changed file is a change for every user, and may be a breaking one.
- **The same input gives the same bytes** on every machine. Nothing written depends on the time, on a path of the machine, on the order of a hash map or on the system.
- **The files in Smithy of the framework** are a part of the program `unisono`. After a change in one, `mise run gen` writes every component anew.
- **Editors** read `smithy-build.json` in the root, and nothing else does. A new contract, or a new file in Smithy of an extension, is added to its list, or the editor shows every name in it as unknown.
