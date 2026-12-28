// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! What is known of an operation of the contract.

use super::Marks;

/// An operation of the contract.
#[derive(Debug)]
pub struct Operation {
    /// Its `operationId`.
    pub id: &'static str,
    /// The method of HTTP.
    pub method: &'static str,
    /// The address, with the names of its parameters in braces.
    pub path: &'static str,
    /// Whether it can be called over HTTP.
    pub over_http: bool,
    /// The name of its tool, when it can be called over MCP.
    pub tool: Option<&'static str>,
    /// Who may call: one of the lists has to be met, and every requirement in it. Nobody
    /// checks it but the host.
    pub security: &'static [&'static [Requirement]],
    /// Its marks.
    pub marks: Marks,
    /// The address as axum takes it.
    pub(super) route: &'static str,
    /// The headers of the answer that are a part of the result of the tool. The second says
    /// whether a value is JSON or a text.
    pub(super) headers: &'static [(&'static str, bool)],
    /// Whether the body of the answer stands under `body` in that result.
    pub(super) answer_apart: bool,
}

/// A way in that a caller has to show.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Requirement {
    /// Its name in `securitySchemes`.
    pub scheme: &'static str,
    /// The scopes or roles that are asked for.
    pub scopes: &'static [&'static str],
}

/// A part of the contract with marks that is no operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Marked {
    /// Its place in the document, a JSON pointer.
    pub place: &'static str,
    /// Its marks.
    pub marks: Marks,
}
