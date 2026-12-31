---
name: unisono-component
description: Write or change the logic behind a contract of unisono in Rust or in Go, call another component, or test a component alone. Use before touching a type that carries out a generated service or calls a generated client.
license: Apache-2.0
---

# A component

**Read the file of your language too,** [rust.md](rust.md) or [go.md](go.md): which component to copy, what a name in the contract is called in the code, and what is easily done wrong in that language alone. Where the rules of the application say otherwise, such as how its program is put together or how its tests stand in for a neighbour, they hold.

1. Read the contract of the component and those of its neighbours. They say all that is needed. The code in `generated` is many times as long and says nothing more; when it is not there yet, `mise run gen` writes it, as the skill for contracts says.
2. Write a test for each rule of the contract and see it fail. In place of a neighbour stands a stand-in, also when the neighbour is there.
3. Write the logic until the tests pass.
4. Put the component into the program, and among those that it opens only when somebody outside may call it.

## What is easily done wrong

- **Checking the input again.** Its limits are checked before the logic. Only what needs data is checked here.
- **Passing on an error that a neighbour names.** The caller hears "internal" and learns nothing. Say for each of them what it means in this contract. Any other is passed on as it is: the caller hears that something is away for now, takes too long or has broken, and the log says the rest.
- **An error of another method.** It compiles, and the callers of a method that does not declare it hear "internal". So what several methods share does not name the error: each method gives it the name that stands in its own contract.
- **An answer that breaks the contract,** such as one without a title that is `required`. The caller hears "internal", and the log says which field it was.
- **A test without the extensions of a neighbour.** The program in it carries out the options of every contract in its list, also of those that a stand-in answers. The error names the option that nobody carries out.
- **A tool that is not for everybody, sorted out in the logic.** Who may call a method, and whose agent gets to see it in the list of tools, the contract says, by `(unisono.authz.v1.to_call)` and `to_see` or by an option that the application has for it, and an extension asks whether they may. The logic decides only what depends on the data, such as whose loan it is.
- **Checking first and changing later.** Calls come at the same moment, and two of them see the same last piece. Check and change in one step: under one lock, or in one statement or with the row locked in a database. When a neighbour has to change something in between, take the place first and give it back when the neighbour refuses. One that is only asked is asked before. The test makes many such calls at once, many times, because this mistake shows only now and then.
- **Half of a change.** The program may be killed at any moment: what has to happen as a whole is one transaction.
- **Work that takes longer than its call.** That has 30 seconds, when its caller does not say how long they wait, and never more than 60. What has begun when the program stops has 20. [The program can set other numbers](../../ARCHITECTURE.md#a-program), but what takes minutes is begun by one method and told of by another, as the skill for contracts says.
- **Calling a neighbour while the program is put together.** It may not be there yet.
- **The logic of a neighbour.** Only a program takes its crate or its package, and no component, also not for a test: `unisono borders` finds it by itself and refuses it. A test of several components lies beside the program, so that what puts them together is a function that the test can call.
