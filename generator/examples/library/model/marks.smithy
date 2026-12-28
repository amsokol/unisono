$version: "2.0"

namespace example.library

// Marks of this contract, which Smithy itself does not know. They reach the document as
// x-allowed-to, x-only and x-error-code.

/// Who may call an operation.
@trait(selector: "operation")
enum allowedTo {
    ANYONE = "anyone"
    READER = "reader"
    STAFF = "staff"
}

/// Where alone an operation can be called. Without this mark it is a route of HTTP and
/// a tool of MCP.
@trait(selector: "operation")
enum only {
    /// A tool of MCP, and no route of HTTP.
    MCP = "mcp"

    /// Neither of the two: only the program itself calls it.
    INSIDE = "inside"
}

/// By what a program knows an error: the only value of its member `code`.
@trait(selector: "structure[trait|error]")
string errorCode
