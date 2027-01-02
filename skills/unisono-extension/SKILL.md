---
name: unisono-extension
description: Write an extension of a program with unisono in Rust or in Go, something that stands around every call such as a journal, a limit or a transaction, with an option of its own for contracts, or that decides which tools of MCP an agent gets to see. Use before writing an interceptor or a new option.
license: Apache-2.0
---

# An extension

The journal is a whole one. [Its option](../../example/journal/proto/library/journal/v1/journal.proto) is the same for both languages, and so are the steps:

| | In Rust | In Go |
| --- | --- | --- |
| The code to copy | [the journal](../../example/journal/rust/src/lib.rs), its [Cargo.toml](../../example/journal/rust/Cargo.toml) | [the journal](../../example/journal/go/journal/journal.go), [its tests](../../example/journal/go/journal/journal_test.go) |
| How the code of the option is written | [buf.gen.yaml](../../example/journal/rust/buf.gen.yaml) | [buf.gen.yaml](../../example/journal/go/buf.gen.yaml) |
| What each step is for | [the trait `Extension`](../../library/rust/src/extension.rs) | [the interface `Extension`](../../library/go/unisono/extension.go) |
| What the names look like | `intercept_head` | `InterceptHead`, with `unisono.BaseExtension` in the type for the steps that it does not need |
| Who calls | `Caller::of`: `id`, `client`, `claims` | `auth.CallerOf(ctx)`: `ID`, `Client`, `Claims` |
| What a function for `authz` is asked, step 1 | `Authz::by`: `caller`, `permissions`, `on`, `within`, `to_see` | `authz.By`: `Caller`, `Permissions`, `On`, `Within`, `IsToSee` |
| What a field of the input holds that the option names | `method.input_field(name)`, a text or a whole number | `method.Input()`, the description of the message |

In which order extensions stand: [ARCHITECTURE.md](../../ARCHITECTURE.md#an-extension).

1. Ask whether it is one: a contract can say it in a word, and it is done in the same way for every method. What one component needs is its logic. And look whether the framework has it: sign-in, rights, the log and the chain of calls come with it. Where only the answer to "may they do this?" is your own, give `authz` a function. It gives back the names of those permissions that the caller has.
2. Write the option: a field of `google.protobuf.MethodOptions` or `FieldOptions` with a number from 50000 to 99999 that no other option has, those of [unisono](../../proto/unisono) among them.
3. Write a test with a contract that uses it wrongly, and see that the program starts all the same.
4. Write the code: name the option in `options`, or no program with it starts, and refuse in `check` what cannot be right.
5. When it refuses some callers, let it say too what an agent gets to see: `visible_in_mcp`, in Go `VisibleInMCP`, is given the methods that are tools and events and gives back those that are for whoever asks. By itself everybody sees all of them. Each extension gets what the one before has left.
6. Put it into the list of the program where it has to stand, and test from outside that it does.

## What is easily done wrong

- **Believing a header.** Who calls the sign-in says, to whoever stands further inside than it.
- **A tool that is hidden and not refused.** Whoever knows its name can call it, so `intercept_head` refuses the call as if nobody had hidden it. And who may call a method also has to see it, or their agent never finds it.
- **Seeing only what went well.** A call that is refused before it is read comes to `refused` and not to `intercept_unary`. One that breaks off before its work comes to neither in Rust, and in Go to `Refused`. `follow` sees them all. What a [subscriber](../../ARCHITECTURE.md#a-component-subscribes-to-another-one) does is no call and comes to none of them, only to `follow_delivery`, in Go `FollowDelivery`.
- **Taking the beginning of a stream for all of it.** Of a method that streams `next` comes back when it has begun, with an empty message, and what you answer in its place means nothing. The whole stream is seen by `follow`. In Go the method goes on with the `ctx` that you gave to `next`: a transaction in it is closed by then, and a query of the method in its loop fails.
- **Writing down what a call says.** The names of methods and fields are enough, and nobody's secret gets into the log.
- **An error that a program acts on, as a text alone.** It has a name: in Rust a type with the trait [`Problem`](../../library/rust/src/problem.rs), in Go `contract.WithProblem(err, "", "TOO_MANY_CALLS")`.
- **An argument that goes through all components,** because a call to a neighbour somewhere below has to bring something along. What the extension knows of the call, `send` finds: in Rust `unisono::knowing(…, work)` says it for a piece of work, in Go it is a value in the `ctx`.
- **A function for `authz` that looks at more than the question.** It is asked once for a call, and its answer holds for the components behind it too. On what else it depends, such as for which library the call is, another function says: `Authz::by_within`, in Go the first argument of `authz.By`.
- **A value that only a neighbour in the same program gets.** The extension hands it to itself in `follow_out`, by `nearby`, in Go `HandOver`, to spare it a question. In another program it has to find out the same by itself, or a component does something else as soon as it moves.
- **An order that nobody knows of.** When it has to stand inside of another extension, its description says so.

In Rust alone:

- **What has to happen always, after `next`.** When the caller hangs up, the rest of `intercept_unary` does not run. It belongs into `ended` of what `follow` gives, which hears of every end, once.
- **What is found out around the work, put into the extensions of the call alone.** From `intercept_unary` it reaches the logic so, and no neighbour. For both it goes by `unisono::knowing(…, next.run(request))` too.

In Go alone:

- **A step that waits without its `ctx`.** Nothing breaks it off: whoever calls waits for `Follow` and `InterceptHead`, whatever the time, and what stands around the work keeps the place of the call.
- **What has to be written after `next`, with the `ctx` of the call.** It may have ended by then: `context.WithoutCancel(ctx)`.
- **Changing the answer of `next`.** It may be the one that the logic has kept. Give another one in its place.
- **`end.Err` in a variable of type `error`.** That is never nil then. Look at it itself, or at `end.Code()`.
