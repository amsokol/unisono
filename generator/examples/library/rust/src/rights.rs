//! Who comes in.

use std::{collections::HashMap, sync::Arc};

use axum::{
    extract::{Request, State},
    http::header::AUTHORIZATION,
    middleware::Next,
    response::Response,
};

use crate::desk::unknown;

/// Someone who showed a token that the library knows.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Caller {
    /// The name.
    pub name: String,
    /// Whether they work in the library.
    pub is_staff: bool,
}

/// The callers by their tokens. A real program would ask the service that gives them out.
pub type Callers = Arc<HashMap<String, Caller>>;

/// Finds out who calls and puts them into the request, for the desk and for the logic.
/// A token that nobody has is refused; a call without one goes on as that of a stranger.
pub(crate) async fn who_calls(
    State(callers): State<Callers>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Some(shown) = request.headers().get(AUTHORIZATION) {
        let token = shown
            .to_str()
            .ok()
            .and_then(|shown| shown.strip_prefix("Bearer "));
        let Some(caller) = token.and_then(|token| callers.get(token)).cloned() else {
            return unknown();
        };
        request.extensions_mut().insert(caller);
    }
    next.run(request).await
}
