// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The routes over HTTP.

use axum::{
    Router,
    http::Method,
    middleware::from_fn_with_state,
    routing::{MethodFilter, on_service},
};

use super::{Defaults, Host, Logic, OPERATIONS, Operation, call::enter, defaults::service};

/// An operation that is not for HTTP has no route here, and none among those of
/// openapi-to-rust, so nothing opens it by mistake.
pub(super) fn routes<T: Logic, H: Host>(logic: &Defaults<T>, host: &H) -> Router {
    let open = OPERATIONS.iter().filter(|operation| operation.over_http);
    routes_to(open, &service(logic), host)
}

/// Each route knows its operation and hands the request to the routes of openapi-to-rust.
pub(super) fn routes_to<H: Host>(
    operations: impl Iterator<Item = &'static Operation>,
    service: &Router,
    host: &H,
) -> Router {
    let mut routes = Router::new();
    for operation in operations {
        let method = Method::from_bytes(operation.method.as_bytes()).ok();
        let Some(method) = method.and_then(|method| MethodFilter::try_from(method).ok()) else {
            continue;
        };
        let before = from_fn_with_state((operation, host.clone()), enter::<H>);
        let route = on_service(method, service.clone()).route_layer(before);
        routes = routes.route(operation.route, route);
    }
    routes
}
