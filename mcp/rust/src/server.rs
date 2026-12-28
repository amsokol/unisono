//! The side that answers.

use std::{
    collections::HashMap,
    future::ready,
    sync::{Arc, Mutex, PoisonError},
};

use axum::{
    extract::Request,
    middleware::{self, Next},
    response::{IntoResponse as _, Response},
};
use base64::{Engine as _, engine::general_purpose::STANDARD_NO_PAD};
use buffa::{Message as _, MessageName as _};
use connectrpc::{ConnectError, ConnectRpcService, ErrorCode, Router, client::full_body};
use connectrpc_types::google::rpc::ErrorInfo;
use http::{
    HeaderMap, HeaderName, HeaderValue, StatusCode,
    header::{ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE},
    request::Parts,
};
use http_body_util::BodyExt as _;
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        ListToolsResult, MetaObject, PaginatedRequestParams, ServerCapabilities, ServerConfig,
        Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde::Deserialize;
use serde_json::{Map, Value};
use tower::ServiceExt as _;

use crate::{ERROR, METHOD};

/// The most that a message may bring. It is read into JSON values, and those take about a hundred
/// times the memory of a text such as `[0,0,…]`. What is larger goes over Connect.
const AT_MOST: usize = 1024 * 1024;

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
}

/// A server of MCP. Its tools are methods of Connect.
#[derive(Clone)]
pub struct Server {
    itself: Implementation,
    /// In the order in which they were given.
    tools: Vec<Tool>,
    /// The path of the method that each tool is.
    paths: HashMap<String, String>,
    /// Every method by its path, also one that is no tool.
    methods: HashMap<String, ConnectRpcService<Router>>,
}

impl Server {
    /// A server without tools, with the name and the version that it gives of itself.
    #[must_use]
    pub fn new(name: &str, version: &str) -> Self {
        Self {
            itself: Implementation::new(name, version),
            tools: Vec::new(),
            paths: HashMap::new(),
            methods: HashMap::new(),
        }
    }

    /// Adds a service. Those of its methods are tools that the description names, which may speak of
    /// more. The others an agent does not hear of, and a program with the transport of this crate
    /// calls them too.
    ///
    /// # Errors
    ///
    /// When the description cannot be read, or a tool of this name is there already.
    pub fn with_service(
        mut self,
        description: &str,
        service: &ConnectRpcService<Router>,
    ) -> Result<Self, ToolError> {
        #[derive(Deserialize)]
        struct Description {
            tools: Vec<Tool>,
        }
        let read: Description = serde_json::from_str(description)
            .map_err(|error| ToolError::Description(error.to_string()))?;
        for path in service.dispatcher().methods() {
            self.methods.insert(format!("/{path}"), service.clone());
        }
        for tool in read.tools {
            let method = tool.meta.as_ref().and_then(|meta| meta.get(METHOD));
            let path = method.and_then(Value::as_str).ok_or_else(|| {
                ToolError::Description(format!("{} does not name its method", tool.name))
            })?;
            if !service.dispatcher().has_method(path) {
                continue;
            }
            let path = path.to_owned();
            if self.paths.insert(tool.name.to_string(), path).is_some() {
                return Err(ToolError::SameName(tool.name.into_owned()));
            }
            self.tools.push(tool);
        }
        Ok(self)
    }

    /// The server as routes. It answers at the root of them: `nest_service("/mcp", …)`.
    pub fn into_router(self) -> axum::Router {
        let server = Arc::new(self);
        let config = StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .with_max_request_body_bytes(AT_MOST)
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

/// That whoever calls has to sign in. MCP wants it as an answer of HTTP and not of the tool, or an
/// agent does not begin to sign in.
#[derive(Clone, Default)]
struct Refused(Arc<Mutex<Option<ConnectError>>>);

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
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(self.0.itself.clone())
    }

    fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send {
        ready(Ok(ListToolsResult::with_all_items(self.0.tools.clone())))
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
        let asked = context.extensions.get::<Parts>();
        let headers = asked.map(|asked| &asked.headers);
        match answer(service, path, call.arguments.unwrap_or_default(), headers).await {
            Ok(answer) => Ok(CallToolResult::structured(answer).into()),
            Err(error) => {
                if error.code == ErrorCode::Unauthenticated
                    && let Some(refused) = asked.and_then(|asked| asked.extensions.get::<Refused>())
                {
                    *refused.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(error.clone());
                }
                Ok(told(&error).into())
            }
        }
    }
}

/// Calls the method as a client of Connect would.
async fn answer(
    service: &ConnectRpcService<Router>,
    path: &str,
    input: Map<String, Value>,
    sent: Option<&HeaderMap>,
) -> Result<Value, ConnectError> {
    let broken = |error: serde_json::Error| {
        ConnectError::internal("The answer of the method cannot be read.").with_source(error)
    };
    let mut request = http::Request::post(path)
        .body(full_body(Value::Object(input).to_string().into()))
        .map_err(|error| {
            ConnectError::internal("The method cannot be called.").with_source(error)
        })?;
    *request.headers_mut() = headers(sent);
    let Ok(answer) = service.clone().oneshot(request).await;
    let (parts, body) = answer.into_parts();
    let Ok(body) = body.collect().await;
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

/// The headers that came, without those that speak of the message of MCP itself.
fn headers(sent: Option<&HeaderMap>) -> HeaderMap {
    let mut headers = sent.cloned().unwrap_or_default();
    for of_the_message in [ACCEPT, ACCEPT_ENCODING, CONTENT_LENGTH] {
        headers.remove(of_the_message);
    }
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let version = HeaderName::from_static("connect-protocol-version");
    headers.insert(version, HeaderValue::from_static("1"));
    headers
}

/// An error in the way of MCP: a text for an agent, and all of it for a program.
fn told(error: &ConnectError) -> CallToolResult {
    let mut text = error.code.as_str().to_owned();
    if let Some(reason) = reason(error) {
        text = format!("{text} ({reason})");
    }
    if let Some(message) = &error.message {
        text = format!("{text}: {message}");
    }
    let mut result = CallToolResult::error(vec![ContentBlock::text(text)]);
    if let Ok(whole) = serde_json::to_value(error) {
        let mut meta = MetaObject::default();
        meta.insert(ERROR.to_owned(), whole);
        result = result.with_meta(Some(meta));
    }
    result
}

/// The name of the error, when it has the standard detail for one.
fn reason(error: &ConnectError) -> Option<String> {
    let mut details = error.details.iter();
    let detail = details.find(|detail| detail.type_url == ErrorInfo::FULL_NAME)?;
    let value = detail.value.as_deref()?.trim_end_matches('=');
    let info = ErrorInfo::decode_from_slice(&STANDARD_NO_PAD.decode(value).ok()?);
    Some(info.ok()?.reason)
}
