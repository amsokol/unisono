# How a call travels

These rules hold for every language, so a component in one can call a component in another. What each operation takes and gives says its contract.

## The request

A call is a request of HTTP with JSON, as `restJson1` of Smithy has it: the contract says the method, the address, and what stands in the path, the query, the headers and the body.

**Inside of a program it is the same request,** handed in memory to the routes of the neighbour. So the limits are checked and the extensions are asked there too, and the answer does not depend on the way.

**Over MCP** each operation is a tool with the same arguments, side by side. Components never call each other over MCP.

| Header             | What it holds                                                                                                                                         |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| `x-correlation-id` | The number by which the call is found in every log: up to 128 letters, digits and `.` `_` `:` `-`. Without a good one the first program makes it. Every answer has it, and every call to a neighbour takes it along. |
| `traceparent`      | The place in a trace, as W3C has it. It goes on to the neighbour as it came.                                                                            |
| `authorization`    | The token of whoever calls. The extension for sign-in passes it on, and the neighbour checks it again.                                                  |

Other headers of the caller are not passed on. An extension can add some.

## The addresses

A program has up to two of them:

- **For everybody:** the operations over HTTP, and MCP at `/mcp`. What of it is open says the application.
- **For neighbours in other programs:** every operation, also those marked `@only`. No stranger may reach it. It is needed only when components are apart; in one program there is none.

Which neighbour lives where is said when the program starts. The program does not start when it needs one that is nowhere. It does not ask whether the one in another program answers already.

## The errors

Every error is JSON with two texts: `code`, a name on which a program can rely, and `detail`, for people and agents. Those of a component stand in its contract. These come from the framework and its extension:

| Status | `code`                  | When                                                                               |
| ------ | ----------------------- | ---------------------------------------------------------------------------------- |
| 400    | `INVALID_INPUT`         | The call breaks a limit of the contract. `detail` names every place that is wrong.  |
| 401    | `SIGN_IN_NEEDED`        | There is no token, or not a good one. `www-authenticate` says where to sign in.     |
| 404    | `NO_SUCH_ADDRESS`       | Nothing answers there. So it is outside for an operation that is for neighbours.    |
| 405    | `METHOD_NOT_ALLOWED`    | The address has other methods.                                                     |
| 408    | `REQUEST_TIMEOUT`       | The body did not arrive in time.                                                   |
| 413    | `PAYLOAD_TOO_LARGE`     | The body is too long.                                                              |
| 500    | `INTERNAL_ERROR`        | Something broke. What it was stands only in the log.                               |
| 503    | `NEIGHBOUR_UNAVAILABLE` | A component that is needed gives no answer.                                        |
| 503    | `SIGN_IN_UNAVAILABLE`   | The issuer cannot be asked, so nobody can say whether a token is good.              |

**What the caller of a neighbour sees** is one of three: the answer, an error of the contract that the logic can act on, or "unavailable" for all the rest. When the logic does nothing about the last one, its own caller gets `NEIGHBOUR_UNAVAILABLE`. After "unavailable" the neighbour may have done its work all the same. The framework never repeats a call.

## Times and sizes

| What                                                    | How much                   |
| ------------------------------------------------------- | -------------------------- |
| The body of a call                                      | 1 MiB, within 15 seconds    |
| The answer of a neighbour                               | 8 MiB, within 30 seconds    |
| Reaching a neighbour in another program                 | 3 seconds                  |
| A caller that sends nothing or takes nothing            | 15 seconds                 |
| Connections at once, and calls at once over one of HTTP/2 | 1000, 100                |
| A program that was told to stop finishes what has begun | 20 seconds                 |

They cannot be set yet. Between programs it is HTTP/1.1 without TLS, inside of a network that one trusts.
