//! The library that lends books: one program that answers over HTTP and over MCP.
//!
//! `api` is written by `openapi-mcp-rust` from the contract. By hand are written the
//! logic, in `library`, who comes in, in `rights`, and what every call passes, in `desk`.

use std::sync::Arc;

use axum::{Router, middleware::from_fn_with_state};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
};

pub mod api;
mod desk;
mod library;
mod rights;

pub use desk::{Desk, Entry};
pub use library::{Card, Library, Loan};
pub use rights::{Caller, Callers};

/// The addresses of the contract, and the tools of MCP at `/mcp`.
pub fn app(service: &api::Service<Library, Desk>, callers: Callers) -> Router {
    let tools = service.tools();
    let mcp = StreamableHttpService::new(
        move || Ok(tools.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true),
    );
    service
        .routes()
        .route_service("/mcp", mcp)
        .layer(from_fn_with_state(callers, rights::who_calls))
}
