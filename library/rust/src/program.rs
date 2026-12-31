//! A program: the contracts that it knows, the extensions that carry them out, its components, and
//! what of them is open.

use std::{
    num::NonZeroU32,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    extract::{Request, State},
    middleware::{self, Next as NextLayer},
    response::{IntoResponse as _, Response},
    routing::any_service,
};
use connectrpc::{
    ConnectError, ConnectRpcService, DeadlinePolicy, ErrorCode, Interceptor, Limits, Protocol,
    RequestHead, Router, async_trait,
};
use connectrpc_mcp::{Server, ToolError};
use http::{HeaderMap, HeaderValue, Method as Verb, StatusCode, Uri, header::CONTENT_TYPE};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use tokio::time::{timeout, timeout_at};
use tower::ServiceExt as _;
use tracing::Instrument as _;

use crate::{
    Contract, Extension, Method, Neighbour, Open,
    bounds::{self, Bounds},
    contract::{Methods, read},
    follow::{Along, End, Followed, Followers, refusal},
    limits::AnswerCheck,
    log::Trace,
    panic::Panics,
    places::Places,
    problem::Problems,
    visible::Asks,
    work::Work,
};

/// The address of MCP, when the program does not say another one.
const MCP: &str = "/mcp";

/// Why a program does not start.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartError {
    /// The generated constant is not what the generator writes.
    #[error("A contract cannot be read: {0}")]
    Contract(String),
    /// The contract would promise what the program does not keep.
    #[error("{place} has the option {option}, and no extension of the program carries it out")]
    NobodyCarriesOut {
        /// The path of the method, or the name of what else has the option.
        place: String,
        /// The full name of the option.
        option: String,
    },
    /// An extension wants more of the contract.
    #[error("{method}: {why}")]
    Method {
        /// The path of the method.
        method: String,
        /// What is wrong with it.
        why: String,
    },
    /// The program was not given the contract of the component.
    #[error("The program does not know the contract of {0}")]
    UnknownMethod(String),
    /// The times for a call contradict each other.
    #[error(
        "with_time_for_a_call takes first the time for a call whose caller names none, and then the \
         longest for any. Here they are {usually:?} and {at_most:?}, and the first has to be more \
         than zero and no more than the second"
    )]
    TimeForACall {
        /// The time for a call whose caller names none.
        usually: Duration,
        /// The longest for any.
        at_most: Duration,
    },
    /// The address of a neighbour is one that the program cannot call.
    #[error("A neighbour is reached at http://…, and this is {0}")]
    Address(Uri),
    /// MCP cannot be answered at this address.
    #[error(
        "MCP needs an address of its own below that of the program, such as /mcp, and this is \
         {0:?}"
    )]
    McpAddress(String),
    /// The methods cannot be tools or events of MCP.
    #[error(transparent)]
    Tool(#[from] ToolError),
}

/// What all components of a program have in common.
#[derive(Clone)]
pub struct Program {
    itself: (&'static str, &'static str),
    contracts: Arc<[Contract]>,
    pub(crate) methods: Arc<Methods>,
    pub(crate) extensions: Arc<[Arc<dyn Extension>]>,
    mcp: Arc<str>,
    pub(crate) places: Places,
    pub(crate) bounds: Bounds,
}

/// A component that is ready to answer.
#[derive(Clone)]
pub struct Component {
    services: Arc<Router>,
    /// What stands around each of its methods.
    around: Arc<[Arc<dyn Interceptor>]>,
    methods: Arc<Methods>,
    extensions: Arc<[Arc<dyn Extension>]>,
}

impl Program {
    /// A program with its name and version, the contracts of all its components and of all their
    /// neighbours, and the extensions. The first of them stands outside: it sees a call first and
    /// its answer last.
    ///
    /// # Errors
    ///
    /// When nobody carries an option of a contract out, or an extension wants more of a contract.
    pub fn new(
        name: &'static str,
        version: &'static str,
        contracts: &[Contract],
        mut extensions: Vec<Arc<dyn Extension>>,
    ) -> Result<Self, StartError> {
        extensions.push(Arc::new(Problems));
        let carried_out: Vec<&str> = extensions
            .iter()
            .flat_map(|one| one.options())
            .copied()
            .collect();
        let methods = read(contracts, &carried_out)?;
        // In an order, so that a program which cannot start says the same each time.
        let mut all: Vec<_> = methods.values().collect();
        all.sort_unstable_by(|one, other| one.path.cmp(&other.path));
        for method in all {
            for extension in &extensions {
                extension.check(method).map_err(|why| StartError::Method {
                    method: method.path.clone(),
                    why,
                })?;
            }
        }
        Ok(Self {
            itself: (name, version),
            contracts: contracts.into(),
            methods: Arc::new(methods),
            extensions: extensions.into(),
            mcp: MCP.into(),
            places: Places::default(),
            bounds: Bounds::default(),
        })
    }

    /// Answers MCP at this address instead of `/mcp`, such as `/mcp/library` when a gateway has
    /// several programs behind it. The extension for sign-in has to be told the same.
    ///
    /// # Errors
    ///
    /// When it is no path such as `/mcp/library`: letters, digits and `-`, `.`, `_`, `~` between
    /// single slashes, none at the end, and no `.` or `..` alone.
    pub fn with_mcp_at(mut self, address: &str) -> Result<Self, StartError> {
        if !is_path(address) {
            return Err(StartError::McpAddress(address.to_owned()));
        }
        self.mcp = address.into();
        Ok(self)
    }

    /// Answers at most so many calls at once instead of 100. Others wait, as long as
    /// [`Self::with_time_to_wait`] has it, and are then told to try again later. A call over MCP may
    /// take a hundred times the memory of its [largest message](Self::with_largest_message_over_mcp),
    /// so 100 MB.
    #[must_use]
    pub fn with_calls_at_once(self, most: NonZeroU32) -> Self {
        let places = self.places.with(most);
        Self { places, ..self }
    }

    /// Gives a call so much time when its caller does not say how long they wait, instead of 30
    /// seconds, and no call more than `at_most`, instead of 60, whatever they say. It begins when the
    /// call begins to arrive, and the wait for a place is a part of it.
    ///
    /// The work of a change has a time of its own from its place on, because it is carried to its end
    /// also when nobody waits any more: what its caller gives it, but no less than the first of the two.
    ///
    /// A call to a neighbour from a task that no call has begun, such as a job of the night, has
    /// `at_most` too, unless its client says another time by `with_default_timeout`. A longer one
    /// helps only when the neighbour allows it: its program has such a longest time too.
    ///
    /// # Errors
    ///
    /// When the first is zero, or longer than the second.
    pub fn with_time_for_a_call(
        mut self,
        usually: Duration,
        at_most: Duration,
    ) -> Result<Self, StartError> {
        if usually.is_zero() || usually > at_most {
            return Err(StartError::TimeForACall { usually, at_most });
        }
        self.bounds.usually = bounds::time(usually);
        self.bounds.at_most = bounds::time(at_most);
        Ok(self)
    }

    /// Lets a call wait for its place for so long instead of 10 seconds, when the program answers as
    /// many as it may. After it the caller is told to try again later, and with zero at once.
    #[must_use]
    pub fn with_time_to_wait(self, most: Duration) -> Self {
        let places = self.places.waiting(bounds::time(most));
        Self { places, ..self }
    }

    /// Gives the calls that have begun so much time to finish when the program stops, instead of 20
    /// seconds. Then they are broken off. Whoever sends only a part of a call, does not take the answer
    /// or has gone from HTTP/2 without a word holds up the end for up to so long, when no proxy keeps
    /// them off. What runs the program, such as Kubernetes or systemd, waits for its end for some time
    /// too and then kills it: tell it a longer one than this.
    #[must_use]
    pub fn with_time_to_finish(mut self, most: Duration) -> Self {
        self.bounds.to_finish = bounds::time(most);
        self
    }

    /// Lets a connection without a call stay for so long instead of 100 seconds, and gives the head of a
    /// call as much to arrive. It may take up to twice that until the connection is let go. While the
    /// program works on a call of it, it stays. A call that comes just then, and an answer that the
    /// caller has not taken yet, have the longest time for a call to arrive, and are cut off after it.
    /// With zero none rests at all, not even until its first call comes.
    ///
    /// Whoever keeps connections for their next call has to give them up before this, or loses a call
    /// with one now and then, `unavailable`. [`Self::at`] keeps them for 90 seconds, and so do many
    /// other clients: less than that is for a program which none of them calls. A gateway has a time of
    /// its own.
    #[must_use]
    pub fn with_time_to_rest(mut self, most: Duration) -> Self {
        // connect-rust panics at zero.
        self.bounds.to_rest = bounds::time(most).max(Duration::from_millis(1));
        self
    }

    /// Takes messages of up to so many bytes instead of 4 MiB: calls, over whatever protocol they come,
    /// and answers of neighbours. A larger one is refused, `resource_exhausted`, and zero lets nothing
    /// through but a call without an input. What a method answers is not held to it here, but by whoever
    /// has called.
    ///
    /// A call that arrives, or waits for its place, takes memory for its message, and there may be one
    /// or more of them on each connection. One of many small parts takes more when it is read: eight
    /// times as much, or 32 MiB when that is more. Beyond it the message is refused too.
    #[must_use]
    pub fn with_largest_message(mut self, bytes: usize) -> Self {
        self.bounds.message = bytes;
        self
    }

    /// Takes messages of MCP of up to so many bytes instead of 1 MiB. It is read into JSON values, and
    /// those may take a hundred times as much memory, for each of the calls that are answered at once.
    /// What is in it for the method is held to [`Self::with_largest_message`] too.
    #[must_use]
    pub fn with_largest_message_over_mcp(mut self, bytes: usize) -> Self {
        self.bounds.message_over_mcp = bytes;
        self
    }

    /// A component: its services, registered as connect-rust has it.
    ///
    /// # Errors
    ///
    /// When the program was not given the contract of a service.
    pub fn component(&self, services: Router) -> Result<Component, StartError> {
        for path in services.methods() {
            if !self.methods.contains_key(&format!("/{path}")) {
                return Err(StartError::UnknownMethod(path.to_owned()));
            }
        }
        let extensions = self.extensions.iter();
        let mut around: Vec<Arc<dyn Interceptor>> = extensions
            .map(|extension| Arc::clone(extension) as Arc<dyn Interceptor>)
            .collect();
        around.push(Arc::new(Panics));
        around.push(Arc::new(AnswerCheck));
        Ok(Component {
            services: Arc::new(services),
            around: around.into(),
            methods: Arc::clone(&self.methods),
            extensions: Arc::clone(&self.extensions),
        })
    }

    /// What answers the calls of a component, with the times and sizes of the program.
    pub(crate) fn answers(&self, component: &Component) -> Followed {
        // What gRPC puts before a message.
        const BEFORE: usize = 5;
        let Bounds {
            usually,
            at_most,
            message,
            ..
        } = self.bounds;
        let extensions = &component.extensions;
        let work = Work {
            services: Arc::clone(&component.services),
            around: Arc::clone(&component.around),
            extensions: Arc::clone(extensions),
            usually,
        };
        let times = DeadlinePolicy::new().with_default_timeout(usually);
        let sizes = Limits::default()
            .with_max_request_body_size(message.saturating_add(BEFORE))
            .with_max_message_size(message)
            .with_element_memory_limit(self.bounds.parts());
        let service = ConnectRpcService::new(work)
            .with_deadline_policy(times.with_max(at_most))
            .with_limits(sizes)
            .with_interceptor(Entry(Arc::clone(extensions)));
        Followed {
            service,
            methods: Arc::clone(&component.methods),
            extensions: Arc::clone(extensions),
        }
    }

    /// The way to a component of this program: through memory. It keeps the times and sizes that the
    /// program has now, so set them before.
    #[must_use]
    pub fn nearby(&self, component: &Component) -> Neighbour {
        Neighbour::nearby(self, component)
    }

    /// The way to a component in the program at this address: over Connect. It keeps the times and
    /// sizes that the program has now, so set them before.
    ///
    /// # Errors
    ///
    /// When it is no address that begins with `http://`.
    pub fn at(&self, address: Uri) -> Result<Neighbour, StartError> {
        Neighbour::at(self, address)
    }

    /// Opens components to everybody who reaches the program: over Connect, gRPC and gRPC-Web at
    /// `/<package>.<Service>/<Method>`, and over MCP at `/mcp`, or where [`Self::with_mcp_at`] has
    /// it. A component that is not named here is only there for its neighbours in the program.
    ///
    /// The routes keep the times for a call and the sizes that the program has now, so set them before.
    ///
    /// # Errors
    ///
    /// When two methods would be one tool or one event of MCP, or MCP and a method have the same address.
    pub fn open(&self, components: &[Component]) -> Result<axum::Router, StartError> {
        let (name, version) = self.itself;
        let mut routes = axum::Router::new();
        let agents = Server::new(name, version);
        let mut agents = agents.with_largest_message(self.bounds.message_over_mcp);
        let mut open = Vec::new();
        for component in components {
            let (methods, service) = (&component.services, self.answers(component));
            // First the tools: a method that is given twice is one tool twice.
            for contract in self.contracts.iter() {
                agents = agents.with_service(contract.tools, methods.methods(), service.clone())?;
            }
            for path in methods.methods() {
                let path = format!("/{path}");
                if *path == *self.mcp {
                    return Err(StartError::McpAddress(self.mcp.to_string()));
                }
                open.extend(self.methods.get(&path).cloned());
                routes = routes.route_service(&path, service.clone());
            }
        }
        let method = middleware::from_fn_with_state(self.places.clone(), method);
        let gate = middleware::from_fn_with_state((self.clone(), Open(open.into())), gate);
        // What is not there is refused in the way of the protocol that asks for it.
        let nothing = ConnectRpcService::new(Router::new()).map_request(without_body);
        Ok(routes
            .layer(method)
            .route(&self.mcp, any_service(agents.into_router()).layer(gate))
            .fallback_service(nothing))
    }
}

/// Whether it is an address below that of a program: `/mcp`, `/mcp/library`.
pub(crate) fn is_path(address: &str) -> bool {
    let is_plain =
        |one: u8| one.is_ascii_alphanumeric() || matches!(one, b'-' | b'.' | b'_' | b'~');
    let is_name = |name: &str| !matches!(name, "" | "." | "..") && name.bytes().all(is_plain);
    let names = address.strip_prefix('/');
    names.is_some_and(|names| names.split('/').all(is_name))
}

/// connect-rust reads all that a request brings before it refuses it, and asks no extension first.
fn without_body(request: Request) -> Request {
    Request::from_parts(request.into_parts().0, Body::empty())
}

/// Stands before the methods, and keeps from them what they would not answer.
async fn method(State(places): State<Places>, mut request: Request, next: NextLayer) -> Response {
    let form = Protocol::detect(request.headers());
    if request.method() != Verb::POST || form.is_none_or(|form| form.is_text_mode) {
        request = without_body(request);
    }
    request.extensions_mut().insert(places);
    next.run(request).await
}

/// Lets the extensions follow and see who comes over MCP, before anything is read or told.
async fn gate(
    State((program, open)): State<(Program, Open)>,
    request: Request,
    next: NextLayer,
) -> Response {
    let until = until(request.headers(), &program.bounds);
    let (mut parts, body) = request.into_parts();
    // What they find out here is of no method. When a tool is called, they see its method.
    let mut known = parts.extensions.clone();
    known.insert(open);
    known.insert(parts.method.clone());
    let headers = parts.headers.clone();
    let mut head = RequestHead::new(&program.mcp, &headers, &mut known);
    let follow = |extension: &dyn Extension| extension.follow(&mut head);
    let (followers, span) = Followers::begin(&program.extensions, follow);
    let followers = followers.until(Some(until));
    // The call of a tool is a step inside of this one.
    if let Some(trace) = head.extensions().get::<Trace>() {
        parts.extensions.insert(trace.clone());
    }
    let request = Request::from_parts(parts, body);
    let answer = pass(&program, &mut head, request, next, until);
    match answer.instrument(span).await {
        Ok(answer) => {
            // So MCP says that it sends nothing by itself, and every agent asks for that.
            let is_well = answer.status() == StatusCode::METHOD_NOT_ALLOWED;
            let how = if is_well {
                Ok(())
            } else {
                refusal(answer.status(), &[])
            };
            followers.ended(End::from(&how));
            answer
        }
        Err(error) => {
            // Nobody is there to read this one.
            if error.code != ErrorCode::Canceled {
                followers.ended(End::Failed(&error));
            }
            told(error)
        }
    }
}

async fn pass(
    program: &Program,
    head: &mut RequestHead<'_>,
    request: Request,
    next: NextLayer,
    until: Instant,
) -> Result<Response, ConnectError> {
    enter(&program.extensions, head).await?;
    let (mut parts, body) = request.into_parts();
    if parts.method != Verb::POST || !is_json(&parts.headers) {
        return Ok(next.run(Request::from_parts(parts, Body::empty())).await);
    }
    let message = whole(body, until, program.bounds.message_over_mcp).await?;
    // It has to have one before it is read as JSON, which takes a hundred times the memory.
    let place = match program.places.take(until).await {
        Ok(place) => place,
        Err(error) => {
            refused(program.extensions.iter(), head, &error).await;
            return Err(error);
        }
    };
    parts.extensions.insert(place);
    let asks = Asks::new(program, head.extensions().clone(), until);
    parts.extensions.insert(asks.visible());
    // The method learns how much of the time is left.
    let left = until.saturating_duration_since(Instant::now());
    say_time(&mut parts.headers, left);
    let answer = next.run(Request::from_parts(parts, message.into()));
    let answer = timeout(program.bounds.at_most, answer).await;
    let answer = answer.map_err(|_| took_too_long())?;
    asks.failed().map_or(Ok(answer), Err)
}

pub(crate) fn took_too_long() -> ConnectError {
    ConnectError::deadline_exceeded("The call took too long.")
}

/// The header by which whoever calls over Connect says how many milliseconds they wait.
const TIME: &str = "connect-timeout-ms";

/// Until when they wait. MCP has no word for it, so it takes that of Connect.
fn until(headers: &HeaderMap, bounds: &Bounds) -> Instant {
    let time = said_time(headers).unwrap_or(bounds.usually);
    Instant::now() + time.min(bounds.at_most)
}

/// What the header says. Connect knows no number of more than ten digits.
pub(crate) fn said_time(headers: &HeaderMap) -> Option<Duration> {
    let said = headers.get(TIME)?.to_str().ok()?;
    let said = Some(said).filter(|time| time.len() <= 10)?;
    said.parse().ok().map(Duration::from_millis)
}

/// Writes it into the header.
pub(crate) fn say_time(headers: &mut HeaderMap, time: Duration) {
    let time = time.as_millis().min(9_999_999_999);
    if let Ok(time) = HeaderValue::from_str(&time.to_string()) {
        headers.insert(TIME, time);
    }
}

/// Whether MCP would read it. The rest it refuses by the head alone.
fn is_json(headers: &HeaderMap) -> bool {
    let form = headers
        .get(CONTENT_TYPE)
        .and_then(|form| form.to_str().ok());
    let form = form.and_then(|form| form.split(';').next());
    form.is_some_and(|form| form.trim().eq_ignore_ascii_case("application/json"))
}

/// The whole message of MCP.
async fn whole(body: Body, until: Instant, most: usize) -> Result<Bytes, ConnectError> {
    let message = Limited::new(body, most).collect();
    let message = timeout_at(until.into(), message).await;
    let message = message
        .map_err(|_| ConnectError::deadline_exceeded("The call took too long to arrive."))?;
    let message = message.map_err(|error| {
        if error.is::<LengthLimitError>() {
            ConnectError::resource_exhausted("The message is too large for MCP.")
                .with_http_status(StatusCode::PAYLOAD_TOO_LARGE)
        } else {
            ConnectError::canceled("The call broke off.")
        }
    })?;
    Ok(message.to_bytes())
}

/// By itself the error leaves its headers out, and they say where to sign in.
fn told(error: ConnectError) -> Response {
    (error.response_headers().clone(), error).into_response()
}

/// Shows the head of a call to the extensions, the first of them first. When one refuses it, those
/// that have let it pass hear of it.
async fn enter(
    extensions: &[Arc<dyn Extension>],
    head: &mut RequestHead<'_>,
) -> Result<(), ConnectError> {
    for (inside, extension) in extensions.iter().enumerate() {
        if let Err(error) = extension.intercept_head(head).await {
            refused(extensions.iter().take(inside), head, &error).await;
            return Err(error);
        }
    }
    Ok(())
}

/// Tells these extensions, the last of them first, that the call goes no further.
pub(crate) async fn refused(
    passed: impl DoubleEndedIterator<Item = &Arc<dyn Extension>>,
    head: &RequestHead<'_>,
    error: &ConnectError,
) {
    for outside in passed.rev() {
        outside.refused(head, error).await;
    }
}

/// Stands before a call is read, and lets each extension see the head.
struct Entry(Arc<[Arc<dyn Extension>]>);

#[async_trait]
impl Interceptor for Entry {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        if head.extensions().get::<Arc<Method>>().is_none() {
            return Err(ConnectError::unimplemented("There is no such method."));
        }
        let entered = enter(&self.0, head).await;
        if let (Err(error), Some(along)) = (&entered, head.extensions().get::<Along>()) {
            along.take().ended(End::Failed(error));
        }
        entered
    }
}

#[cfg(test)]
mod tests {
    use connectrpc::Router;

    use super::Program;

    /// No contract of the example takes a list, so this cannot be seen from outside.
    #[test]
    fn the_parts_of_a_larger_message_may_take_more_memory() {
        const MIB: usize = 1024 * 1024;
        for (message, parts) in [
            (None, 32 * MIB),
            (Some(1000), 32 * MIB),
            (Some(10 * MIB), 80 * MIB),
            (Some(usize::MAX), usize::MAX),
        ] {
            let program = Program::new("test", "0.0.0", &[], Vec::new()).unwrap();
            let program = match message {
                Some(message) => program.with_largest_message(message),
                None => program,
            };
            let component = program.component(Router::new()).unwrap();
            let limits = *program.answers(&component).service.limits();
            assert_eq!(limits.element_memory_limit(), parts, "{message:?}");
        }
    }
}
