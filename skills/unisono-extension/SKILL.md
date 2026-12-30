---
name: unisono-extension
description: Write an extension of a program with unisono, something that stands around every call such as a journal, rights or a transaction, with an option of its own for contracts. Use before writing an interceptor or a new option.
license: Apache-2.0
---

# An extension

[The journal](../../example/journal/rust/src/lib.rs) and [its option](../../example/journal/proto/library/journal/v1/journal.proto) are a whole one, with the [buf.gen.yaml](../../example/journal/rust/buf.gen.yaml) that has the code of the option written and the [Cargo.toml](../../example/journal/rust/Cargo.toml). What each function is for: [the trait](../../library/rust/src/extension.rs). In which order extensions stand: [ARCHITECTURE.md](../../ARCHITECTURE.md#an-extension).

1. Ask whether it is one: a contract can say it in a word, and it is done in the same way for every method. What one component needs is its logic.
2. Write the option: a field of `google.protobuf.MethodOptions` or `FieldOptions` with a number from 50000 to 99999 that no other option has, those of [unisono](../../proto/unisono) among them.
3. Write a test with a contract that uses it wrongly, and see that the program starts all the same.
4. Write the code: name the option in `options`, or no program with it starts, and refuse in `check` what cannot be right.
5. Put it into the list of the program where it has to stand, and test from outside that it does.

## What is easily done wrong

- **Believing a header.** Who calls is said by `Caller::of`, further inside than the sign-in.
- **What has to happen always, after `next`.** When the caller hangs up, the rest of `intercept_unary` does not run. It belongs into `ended` of what `follow` gives, which hears of every end, once.
- **Seeing only what went well.** A call that is refused before it is read comes to `refused` and not to `intercept_unary`, and one that breaks off before its work comes to neither: `follow` sees them all.
- **An argument that goes through all components,** because a call to a neighbour somewhere below has to bring something along. The code says it for a piece of work, `unisono::knowing(…, work)`, and `send` finds it in what is known of the call.
- **Writing down what a call says.** The names of methods and fields are enough, and nobody's secret gets into the log.
- **An error that a program acts on, as a text alone.** It has a name: a type with the trait [`Problem`](../../library/rust/src/problem.rs).
- **An order that nobody knows of.** When it has to stand inside of another extension, its description says so.
