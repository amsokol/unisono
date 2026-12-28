---
paths:
  - "**/*.rs"
  - "**/Cargo.toml"
  - "clippy.toml"
---

# Rust

- **No panic outside tests:** no `unwrap`, `expect`, `panic!`, `assert!`, `todo!` or an index that can miss. What can fail gives a `Result`. No `unsafe`. The lints of the workspace hold most of it.
- **No warnings:** `clippy::pedantic` is on, and `allow` is not used to silence it. Two places are different: what others generate, and `expect` with a reason where the interface that connect-rust writes leaves no other way.
- **Every crate** has `[lints] workspace = true`.
- **Every public item has a doc comment** that says what it does, when it fails and what it assumes, without a pointer to a document of the repository. A comment inside the code says why, not what.
- **A message for the user** says where, what and what to do, in plain words.
- **Nothing unknown is passed over.** A `match` on what comes from a contract ends in a refusal, never in an arm that does nothing without a comment that says why that is right.
- **Look up what is new.** The toolchain is newer than what you remember: use a stable feature that makes the code shorter or clearer.
