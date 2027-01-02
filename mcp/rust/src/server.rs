//! The side that answers.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    future::pending,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    body::Body,
    extract::Request,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use buffa::{Message as _, MessageName as _};
use connectrpc::{ConnectError, ErrorCode};
use connectrpc_types::google::rpc::ErrorInfo;
use http::{
    Extensions, HeaderMap, HeaderName, HeaderValue, StatusCode,
    header::{ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
    request::Parts,
};
use http_body_util::BodyExt as _;
use jiff::Timestamp;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, CancelTaskParams, ContentBlock,
        CreateTaskResult, CustomRequest, CustomResult, DiscoverResult, ErrorCode as McpErrorCode,
        GetTaskParams, GetTaskResult, Implementation, InitializeRequestParams, InitializeResult,
        JsonObject, ListToolsResult, MetaObject, PaginatedRequestParams, ProtocolVersion,
        ServerCapabilities, ServerConfig, Tool, UpdateTaskParams,
    },
    service::RequestContext,
    transport::{
        common::http_header::{BASE64_HEADER_PREFIX, BASE64_HEADER_SUFFIX, HEADER_MCP_NAME},
        streamable_http_server::{
            StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
        },
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use tower::{Service, ServiceExt as _, util::BoxCloneSyncService};

use crate::{
    ERROR, GOES_ON, METHOD, TRACE,
    events::{self, BY_POLL, BY_STREAM, Event, News, Poll},
    input::unknown_field,
    panic::whole,
    streams::{self, Stream, Streams},
    tasks::{GoesOn, Id},
    visible::Visible,
};

/// The most bytes that a message may bring, when the server does not say it. It is read into JSON
/// values, and those take about a hundred times the memory of a text such as `[0,0,…]`. What is larger
/// goes over Connect.
pub const LARGEST_MESSAGE: usize = 1024 * 1024;

/// Why the tools cannot be offered.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ToolError {
    /// The description is not what `protoc-gen-unisono` writes.
    #[error("The description of the tools cannot be read: {0}")]
    Description(String),
    /// An agent could not tell them apart.
    #[error("Two methods would be one tool of MCP: {0}")]
    SameName(String),
    /// An agent could not tell which of them it has subscribed to.
    #[error("Two methods would be one event of MCP: {0}")]
    SameEvent(String),
}

/// A server of MCP. Its tools are methods of Connect.
#[derive(Clone)]
pub struct Server {
    itself: Implementation,
    /// What an agent is told before it looks at any tool: of each service that has some.
    about: Vec<Told>,
    /// In the order in which they were given.
    tools: Vec<Tool>,
    /// The path of the method that each tool is.
    paths: HashMap<String, String>,
    /// How the work of a tool goes on after its answer, by the name of the tool.
    goes_on: HashMap<String, GoesOn>,
    /// In the order in which they were given.
    events: Vec<Event>,
    /// Without them an agent can only ask for the events.
    streams: Option<Arc<dyn Streams>>,
    /// Every method by its path, also one that is no tool.
    methods: HashMap<String, Methods>,
    largest_message: usize,
}

/// A service with something for agents.
#[derive(Clone)]
struct Told {
    instructions: String,
    /// The paths of its methods that are tools or events, each once.
    methods: Vec<String>,
}

/// What answers the calls of Connect.
pub type Methods = BoxCloneSyncService<Request, Response, Infallible>;

impl Server {
    /// A server without tools, with the name and the version that it gives of itself.
    #[must_use]
    pub fn new(name: &str, version: &str) -> Self {
        Self {
            itself: Implementation::new(name, version),
            about: Vec::new(),
            tools: Vec::new(),
            paths: HashMap::new(),
            goes_on: HashMap::new(),
            events: Vec::new(),
            streams: None,
            methods: HashMap::new(),
            largest_message: LARGEST_MESSAGE,
        }
    }

    /// Takes messages of up to so many bytes instead of [`LARGEST_MESSAGE`]. In the memory one may take
    /// a hundred times as many.
    #[must_use]
    pub const fn with_largest_message(mut self, bytes: usize) -> Self {
        self.largest_message = bytes;
        self
    }

    /// Lets agents hear events over a stream too, `events/stream`.
    #[doc(hidden)]
    #[must_use]
    pub fn with_event_streams(mut self, streams: Arc<dyn Streams>) -> Self {
        self.streams = Some(streams);
        self
    }

    /// Adds methods, by the names that `Router::methods` gives, and the service that answers them: a
    /// `ConnectRpcService`, alone or with layers of tower around it. Those are tools that the
    /// description names, which may speak of more. The others an agent does not hear of, and a
    /// program with the transport of this crate calls them too. What the contract says of a service
    /// that has tools or events is a part of the instructions of the server. Whoever stands before the
    /// server can leave some of it out for whoever asks, with [`Visible`].
    ///
    /// The description may say that the work of a tool goes on after the answer, and which other method
    /// tells how it stands. A client that knows the tasks of MCP gets one then, and each time that it
    /// asks for it, that method is called in the name of whoever asks. Nothing of it is kept here.
    ///
    /// It may name methods that tell events of MCP, too. A client that has subscribed to one asks what is
    /// new every few seconds, and each time the method is called in the name of whoever asks. Of this
    /// nothing is kept here either.
    ///
    /// When whoever calls hangs up, the call to the service is dropped, as it is over Connect. That is
    /// what MCP wants since its version 2026-07-28. In those before it a broken connection says
    /// nothing, and the call goes on.
    ///
    /// # Errors
    ///
    /// When the description cannot be read, when it names a method that tells how a work stands and is
    /// not among those that were given, or when a tool or an event of this name is there already.
    pub fn with_service<Name, Answers>(
        mut self,
        description: &str,
        methods: impl IntoIterator<Item = Name>,
        service: Answers,
    ) -> Result<Self, ToolError>
    where
        Name: AsRef<str>,
        Answers: Service<Request, Error = Infallible> + Clone + Send + Sync + 'static,
        Answers::Future: Send + 'static,
        Answers::Response: IntoResponse,
    {
        #[derive(Deserialize)]
        struct Description {
            #[serde(default)]
            services: Vec<About>,
            tools: Vec<Tool>,
            #[serde(default)]
            events: Vec<Value>,
        }
        #[derive(Deserialize)]
        struct About {
            name: String,
            instructions: String,
        }
        let read: Description = serde_json::from_str(description)
            .map_err(|error| ToolError::Description(error.to_string()))?;
        let service = service.map_response(IntoResponse::into_response);
        let service = BoxCloneSyncService::new(service);
        let methods = methods.into_iter();
        let added: HashMap<_, _> = methods
            .map(|path| (format!("/{}", path.as_ref()), service.clone()))
            .collect();
        for tool in read.tools {
            let path = method_of(&tool).ok_or_else(|| {
                ToolError::Description(format!("{} does not name its method", tool.name))
            })?;
            if !added.contains_key(path) {
                continue;
            }
            let path = path.to_owned();
            if let Some(goes_on) = goes_on(&tool)? {
                if !added.contains_key(&goes_on.method) {
                    return Err(ToolError::Description(format!(
                        "{} goes on in {}, and there is no such method",
                        tool.name, goes_on.method
                    )));
                }
                self.goes_on.insert(tool.name.to_string(), goes_on);
            }
            if self.paths.insert(tool.name.to_string(), path).is_some() {
                return Err(ToolError::SameName(tool.name.into_owned()));
            }
            self.tools.push(tool);
        }
        for described in read.events {
            let event = Event::read(described).map_err(ToolError::Description)?;
            if !added.contains_key(&event.method) {
                continue;
            }
            if self.event(&event.name).is_some() {
                return Err(ToolError::SameEvent(event.name));
            }
            self.events.push(event);
        }
        for About { name, instructions } in read.services {
            let service = format!("/{name}/");
            let events = self.events.iter().map(|event| &*event.method);
            let told = self.tools.iter().filter_map(method_of).chain(events);
            let mut methods: Vec<String> = Vec::new();
            for path in told {
                let is_its_own = added.contains_key(path) && path.starts_with(&service);
                if is_its_own && !methods.iter().any(|method| method == path) {
                    methods.push(path.to_owned());
                }
            }
            if !methods.is_empty() {
                self.about.push(Told {
                    instructions,
                    methods,
                });
            }
        }
        self.methods.extend(added);
        Ok(self)
    }

    /// In which ways an agent hears of an event.
    fn ways(&self) -> &'static [&'static str] {
        match self.streams {
            Some(_) => &[BY_POLL, BY_STREAM],
            None => &[BY_POLL],
        }
    }

    fn event(&self, name: &str) -> Option<&Event> {
        self.events.iter().find(|event| event.name == name)
    }

    /// The server as routes. It answers at the root of them: `nest_service("/mcp", …)`.
    pub fn into_router(self) -> axum::Router {
        let largest = self.largest_message;
        let server = Arc::new(self);
        let config = StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            // A stream says by itself that it is alive, and where it has got to.
            .with_sse_keep_alive(None)
            .with_max_request_body_bytes(largest)
            // Which names the server is reached by, only the proxies before it know. What the
            // check of them is for, a page in a browser that calls a server on the same machine,
            // the check of the origin keeps out: a browser names one, and none is allowed.
            .disable_allowed_hosts()
            .enforce_origin_validation();
        let service = StreamableHttpService::new(
            move || Ok(Handler(Arc::clone(&server))),
            Arc::new(NeverSessionManager::default()),
            config,
        );
        axum::Router::new()
            .fallback_service(service)
            .layer(middleware::from_fn(refuse_strangers))
    }
}

/// The path of the method that the tool is.
fn method_of(tool: &Tool) -> Option<&str> {
    tool.meta.as_ref()?.get(METHOD)?.as_str()
}

/// What the description says of the work of a tool that goes on after the answer.
fn goes_on(tool: &Tool) -> Result<Option<GoesOn>, ToolError> {
    let said = tool.meta.as_ref().and_then(|meta| meta.get(GOES_ON));
    let read = said.cloned().map(serde_json::from_value).transpose();
    read.map_err(|error| {
        let what = "what it says of its work cannot be read";
        ToolError::Description(format!("{}: {what}: {error}", tool.name))
    })
}

/// What is told as an answer of HTTP and not of MCP: that whoever calls has to sign in, or an agent does not
/// begin to, and that nobody can say what they get to see.
#[derive(Clone, Default)]
struct Refused(Arc<Mutex<Option<ConnectError>>>);

impl Refused {
    /// Lets the message of whoever has asked be answered with this error.
    fn with(asked: Option<&Parts>, error: &ConnectError) {
        if let Some(refused) = asked.and_then(|asked| asked.extensions.get::<Self>()) {
            *refused.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(error.clone());
        }
    }
}

async fn refuse_strangers(mut request: Request, next: Next) -> Response {
    let refused = Refused::default();
    request.extensions_mut().insert(refused.clone());
    let answer = next.run(request).await;
    let error = refused
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    error.map_or(answer, |error| {
        // By itself the error leaves its headers out, and they say where to sign in.
        (error.response_headers().clone(), error).into_response()
    })
}

#[derive(Clone)]
struct Handler(Arc<Server>);

impl ServerHandler for Handler {
    /// Without what the services say of themselves: that depends on who asks.
    fn get_info(&self) -> ServerConfig {
        let mut can = ServerCapabilities::builder().enable_tools();
        if !self.0.goes_on.is_empty() {
            can = can.enable_tasks();
        }
        ServerConfig::new(can.build()).with_server_info(self.0.itself.clone())
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        // As rmcp does it.
        context.peer.set_peer_info(request.clone());
        let mut config = self.negotiate_initialize(&request)?;
        config.instructions = self.instructions(&context).await?;
        Ok(config)
    }

    /// Whoever asks this speaks a version that has events. An older one is greeted by `initialize`, and
    /// is told of none.
    async fn discover(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<DiscoverResult, ErrorData> {
        let mut config = self.get_info();
        config.instructions = self.instructions(&context).await?;
        if !self.0.events.is_empty() {
            let extensions = config.capabilities.extensions.get_or_insert_default();
            extensions.insert(events::EXTENSION.to_owned(), JsonObject::new());
        }
        let versions = self.supported_protocol_versions().into_owned();
        Ok(DiscoverResult::from_server_info(versions, config))
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let method = |tool: &Tool| method_of(tool).map(str::to_owned).into_iter().collect();
        let tools = shown(&self.0.tools, method, &context).await?;
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let named = context.meta.get(METHOD).map(Value::as_str);
        let path = named.unwrap_or_else(|| self.0.paths.get(&*call.name).map(String::as_str));
        let found = path.and_then(|path| self.0.methods.get_key_value(path));
        let Some((path, service)) = found else {
            return Err(ErrorData::invalid_params("There is no such tool.", None));
        };
        let input = call.arguments.unwrap_or_default();
        // Only an agent calls by the name of the tool.
        let tool = self.0.tools.iter().find(|tool| tool.name == call.name);
        let tool = tool.filter(|_| named.is_none());
        let wrong = tool.and_then(|tool| unknown_field(&tool.input_schema, &input));
        match ask_exactly(service, path, input, wrong, &context).await {
            Ok(answer) => {
                let can = context.client_capabilities();
                let follows = can.is_some_and(|can| can.supports_tasks());
                let goes_on = tool.filter(|_| follows);
                let goes_on = goes_on.and_then(|tool| self.0.goes_on.get(&*tool.name));
                let task = goes_on.and_then(|goes_on| goes_on.begun(&call.name, &answer));
                Ok(match task {
                    Some(task) => CallToolResponse::Task(CreateTaskResult::new(task)),
                    None => CallToolResult::structured(answer).into(),
                })
            }
            Err(error) => Ok(told(&error).into()),
        }
    }

    async fn get_task(
        &self,
        asked: GetTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetTaskResult, ErrorData> {
        let unknown = |why: String| ErrorData::invalid_params(why, None);
        let id = Id::read(&asked.task_id);
        let found = id.and_then(|id| {
            let goes_on = self.0.goes_on.get(&id.tool)?;
            let method = self.0.methods.get_key_value(&goes_on.method)?;
            Some((id, goes_on, method))
        });
        let (id, goes_on, (path, service)) =
            found.ok_or_else(|| unknown("There is no such task.".to_owned()))?;
        let input = Value::Object(goes_on.question(&id)).to_string();
        // How the work ends, a state says. An error means that the method could not tell.
        let answer = ask(service, path, input, &context).await;
        let answer = answer.map_err(|error| match error.code {
            // For whoever asks there is no such work.
            ErrorCode::NotFound | ErrorCode::PermissionDenied | ErrorCode::InvalidArgument => {
                unknown(text(&error))
            }
            // The client asks again, and perhaps it is told then.
            _ => ErrorData::internal_error(text(&error), None),
        })?;
        let stands = goes_on.stands(&id, answer);
        stands.map_err(|why| ErrorData::internal_error(why, None))
    }

    /// Nothing asks whoever waits for anything, so there is nothing that an answer could change.
    async fn update_task(
        &self,
        asked: UpdateTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        let asked = GetTaskParams::new(asked.task_id);
        self.get_task(asked, context).await.map(drop)
    }

    /// MCP leaves it to the server whether the work ends then. No contract says how it could, so it
    /// goes on, and whoever asks on hears so.
    async fn cancel_task(
        &self,
        asked: CancelTaskParams,
        context: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        let asked = GetTaskParams::new(asked.task_id);
        self.get_task(asked, context).await.map(drop)
    }

    /// rmcp knows no events.
    async fn on_custom_request(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<CustomResult, ErrorData> {
        match self.hears(request, context).await? {
            Heard::Answer(answer) => Ok(CustomResult::new(answer)),
            // It may last for days, and what the agent has sent is gone by now.
            Heard::Stream(begun) => {
                let (stream, first) = *begun;
                Ok(stream.go_on(first).await)
            }
        }
    }
}

/// What becomes of a question for events.
enum Heard {
    Answer(Value),
    /// A stream that has begun, and what is the first to come into it.
    Stream(Box<(Stream, News)>),
}

impl Handler {
    /// Answers a message about events, or begins a stream.
    async fn hears(
        &self,
        request: CustomRequest,
        context: RequestContext<RoleServer>,
    ) -> Result<Heard, ErrorData> {
        let CustomRequest { method, params, .. } = request;
        let delivery = match &*method {
            _ if self.0.events.is_empty() || is_older(&context) => None,
            "events/list" => {
                let method = |event: &Event| vec![event.method.clone()];
                let events = shown(&self.0.events, method, &context).await?;
                let ways = self.0.ways();
                let events: Vec<_> = events.into_iter().map(|event| event.told(ways)).collect();
                let all = json!({ "resultType": "complete", "events": events });
                return Ok(Heard::Answer(all));
            }
            "events/poll" => Some(BY_POLL),
            "events/stream" => Some(BY_STREAM),
            "events/subscribe" | "events/unsubscribe" => Some("webhook"),
            _ => None,
        };
        let Some(delivery) = delivery else {
            return Err(ErrorData::new(McpErrorCode::METHOD_NOT_FOUND, method, None));
        };
        let params = params.unwrap_or_default();
        let name = params.get("name").and_then(Value::as_str);
        let name = name.ok_or_else(|| ErrorData::invalid_params("No event is named.", None))?;
        // Those in between go by the header, so it has to say what is asked.
        let asked = context.extensions.get::<Parts>();
        if asked.and_then(|asked| named(&asked.headers)).as_deref() != Some(name) {
            let why = "There has to be one header Mcp-Name, with the name of the event.";
            return Err(ErrorData::header_mismatch(why, None));
        }
        let event = self.0.event(name).ok_or_else(events::unknown)?;
        if !self.0.ways().contains(&delivery) {
            return Err(events::unsupported(delivery));
        }
        let poll = Poll::deserialize(&params);
        let poll = poll.map_err(|error| ErrorData::invalid_params(error.to_string(), None))?;
        let service = self.0.methods.get(&event.method);
        let service = service.ok_or_else(events::unknown)?;
        let oldest = poll.oldest();
        let streams = self.0.streams.as_ref().filter(|_| delivery == BY_STREAM);
        let Some(streams) = streams else {
            let told = first(service, event, &poll, oldest, &context).await?;
            return Ok(Heard::Answer(told.answer()));
        };
        let quiet = streams::quiet(&params)?;
        // Whoever may not hear of it is told so before there is a stream.
        let told = first(service, event, &poll, oldest, &context).await?;
        let stream = Stream::begin(streams, (service, event), (poll, oldest), quiet, context)?;
        Ok(Heard::Stream(Box::new((stream, told))))
    }

    /// What the services say of themselves of which whoever asks gets to see something.
    async fn instructions(
        &self,
        context: &RequestContext<RoleServer>,
    ) -> Result<Option<String>, ErrorData> {
        let about = shown(&self.0.about, |told| told.methods.clone(), context).await?;
        let about: Vec<_> = about.into_iter().map(|told| told.instructions).collect();
        Ok((!about.is_empty()).then(|| about.join("\n\n")))
    }
}

/// Asks the method in the name of whoever has sent the message what has happened since the cursor.
async fn first(
    service: &Methods,
    event: &Event,
    poll: &Poll,
    oldest: Option<Timestamp>,
    context: &RequestContext<RoleServer>,
) -> Result<News, ErrorData> {
    let arguments = poll.arguments.as_ref();
    let wrong = arguments.and_then(|chosen| unknown_field(&event.input_schema, chosen));
    let ask = |input| ask_exactly(service, &event.method, input, wrong.clone(), context);
    let told = poll.ask(event, oldest, ask).await;
    told.map_err(ErrorData::from)
}

/// Those of all of which whoever asks gets to see a method.
async fn shown<One: Clone + Sync>(
    all: &[One],
    methods: impl Fn(&One) -> Vec<String>,
    context: &RequestContext<RoleServer>,
) -> Result<Vec<One>, ErrorData> {
    let asked = context.extensions.get::<Parts>();
    let visible = asked.and_then(|asked| asked.extensions.get::<Visible>());
    let Some(visible) = visible.filter(|_| !all.is_empty()) else {
        return Ok(all.to_vec());
    };
    let with_methods: Vec<_> = all.iter().map(|one| (one, methods(one))).collect();
    let every = with_methods.iter().flat_map(|(_, methods)| methods.clone());
    let seen = tokio::select! {
        seen = visible.of(every.collect()) => seen,
        // Nobody reads what is said now.
        () = context.ct.cancelled() => Err(ConnectError::canceled("The caller has hung up.")),
    };
    let seen = seen.map_err(|error| {
        Refused::with(asked, &error);
        ErrorData::internal_error(text(&error), None)
    })?;
    let seen: HashSet<_> = seen.into_iter().collect();
    let shown = with_methods.into_iter();
    let shown = shown.filter(|(_, methods)| methods.iter().any(|method| seen.contains(method)));
    Ok(shown.map(|(one, _)| one.clone()).collect())
}

/// Asks the method as [`ask`] does, with what an agent sends. `wrong` says that it has a field which is
/// not there. No method runs with that, but the call passes all that stands around the method, as it
/// does with any other input that cannot be read: whoever has to sign in hears that first, and the log
/// has its line.
async fn ask_exactly(
    service: &Methods,
    path: &str,
    input: JsonObject,
    wrong: Option<String>,
    context: &RequestContext<RoleServer>,
) -> Result<Value, ConnectError> {
    let input = match wrong {
        Some(_) => "[".to_owned(),
        None => Value::Object(input).to_string(),
    };
    let answer = ask(service, path, input, context).await;
    answer.map_err(|error| match wrong {
        Some(wrong) if error.code == ErrorCode::InvalidArgument => {
            ConnectError::invalid_argument(wrong)
        }
        _ => error,
    })
}

/// Whether the message is of an MCP before 2026-07-28, which has no events and no word for hanging up.
fn is_older(context: &RequestContext<RoleServer>) -> bool {
    let version = context.protocol_version();
    version.is_none_or(|version| version < ProtocolVersion::V_2026_07_28)
}

/// The name in the header, also when it is written in Base64, as every name may be and one with other
/// letters than those of ASCII has to be. There is none when it is there twice: whoever stands in between
/// may go by the other one.
fn named(headers: &HeaderMap) -> Option<String> {
    let mut all = headers.get_all(HEADER_MCP_NAME).iter();
    let (Some(name), None) = (all.next(), all.next()) else {
        return None;
    };
    let name = name.to_str().ok()?;
    let coded = name.strip_prefix(BASE64_HEADER_PREFIX);
    match coded.and_then(|coded| coded.strip_suffix(BASE64_HEADER_SUFFIX)) {
        Some(coded) => String::from_utf8(STANDARD.decode(coded).ok()?).ok(),
        None => Some(name.to_owned()),
    }
}

/// Asks the method in the name of whoever has sent the message, until they hang up.
async fn ask(
    service: &Methods,
    path: &str,
    input: String,
    context: &RequestContext<RoleServer>,
) -> Result<Value, ConnectError> {
    let asked = context.extensions.get::<Parts>();
    let mut headers = headers(asked.map(|asked| &asked.headers));
    belongs(&mut headers, &context.meta);
    let answer = whole(answer(service, path, input, headers, extensions(asked)));
    let hung_up = async {
        if is_older(context) {
            pending::<()>().await;
        }
        context.ct.cancelled().await;
    };
    let answer = tokio::select! {
        answer = answer => answer,
        // Nobody reads what is said now.
        () = hung_up => Err(ConnectError::canceled("The caller has hung up.")),
    };
    if let Err(error) = &answer
        && error.code == ErrorCode::Unauthenticated
    {
        Refused::with(asked, error);
    }
    answer
}

/// Calls the method as a client of Connect would. What layers have put into the extensions of the
/// request goes along, as it does over the other protocols.
pub async fn answer(
    service: &Methods,
    path: &str,
    input: String,
    headers: HeaderMap,
    extensions: Extensions,
) -> Result<Value, ConnectError> {
    let broken = |error: serde_json::Error| {
        ConnectError::internal("The answer of the method cannot be read.").with_source(error)
    };
    let mut request = http::Request::post(path)
        .body(Body::from(input))
        .map_err(|error| {
            ConnectError::internal("The method cannot be called.").with_source(error)
        })?;
    *request.headers_mut() = headers;
    *request.extensions_mut() = extensions;
    let Ok(answer) = service.clone().oneshot(request).await;
    let (parts, body) = answer.into_parts();
    let body = body.collect().await.map_err(|error| {
        ConnectError::internal("The answer of the method broke off.").with_source(error)
    })?;
    let body = body.to_bytes();
    if parts.status == StatusCode::OK {
        return serde_json::from_slice(&body).map_err(broken);
    }
    let mut error: ConnectError = serde_json::from_slice(&body).map_err(broken)?;
    *error.response_headers_mut() = parts.headers;
    for of_the_message in [CONTENT_LENGTH, CONTENT_TYPE] {
        error.response_headers_mut().remove(of_the_message);
    }
    Err(error)
}

pub fn extensions(asked: Option<&Parts>) -> Extensions {
    let mut extensions = asked.map_or_else(Extensions::new, |asked| asked.extensions.clone());
    // These are for the message of MCP alone.
    extensions.remove::<Refused>();
    extensions.remove::<Visible>();
    extensions
}

/// The headers that came, without those that speak of the message of MCP itself.
pub fn headers(sent: Option<&HeaderMap>) -> HeaderMap {
    let mut headers = sent.cloned().unwrap_or_default();
    for of_the_message in [ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH] {
        headers.remove(of_the_message);
    }
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let version = HeaderName::from_static("connect-protocol-version");
    headers.insert(version, HeaderValue::from_static("1"));
    headers
}

/// Which chain of calls the call belongs to, its message knows better than the connection.
fn belongs(headers: &mut HeaderMap, said: &JsonObject) {
    if !said.contains_key(TRACE[0]) {
        return;
    }
    for name in TRACE {
        let said = said.get(name).and_then(Value::as_str);
        match said.and_then(|said| HeaderValue::from_str(said).ok()) {
            Some(said) => headers.insert(name, said),
            None => headers.remove(name),
        };
    }
}

/// An error in the way of MCP: a text for an agent, and all of it for a program.
fn told(error: &ConnectError) -> CallToolResult {
    let mut result = CallToolResult::error(vec![ContentBlock::text(text(error))]);
    if let Ok(whole) = serde_json::to_value(error) {
        let mut meta = MetaObject::default();
        meta.insert(ERROR.to_owned(), whole);
        result = result.with_meta(Some(meta));
    }
    result
}

/// `not_found (ORDER_NOT_FOUND): There is no order with this number.`
pub fn text(error: &ConnectError) -> String {
    let mut text = error.code.as_str().to_owned();
    if let Some(reason) = reason(error) {
        text = format!("{text} ({reason})");
    }
    if let Some(message) = error.message.as_deref().filter(|said| !said.is_empty()) {
        text = format!("{text}: {message}");
    }
    text
}

/// The name of the error, when it has the standard detail for one.
fn reason(error: &ConnectError) -> Option<String> {
    let mut details = error.details.iter();
    let detail = details.find(|detail| detail.type_url == ErrorInfo::FULL_NAME)?;
    let value = detail.value.as_deref()?.trim_end_matches('=');
    let info = ErrorInfo::decode_from_slice(&STANDARD_NO_PAD.decode(value).ok()?);
    Some(info.ok()?.reason)
}

#[cfg(test)]
mod tests {
    use std::{
        convert::Infallible,
        future::{Ready, ready},
        time::Duration,
    };

    use axum::{
        Router,
        body::{Body, Bytes},
    };
    use futures_util::stream;
    use http::{Request, Response};
    use serde_json::{Value, json};
    use tokio::time::timeout;
    use tower::{ServiceExt as _, service_fn};

    use super::{LARGEST_MESSAGE, Server};
    use crate::agent;

    /// What reads it into JSON takes a hundred times the memory.
    #[tokio::test]
    async fn a_message_may_be_as_large_as_the_server_says() {
        let list = r#"{ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }"#;
        let server = || Server::new("test", "0.0.0");
        for (server, most) in [
            (server(), LARGEST_MESSAGE),
            (server().with_largest_message(100), 100),
            (server().with_largest_message(3 << 20), 3 << 20),
        ] {
            let routes = server.into_router();
            for (length, status) in [(most, 200), (most + 1, 413)] {
                let message = " ".repeat(length - list.len()) + list;
                let call = Request::post("/").header("host", "library.test");
                let call = call.header("content-type", "application/json");
                let call = call.header("accept", "application/json, text/event-stream");
                let call = call.body(Body::from(message)).unwrap();
                let answer = routes.clone().oneshot(call).await.unwrap();
                assert_eq!(answer.status(), status, "{length} of {most}");
            }
        }
    }

    const BIND: &str = "/library.v1.Books/Bind";

    /// A tool whose work goes on, and tells of itself as an event, all by one method.
    fn that_breaks<Answer>(breaks: impl Fn() -> Answer + Clone + Send + Sync + 'static) -> Router
    where
        Answer: Future<Output = Result<Response<Body>, Infallible>> + Send + 'static,
    {
        let method = "io.github.amsokol.unisono/method";
        let description = json!({
            "tools": [{
                "name": "Bind",
                "inputSchema": { "type": "object" },
                "_meta": {
                    method: BIND,
                    "io.github.amsokol.unisono/goes_on": {
                        "in": BIND,
                        "asks": "id",
                        "number": ["id"],
                        "state": ["state"],
                        "while": {},
                    },
                },
            }],
            "events": [{
                "name": "book.bound",
                "description": "A book is bound.",
                "inputSchema": { "type": "object" },
                "payloadSchema": { "type": "object" },
                "_meta": { method: BIND, "io.github.amsokol.unisono/limit": 3 },
            }],
        });
        let service = service_fn(move |_: Request<Body>| breaks());
        let server = Server::new("test", "0.0.0");
        let server = server.with_service(&description.to_string(), [&BIND[1..]], service);
        server.unwrap().into_router()
    }

    /// The task in which it is asked would end without a word, and whoever asks would wait for ever.
    #[tokio::test]
    async fn a_method_that_panics_is_answered() {
        const TASKS: &[&str] = &["io.modelcontextprotocol/tasks"];
        let broken_off = || {
            let body = stream::once(async { panic!("private") as Result<Bytes, Infallible> });
            ready(Ok(Response::new(Body::from_stream(body))))
        };
        for (when, routes) in [
            (
                "before it waits",
                that_breaks(|| -> Ready<_> { panic!("private") }),
            ),
            ("at its work", that_breaks(|| async { panic!("private") })),
            ("in its answer", that_breaks(broken_off)),
        ] {
            for (method, name, params) in [
                (
                    "tools/call",
                    "Bind",
                    json!({ "name": "Bind", "arguments": {} }),
                ),
                (
                    "tasks/get",
                    "Bind.1600000000.Nw",
                    json!({ "taskId": "Bind.1600000000.Nw" }),
                ),
                ("events/poll", "book.bound", json!({ "name": "book.bound" })),
            ] {
                let which = format!("{method}, {when}");
                let answer = agent::send(&routes, method, name, params, TASKS);
                let answer = timeout(Duration::from_secs(10), answer).await;
                let (_, answer) = answer.expect(&which);
                let said = if method == "tools/call" {
                    assert_eq!(answer["result"]["isError"], true, "{which}: {answer}");
                    &answer["result"]["content"][0]["text"]
                } else {
                    assert_eq!(answer["error"]["code"], -32603, "{which}: {answer}");
                    &answer["error"]["message"]
                };
                assert_eq!(*said, Value::from("internal"), "{which}: {answer}");
            }
        }
    }
}
