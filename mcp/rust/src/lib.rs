//! MCP as one more protocol of Connect RPC, beside Connect itself, gRPC and gRPC-Web. A tool is a
//! method, and a call of the tool is a call of the method: the same interceptors, the same limits,
//! the same errors. The contract says which methods are tools, for agents, and which tell events that an
//! agent can subscribe to. A program calls all.
//!
//! [`Server`] answers agents, [`McpTransport`] carries the calls of a client that connect-rust has
//! generated. What the tools are called and how they are described stands in the file that
//! `protoc-gen-unisono` writes of a contract.

#[cfg(test)]
mod agent;
mod client;
mod events;
mod input;
mod panic;
mod server;
mod streams;
mod tasks;
mod visible;

pub use client::McpTransport;
pub use server::{LARGEST_MESSAGE, Server, ToolError};
#[doc(hidden)]
pub use streams::Streams;
pub use visible::Visible;

/// The key in `_meta` under which the description of a tool names its method, and so does the call of
/// a program: `/library.books.v1.BooksService/GetBook`. By it a method is known also when it is no
/// tool, or another one has the same name.
pub const METHOD: &str = "io.github.amsokol.unisono/method";

/// The key in `_meta` under which the description of a tool says how its work goes on after the answer.
const GOES_ON: &str = "io.github.amsokol.unisono/goes_on";

/// The key in `_meta` under which the description of an event says how many its method gives at most.
const LIMIT: &str = "io.github.amsokol.unisono/limit";

/// The key in `_meta` of an answer under which the whole error of Connect stands, for clients that
/// are programs. An agent reads the text.
const ERROR: &str = "io.github.amsokol.unisono/error";

/// The headers of W3C Trace Context. MCP has them in `_meta` too, by the same names:
/// <https://modelcontextprotocol.io/seps/414-request-meta>. The first names the place of a call, and
/// the second belongs to it.
const TRACE: [&str; 2] = ["traceparent", "tracestate"];
