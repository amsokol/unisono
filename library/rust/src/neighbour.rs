//! The calls of one component to another.

use std::sync::Arc;

use axum::body::Bytes;
use connectrpc::{
    ConnectError, ConnectRpcService,
    client::{BoxFuture, ClientBody, ClientConfig, ClientTransport, HttpClient},
};
use connectrpc_mcp::McpTransport;
use http::{HeaderName, HeaderValue, Request, Response, Uri, uri::Scheme};
use http_body_util::{BodyExt as _, combinators::UnsyncBoxBody};
use tower::ServiceExt as _;

use crate::{
    Component, Extension, Program, StartError, current,
    places::{self, Places},
    program::is_path,
    work::Work,
};

/// The way to another component. A client that connect-rust has generated takes it as its
/// transport: `neighbour.client(BooksServiceClient::new)`.
#[derive(Clone)]
pub struct Neighbour {
    place: Place,
    config: ClientConfig,
    extensions: Arc<[Arc<dyn Extension>]>,
    places: Places,
}

#[derive(Clone)]
enum Place {
    /// In this program: the call goes through memory.
    Here(ConnectRpcService<Work>),
    /// In another one, over Connect.
    There(HttpClient),
    /// In another one, over MCP.
    ThereOverMcp(McpTransport<HttpClient>),
}

/// Marks every answer of a neighbour, and so every error that a client makes of one: of an answer
/// it keeps the headers. No answer of the program has it, because no such error leaves as it is.
const MARK: HeaderName = HeaderName::from_static("unisono-of-a-neighbour");

/// Whether a neighbour has made the error, or the way to it.
pub(crate) fn has_made(error: &ConnectError) -> bool {
    error.response_headers().contains_key(MARK)
}

type Body = UnsyncBoxBody<Bytes, Box<dyn std::error::Error + Send + Sync>>;

impl Neighbour {
    pub(crate) fn nearby(program: &Program, component: &Component) -> Self {
        Self {
            place: Place::Here(component.service.clone()),
            config: ClientConfig::new(Uri::from_static("http://nearby")),
            extensions: Arc::clone(&program.extensions),
            places: program.places.clone(),
        }
    }

    pub(crate) fn at(program: &Program, address: Uri) -> Result<Self, StartError> {
        if address.scheme() != Some(&Scheme::HTTP) || address.host().is_none() {
            return Err(StartError::Address(address));
        }
        Ok(Self {
            place: Place::There(HttpClient::plaintext()),
            config: ClientConfig::new(address),
            extensions: Arc::clone(&program.extensions),
            places: program.places.clone(),
        })
    }

    /// The same way, but over MCP, which the program of the neighbour answers at this address below
    /// its own: `/mcp`, when it does not say another one. In one program it changes nothing.
    ///
    /// # Errors
    ///
    /// When it is not what [`Program::with_mcp_at`] takes.
    pub fn over_mcp(mut self, mcp: &str) -> Result<Self, StartError> {
        if !is_path(mcp) {
            return Err(StartError::McpAddress(mcp.to_owned()));
        }
        if let Place::There(client) = self.place {
            let base = self.config.base_uri().clone();
            let address = format!("{}{mcp}", base.to_string().trim_end_matches('/'));
            let address = address.parse().map_err(|_| StartError::Address(base))?;
            let transport = McpTransport::new(client, address);
            self.config = transport.config();
            self.place = Place::ThereOverMcp(transport);
        }
        Ok(self)
    }

    /// The generated client of a service that the neighbour has.
    pub fn client<Client>(&self, new: impl FnOnce(Self, ClientConfig) -> Client) -> Client {
        new(self.clone(), self.config.clone())
    }
}

impl ClientTransport for Neighbour {
    type ResponseBody = Body;
    type Error = ConnectError;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Body>, ConnectError>> {
        let answered = current::current();
        for extension in self.extensions.iter() {
            extension.send(&answered, request.headers_mut());
        }
        if matches!(self.place, Place::Here(_)) {
            // It belongs to the call that needs it. That of a task of its own has none.
            let at = answered.get::<places::Place>().cloned();
            let at = at.unwrap_or_else(|| self.places.beside());
            request.extensions_mut().insert(at);
        }
        let place = self.place.clone();
        Box::pin(async move {
            let mut answer = match place {
                Place::Here(service) => {
                    let Ok(answer) = service.oneshot(request).await;
                    Ok(answer.map(|body| body.map_err(|never| match never {}).boxed_unsync()))
                }
                Place::There(client) => sent(&client, request).await,
                Place::ThereOverMcp(client) => sent(&client, request).await,
            };
            let headers = match &mut answer {
                Ok(answer) => answer.headers_mut(),
                Err(error) => error.response_headers_mut(),
            };
            headers.insert(MARK, HeaderValue::from_static("1"));
            answer
        })
    }
}

async fn sent<Client>(
    client: &Client,
    request: Request<ClientBody>,
) -> Result<Response<Body>, ConnectError>
where
    Client: ClientTransport<Error = ConnectError>,
    <Client::ResponseBody as http_body::Body>::Error:
        Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let answer = client.send(request).await?;
    Ok(answer.map(|body| body.map_err(Into::into).boxed_unsync()))
}
