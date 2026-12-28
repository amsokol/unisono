# Tests

- **A test is seen to fail first,** for the reason it was written, and only then is the code written or mended. A bug begins with a test that shows it.
- **What the framework promises** is tested from outside, in `tests/outside/`, by the address of the programs, in every form and over every protocol. These tests know nothing of Rust: another language has to pass them too.
- **What only bad logic shows,** such as a panic, is tested in `example/library/rust/tests/`, with logic that is written for it. The rest is tested in the crate.
- **Every rule for contracts has one that breaks it** and is refused: a folder in `tests/refused/` with the contract and the message in `message.txt`. Write the message by hand before the code; do not copy what the program says. A contract breaks one rule.
- **That a good contract gives the right files** is held by the example: `mise run gen:check`. Read what has changed there.
- **`cargo test` needs no other tool** and no network. The tests in Go run buf.
- **The domain is made up:** the library that lends books.
