# Tests

- **A test is seen to fail first,** for the reason it was written, and only then is the code written or mended. A bug begins with a test that shows it.
- **Every rule has a contract that breaks it** and is refused: a folder in `tests/refused/` of the program with `message.txt`, the exact message, and those files that break the rule; the others stand once beside the folders. Write the message by hand before the code; do not copy what the program says.
- **A contract breaks one rule,** or shows that several problems are told at once.
- **`cargo test` needs no other tool,** no network, no Smithy CLI and no openapi-to-rust: what they write is committed, or stands in the test as a text.
- **The domain is made up:** the library that lends books.
- **What the framework promises** is tested from outside, in `tests/outside/`, by the address of the programs and in both forms, one program and two. These tests know nothing of Rust: another language has to pass them too. What cannot be seen from there is tested in the crate.
- **What the generated code does** without the framework is tested in `generator/examples/*/rust/tests/`, over HTTP and over MCP.
