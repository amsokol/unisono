//! MCP as one more protocol of Connect RPC, beside Connect itself, gRPC and gRPC-Web. A tool is a
//! method, and a call of the tool is a call of the method: the same interceptors, the same limits,
//! the same errors. The contract says which methods are tools, for agents. A program calls all.
//!
//! [`Server`] answers agents, [`McpTransport`] carries the calls of a client that connect-rust has
//! generated. What the tools are called and how they are described stands in the file that
//! `protoc-gen-unisono` writes of a contract.

mod client;
mod input;
mod server;

pub use client::McpTransport;
pub use server::{LARGEST_MESSAGE, Server, ToolError};

/// The key in `_meta` under which the description of a tool names its method, and so does the call of
/// a program: `/library.books.v1.BooksService/GetBook`. By it a method is known also when it is no
/// tool, or another one has the same name.
pub const METHOD: &str = "io.github.amsokol.unisono/method";

/// The key in `_meta` of an answer under which the whole error of Connect stands, for clients that
/// are programs. An agent reads the text.
const ERROR: &str = "io.github.amsokol.unisono/error";
