// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The routes for neighbours, which are programs of one's own.

use axum::Router;

use super::{Host, Logic, OPERATIONS, Service, defaults::service_to_neighbours, routes::routes_to};

impl<T: Logic, H: Host> Service<T, H> {
    /// Every operation at its address, also one that is not open over HTTP. The host stands
    /// around these calls as around all others. Never serve them where a stranger comes.
    pub fn routes_to_neighbours(&self) -> Router {
        let service = service_to_neighbours(&self.logic);
        routes_to(OPERATIONS.iter(), &service, &self.host)
    }
}
