//! What happens around every call: may the caller do this, and what goes into the journal.

use std::{
    future::ready,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    Json,
    http::{Extensions, HeaderValue, StatusCode, header::WWW_AUTHENTICATE},
    response::{IntoResponse as _, Response},
};

use crate::{
    api::{
        Host, Operation, Proceed, Refusal,
        service::{
            ForbiddenResponseContent, ForbiddenResponseContentCode, InternalErrorResponseContent,
            InternalErrorResponseContentCode, InvalidRequestResponseContent,
            InvalidRequestResponseContentCode, Problem, UnauthorizedResponseContent,
            UnauthorizedResponseContentCode,
        },
    },
    rights::Caller,
};

/// A line of the journal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The operation.
    pub operation: &'static str,
    /// The name of the caller, when it is known.
    pub caller: Option<String>,
    /// How the call ended.
    pub status: StatusCode,
}

/// The desk of the library, which every call passes. A copy of it is the same desk.
#[derive(Clone, Debug, Default)]
pub struct Desk {
    journal: Arc<Mutex<Vec<Entry>>>,
}

impl Desk {
    /// Every call so far, those that were refused too.
    #[must_use]
    pub fn journal(&self) -> Vec<Entry> {
        let journal = self.journal.lock();
        journal.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Host for Desk {
    fn shows(
        &self,
        operation: &'static Operation,
        request: &Extensions,
    ) -> impl Future<Output = bool> + Send {
        ready(allowed(operation, request).is_ok())
    }

    async fn call(
        &self,
        operation: &'static Operation,
        request: Extensions,
        proceed: Proceed<'_>,
    ) -> Response {
        let caller = request.get::<Caller>().map(|caller| caller.name.clone());
        // A program with a database would begin a transaction here, put it into the request
        // for the logic, and end it by the status of the answer.
        let answer = match allowed(operation, &request) {
            Ok(()) => proceed.run(request).await,
            Err(refused) => *refused,
        };
        let entry = Entry {
            operation: operation.id,
            caller,
            status: answer.status(),
        };
        let mut journal = self.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.push(entry);
        answer
    }

    fn refuse(&self, _: &'static Operation, refusal: Refusal) -> Response {
        if !refusal.status.is_client_error() {
            let body = InternalErrorResponseContent {
                code: InternalErrorResponseContentCode::default(),
                message: "Something is broken in the library.".to_owned(),
            };
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(body)).into_response();
        }
        let problems = refusal.errors.into_iter().map(|error| Problem {
            message: error.message,
            place: error.location,
            rule: error.code,
        });
        let body = InvalidRequestResponseContent {
            code: InvalidRequestResponseContentCode::default(),
            message: format!("The library cannot read this: {}.", refusal.code),
            problems: problems.collect(),
        };
        (StatusCode::BAD_REQUEST, Json(body)).into_response()
    }
}

/// Lets a call through by the mark `x-allowed-to` of its operation, or gives the answer.
fn allowed(operation: &Operation, request: &Extensions) -> Result<(), Box<Response>> {
    match (operation.marks.allowed_to, request.get::<Caller>()) {
        (Some("anyone"), _) | (Some("reader"), Some(_)) => Ok(()),
        (Some("staff"), Some(caller)) if caller.is_staff => Ok(()),
        (Some("reader" | "staff"), None) => Err(Box::new(unknown())),
        _ => {
            let body = ForbiddenResponseContent {
                code: ForbiddenResponseContentCode::default(),
                message: "This is not for you.".to_owned(),
            };
            Err(Box::new(
                (StatusCode::FORBIDDEN, Json(body)).into_response(),
            ))
        }
    }
}

/// The answer to someone who has to show who they are.
pub(crate) fn unknown() -> Response {
    let body = UnauthorizedResponseContent {
        code: UnauthorizedResponseContentCode::default(),
        message: "Show who you are.".to_owned(),
    };
    let how = [(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"))];
    (StatusCode::UNAUTHORIZED, how, Json(body)).into_response()
}
