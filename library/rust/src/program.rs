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
    ConnectError, ConnectRpcService, DeadlinePolicy, ErrorCode, Interceptor, Protocol, RequestHead,
    Router, async_trait,
};
use connectrpc_mcp::{LARGEST_MESSAGE, Server, ToolError};
use http::{HeaderMap, HeaderValue, Method as Verb, StatusCode, Uri, header::CONTENT_TYPE};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use tokio::time::{timeout, timeout_at};
use tower::ServiceExt as _;
use tracing::Instrument as _;

use crate::{
    Contract, Extension, Method, Neighbour, Open, connections,
    contract::{Methods, read},
    follow::{Along, End, Followed, Followers, refusal},
    limits::AnswerCheck,
    log::Trace,
    panic::Panics,
    places::Places,
    problem::Problems,
    serve::{AT_MOST, USUALLY},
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
    /// The address of a neighbour is one that the program cannot call.
    #[error("A neighbour is reached at http://…, and this is {0}")]
    Address(Uri),
    /// MCP cannot be answered at this address.
    #[error(
        "MCP needs an address of its own below that of the program, such as /mcp, and this is \
         {0:?}"
    )]
    McpAddress(String),
    /// The methods cannot be tools of MCP.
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
    pub(crate) connections: usize,
}

/// A component that is ready to answer.
#[derive(Clone)]
pub struct Component {
    pub(crate) service: Followed,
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
        for method in methods.values() {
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
            connections: connections::USUALLY,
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

    /// Answers at most so many calls at once instead of 100. Others wait for up to 10 seconds, and
    /// are then told to try again later. A call over MCP may take 100 MB of memory.
    #[must_use]
    pub fn with_calls_at_once(self, most: NonZeroU32) -> Self {
        let places = self.places.with(most);
        Self { places, ..self }
    }

    /// Lets at most so many connections stay at once instead of 500, each time that [`Self::serve`] is
    /// called. When there are as many and another one comes, that one has to go which was answered the
    /// longest time ago; without any answer it counts from when it came. Up to a tenth more may be there
    /// while others go, which takes a second at most. Whoever is taking an answer goes only when there
    /// is no other, and has a second for the rest. While calls are at work on all, the new one waits.
    ///
    /// Each connection is an open file for the system. When it lets the program have fewer of them, often
    /// 1024 on Linux, a larger number here is of no use alone. What an application has made something else
    /// of, such as a WebSocket, is its own and not counted.
    #[must_use]
    pub fn with_connections_at_once(mut self, most: NonZeroU32) -> Self {
        self.connections = most.get() as usize;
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
        let deadlines = DeadlinePolicy::new()
            .with_default_timeout(USUALLY)
            .with_max(AT_MOST);
        let extensions = self.extensions.iter();
        let mut around: Vec<Arc<dyn Interceptor>> = extensions
            .map(|extension| Arc::clone(extension) as Arc<dyn Interceptor>)
            .collect();
        around.push(Arc::new(Panics));
        around.push(Arc::new(AnswerCheck));
        let work = Work {
            services: Arc::new(services),
            around: around.into(),
            extensions: Arc::clone(&self.extensions),
        };
        let service = ConnectRpcService::new(work)
            .with_deadline_policy(deadlines)
            .with_interceptor(Entry(Arc::clone(&self.extensions)));
        Ok(Component {
            service: Followed {
                service,
                methods: Arc::clone(&self.methods),
                extensions: Arc::clone(&self.extensions),
            },
        })
    }

    /// The way to a component of this program: through memory.
    #[must_use]
    pub fn nearby(&self, component: &Component) -> Neighbour {
        Neighbour::nearby(self, component)
    }

    /// The way to a component in the program at this address: over Connect.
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
    /// # Errors
    ///
    /// When two methods would be one tool of MCP, or MCP and a method have the same address.
    pub fn open(&self, components: &[Component]) -> Result<axum::Router, StartError> {
        let (name, version) = self.itself;
        let mut routes = axum::Router::new();
        let mut agents = Server::new(name, version);
        let mut open = Vec::new();
        for Component { service } in components {
            let methods = &service.service.dispatcher().services;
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
    let until = until(request.headers());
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
    let message = whole(body, until).await?;
    // It has to have one before it is read as JSON, which takes a hundred times the memory.
    let place = match program.places.take(until).await {
        Ok(place) => place,
        Err(error) => {
            refused(program.extensions.iter(), head, &error).await;
            return Err(error);
        }
    };
    parts.extensions.insert(place);
    // The method learns how much of the time is left.
    let left = until.saturating_duration_since(Instant::now()).as_millis();
    if let Ok(left) = HeaderValue::from_str(&left.to_string()) {
        parts.headers.insert(TIME, left);
    }
    let answer = next.run(Request::from_parts(parts, message.into()));
    let answer = timeout(AT_MOST, answer).await;
    answer.map_err(|_| ConnectError::deadline_exceeded("The call took too long."))
}

/// The header by which whoever calls over Connect says how many milliseconds they wait.
pub(crate) const TIME: &str = "connect-timeout-ms";

/// Until when they wait. MCP has no word for it, so it takes that of Connect.
fn until(headers: &HeaderMap) -> Instant {
    let said = headers.get(TIME).and_then(|time| time.to_str().ok());
    let said = said.filter(|time| time.len() <= 10);
    let said = said.and_then(|time| time.parse().ok());
    Instant::now() + said.map_or(USUALLY, Duration::from_millis).min(AT_MOST)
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
async fn whole(body: Body, until: Instant) -> Result<Bytes, ConnectError> {
    let message = Limited::new(body, LARGEST_MESSAGE).collect();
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
