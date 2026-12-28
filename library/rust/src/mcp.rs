//! MCP, the way in for agents. No session is kept, so any copy of the program answers any
//! request.

use std::{collections::HashMap, sync::Arc};

use axum::{
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::Extensions,
    middleware,
    response::{IntoResponse as _, Response},
};
use rmcp::{
    ErrorData, RoleServer, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, Implementation, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde::Deserialize;
use url::Url;

use crate::{
    call::Challenge,
    component::Tools,
    extension::{Answering, Extension, Next, Received},
    problem::{INTERNAL_ERROR, INVALID_INPUT},
    request::{Asked, LARGEST_BODY},
};

/// The server of MCP: the tools of all components as one list. What a tool is and does says the
/// generated code.
#[derive(Clone)]
pub(crate) struct Server {
    pub(crate) name: &'static str,
    pub(crate) version: &'static str,
    /// Those of each component.
    pub(crate) tools: Vec<Arc<dyn Tools>>,
    pub(crate) by_name: Arc<HashMap<&'static str, Arc<dyn Tools>>>,
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let server = Implementation::new(self.name, self.version);
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(server)
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut all = Vec::new();
        for tools in &self.tools {
            all.extend(tools.list(context.clone()).await?.tools);
        }
        Ok(ListToolsResult::with_all_items(all))
    }

    async fn call_tool(
        &self,
        call: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(tools) = self.by_name.get(&*call.name) else {
            let text = "There is no such tool. `tools/list` names those there are.";
            return Err(ErrorData::invalid_params(text, None));
        };
        tools.call(call, context).await
    }
}

/// The server at its address. Only pages from these places may call it from a browser.
pub(crate) fn service(
    server: Server,
    pages: &[Url],
) -> StreamableHttpService<Server, NeverSessionManager> {
    // Without its port a place would stand for all ports.
    let place = |page: &Url| {
        let (host, port) = (page.host_str()?, page.port_or_known_default()?);
        Some(format!("{}://{host}:{port}", page.scheme()))
    };
    let mut config = StreamableHttpServerConfig::default()
        .with_allowed_origins(pages.iter().filter_map(place))
        .enforce_origin_validation()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        // The check against a page that points its own name at this machine. A page says where
        // it comes from, which is checked, and behind a gateway the name is another one.
        .disable_allowed_hosts();
    config.max_request_body_bytes = LARGEST_BODY;
    let sessions = Arc::new(NeverSessionManager::default());
    StreamableHttpService::new(move || Ok(server.clone()), sessions, config)
}

/// Stands around the server. The call of a tool finds the extensions on its way to the
/// operation. Everything else, such as the list of tools, finds them here.
pub(crate) async fn enter(
    State(extensions): State<Arc<[Arc<dyn Extension>]>>,
    request: Request,
    next: middleware::Next,
) -> Response {
    /// What a client sends. Two members with one name are none.
    #[derive(Deserialize)]
    struct Message {
        method: String,
    }
    let (mut parts, body) = request.into_parts();
    let Ok(body): Result<Bytes, _> = to_bytes(body, LARGEST_BODY).await else {
        return INVALID_INPUT.into_response();
    };
    let Some(asked) = parts.extensions.get::<Asked>().cloned() else {
        return INTERNAL_ERROR.into_response();
    };
    let message = serde_json::from_slice::<Message>(&body);
    if message.is_ok_and(|message| message.method == "tools/call") {
        let challenge = Challenge::default();
        parts.extensions.insert(challenge.clone());
        let answer = next.run(Request::from_parts(parts, Body::from(body))).await;
        return challenge.take().unwrap_or(answer);
    }
    let serve = |_: Extensions| -> Answering<'_> {
        let request = Request::from_parts(parts.clone(), Body::from(body.clone()));
        Box::pin(next.clone().run(request))
    };
    let mut call = Received {
        operation: None,
        headers: (*asked.headers).clone(),
        known: Extensions::new(),
        correlation_id: asked.correlation_id,
    };
    let next = Next {
        extensions: &extensions,
        last: &serve,
    };
    next.run(&mut call).await
}
