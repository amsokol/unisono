---
name: unisono-component
description: Write or change the logic behind a contract of unisono in Rust or in Go, call another component, listen to its events, or test a component alone. Use before touching a type that carries out a generated service, calls a generated client or listens to one.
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

## Listening to another component

Something is to happen here because something has happened there: a letter goes out when a book is back. When the contract of the neighbour has a method with `(unisono.event.v1.tells)`, the program listens, and the component says three things: how far it has heard, what it does with what is new, and where it begins. **Copy the code for your language,** [listening-go.md](listening-go.md) or [listening-rust.md](listening-rust.md): with a database the rules below are in it already.

- **The mark and the work are one transaction,** and the mark goes first: "from this one to that one". When it does not stand where it should, another copy of the program was faster: do nothing and say `false`. So each event is worked on once, also with many copies, and also when one of them is killed in the middle.
- **A mark for each listener: for the event and for the choice.** Two that share one lose events, and nobody tells: the first moves the mark, and the second takes it for the work of another copy. A listener that is to choose otherwise gets a new mark, and begins anew.
- **What was before the first mark nobody tells.** Whoever begins gets a mark first, and then looks how things stand now, in the same function. Some of what it finds there comes as an event too, so work that is done twice does no harm.
- **What leaves the database is not in the transaction,** such as a mail or a call that changes something elsewhere. Write into the transaction that it is to be done, with the number of the event, and let something else do it from there. It may happen twice, so the other side gets the number too, where it can take one.
- **An event that fails stops the listener there,** and it tries again until it works: later ones wait, and the log says it each time. Nobody leaves one out but your own function, by returning without an error. Do that only for what will never work, and write it into the log.
- **Another transaction in the way is no failure.** The database says `40001` or `40P01`, and the same transaction is done again at once. Whoever hands this error on, or says `false`, makes the listener wait. `READ COMMITTED` is enough for all of it, and more than that brings only more of these errors.
- **The program listens in its own name,** and needs the permission that `to_call` names there. Somebody has to give it. Until then the log says `permission_denied`, and it goes on asking.
- **An event that tells each caller only of what is theirs tells a program nothing,** and no error says so: `order.decided` of the example is for the people who have ordered. Read above the method who hears what.
- **A source has one journal,** which all copies of its program share. The next question may go to another copy. A journal in memory is for a source with one copy, and for an example.
- **The test** makes two copies with one database and many events, and counts: each of them once. Then it stops one in the middle. What only the three functions do needs no neighbour: a test calls them by themselves.
