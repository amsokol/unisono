//! What takes the place of a neighbour in a test, also of one that is not written yet.

use std::future::ready;

use buffa::Message;
use connectrpc::{
    ConnectError, IdempotencyLevel, JsonDeserialize, JsonSerialize, RequestContext, Response,
    Router, handler_fn,
};

use crate::Rpc;

/// Services in which this one method answers, with what the function says, and no other. The way to
/// them is that to any component, and the program holds them to the contract as it holds the
/// neighbour: who may call, the limits of the input and of the answer, the names of the errors.
/// What the contract does not say, such as the code of an error, the test has to get right.
///
/// A test sees it only through whoever calls. A method that is not here answers `unimplemented`, and
/// an assertion that fails in the function is a panic of the neighbour, so an `internal`: the test
/// goes on. Look at the answer of the component, and not into the function.
///
/// A neighbour of which a test needs two methods is `stand_in(…).merge(stand_in(…))`. One that is
/// slow or waits for something implements the interface of its service, as the neighbour does.
pub fn stand_in<Method>(
    answers: impl Fn(Method::Input) -> Result<Method::Answer, ConnectError> + Send + Sync + 'static,
) -> Router
where
    Method: Rpc,
    Method::Input: Message + JsonDeserialize + Send + 'static,
    Method::Answer: Message + JsonSerialize + Send + 'static,
{
    let path = Method::SPEC.procedure.trim_start_matches('/');
    let (service, method) = path.split_once('/').unwrap_or((path, ""));
    let answers =
        handler_fn(move |_: RequestContext, input| ready(answers(input).and_then(Response::ok)));
    let services = Router::new();
    let services = if Method::SPEC.idempotency_level == IdempotencyLevel::NoSideEffects {
        services.route_idempotent(service, method, answers)
    } else {
        services.route(service, method, answers)
    };
    services.with_spec(Method::SPEC)
}
