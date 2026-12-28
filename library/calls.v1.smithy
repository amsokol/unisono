$version: "2.0"

// What the framework itself gives to a contract: from where an operation can be called, and
// what an error looks like.
namespace unisono.calls.v1

use aws.protocols#restJson1

/// What every component has: `service Books with [Component] { … }`.
@mixin
@restJson1
service Component {
    errors: [
        InvalidInput
        InternalError
        NeighbourUnavailable
    ]
}

/// From where alone the operation can be called. Without this mark it is open to neighbours,
/// which are the other components, and to the outside: as a tool of MCP and at its address
/// over HTTP, as far as the application opens them.
@trait(selector: "operation")
enum only {
    /// Neighbours. Nobody outside finds it.
    NEIGHBOURS = "neighbours"

    /// Neighbours, and agents over MCP.
    MCP = "mcp"

    /// Neighbours, and programs over HTTP.
    HTTP = "http"
}

/// What every error holds.
@mixin
structure Problem {
    /// The name of the error, on which a program can rely.
    @required
    code: String

    /// What went wrong and what the caller can do next.
    @required
    detail: String
}

/// The name of an error, the only value of its member `code`. The texts of an error may
/// change, its name may not.
@trait(selector: "structure [trait|error]")
@pattern("^[A-Z][A-Z0-9_]+$")
string errorCode

/// The call breaks a limit of the contract or cannot be read, so nothing was done.
@error("client")
@httpError(400)
@errorCode("INVALID_INPUT")
structure InvalidInput with [Problem] {}

/// Something broke inside. Look whether anything was done before you try again.
@error("server")
@httpError(500)
@errorCode("INTERNAL_ERROR")
structure InternalError with [Problem] {}

/// Another component, without which this cannot be done, gives no answer. Try again later.
@error("server")
@httpError(503)
@retryable
@errorCode("NEIGHBOUR_UNAVAILABLE")
structure NeighbourUnavailable with [Problem] {}
