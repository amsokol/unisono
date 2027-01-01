//! The calls of one component to another.

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Instant,
};

use axum::body::Bytes;
use connectrpc::{
    CodecFormat, ConnectError, ErrorCode, Payload, Protocol,
    client::{BoxFuture, ClientBody, ClientConfig, ClientTransport, HttpClient},
};
use connectrpc_mcp::McpTransport;
use http::{
    HeaderName, HeaderValue, Request, Response, StatusCode, Uri, header::ACCEPT_ENCODING,
    uri::Scheme,
};
use http_body::Frame;
use http_body_util::{BodyExt as _, Full, combinators::UnsyncBoxBody};
use tower::ServiceExt as _;
use tracing::Instrument as _;

use crate::{
    Component, End, Extension, Method, Outgoing, Program, StartError,
    bounds::Bounds,
    contract::Methods,
    current::{self, Call},
    follow::{Followed, Followers},
    places::{self, Places},
    program::is_path,
    waits,
    weight::too_heavy,
};

/// The way to another component. A client that connect-rust has generated takes it as its
/// transport: `neighbour.client(BooksServiceClient::new)`.
#[derive(Clone)]
pub struct Neighbour {
    place: Place,
    config: ClientConfig,
    methods: Arc<Methods>,
    extensions: Arc<[Arc<dyn Extension>]>,
    places: Places,
    bounds: Bounds,
    /// Whether the program asks for answers that are compressed.
    compressed: bool,
}

#[derive(Clone)]
enum Place {
    /// In this program: the call goes through memory.
    Here(Followed),
    /// In another one, over Connect.
    There(HttpClient),
    /// In another one, over MCP.
    ThereOverMcp(McpTransport<HttpClient>),
}

/// Marks every answer of a neighbour, and so every error that a client makes of one: of an answer
/// it keeps the headers. No answer of the program has it, because no such error leaves as it is.
const MARK: HeaderName = HeaderName::from_static("unisono-of-a-neighbour");

/// By these a client of Connect, and one of gRPC, says that it takes answers that are compressed.
const ASKS_TO_COMPRESS: [HeaderName; 2] = [
    ACCEPT_ENCODING,
    HeaderName::from_static("grpc-accept-encoding"),
];

/// Whether a neighbour has made the error, or the way to it.
pub(crate) fn has_made(error: &ConnectError) -> bool {
    error.response_headers().contains_key(MARK)
}

type Broken = Box<dyn std::error::Error + Send + Sync>;
type Body = UnsyncBoxBody<Bytes, Broken>;

impl Neighbour {
    fn new(program: &Program, place: Place, address: Uri) -> Self {
        Self {
            place,
            config: held_to(&program.bounds, ClientConfig::new(address)),
            methods: Arc::clone(&program.methods),
            extensions: Arc::clone(&program.extensions),
            places: program.places.clone(),
            bounds: program.bounds,
            compressed: false,
        }
    }

    pub(crate) fn nearby(program: &Program, component: &Component) -> Self {
        let place = Place::Here(program.answers(component));
        Self::new(program, place, Uri::from_static("http://nearby"))
    }

    pub(crate) fn at(program: &Program, address: Uri) -> Result<Self, StartError> {
        if address.scheme() != Some(&Scheme::HTTP) || address.host().is_none() {
            return Err(StartError::Address(address));
        }
        let place = Place::There(HttpClient::plaintext());
        Ok(Self::new(program, place, address))
    }

    /// The same way, but over MCP, which the program of the neighbour answers at this address below
    /// its own: `/mcp`, when it does not say another one. In one program it changes nothing.
    ///
    /// # Errors
    ///
    /// When it is not what [`Program::with_mcp_at`] takes, or after [`Self::with_compressed_answers`].
    pub fn over_mcp(mut self, mcp: &str) -> Result<Self, StartError> {
        if !is_path(mcp) {
            return Err(StartError::McpAddress(mcp.to_owned()));
        }
        if let Place::There(client) = self.place {
            if self.compressed {
                return Err(StartError::CompressedOverMcp);
            }
            let base = self.config.base_uri().clone();
            let address = format!("{}{mcp}", base.to_string().trim_end_matches('/'));
            let address = address.parse().map_err(|_| StartError::Address(base))?;
            // It holds the message twice, and once in quotation marks.
            let largest = self.bounds.message.saturating_mul(4);
            let transport = McpTransport::new(client, address).with_largest_answer(largest);
            self.config = held_to(&self.bounds, transport.config());
            self.place = Place::ThereOverMcp(transport);
        }
        Ok(self)
    }

    /// The same way, but the neighbour is asked for answers that are compressed with gzip, which it
    /// does from 1 KiB on. Take it where the way is slow, such as to a data centre far away: most
    /// networks between two programs are faster than gzip. In one program it changes nothing.
    ///
    /// # Errors
    ///
    /// After [`Self::over_mcp`]: there is no such answer over MCP.
    pub fn with_compressed_answers(mut self) -> Result<Self, StartError> {
        if matches!(self.place, Place::ThereOverMcp(_)) {
            return Err(StartError::CompressedOverMcp);
        }
        self.compressed = true;
        Ok(self)
    }

    /// The generated client of a service that the neighbour has. Leave its form as it is: an
    /// answer that comes in JSON over Connect is held to the limit of its parts only when all of them are
    /// in the memory.
    pub fn client<Client>(&self, new: impl FnOnce(Self, ClientConfig) -> Client) -> Client {
        new(self.clone(), self.config.clone())
    }
}

/// A client takes no larger answer than the program takes a call, and waits no longer than a call may
/// take. It has a time of its own because a task may call that no call has begun, and then nothing
/// else ends it.
fn held_to(bounds: &Bounds, client: ClientConfig) -> ClientConfig {
    client
        .with_default_timeout(bounds.at_most)
        .with_default_max_message_size(bounds.message)
        .with_default_element_memory_limit(bounds.parts())
}

impl ClientTransport for Neighbour {
    type ResponseBody = Body;
    type Error = ConnectError;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Body>, ConnectError>> {
        let Call {
            known: answered,
            until,
        } = current::current();
        let method = method(request.uri().path()).to_owned();
        // Whoever asks may wait for less than the call has left, and never for more.
        let said = waits::said(request.headers(), Protocol::Connect);
        let said = said.map(|time| Instant::now() + time);
        let until = said.into_iter().chain(until).min();
        let is_here = matches!(self.place, Place::Here(_));
        if is_here || !self.compressed {
            // Every client asks for it, and knows nothing of the way.
            for asks in ASKS_TO_COMPRESS {
                request.headers_mut().remove(asks);
            }
        }
        let address = (!is_here).then(|| self.config.base_uri());
        let (followers, span) = Followers::begin(&self.extensions, |extension| {
            extension.follow_out(&mut Outgoing {
                answered: &answered,
                method: &method,
                address,
                headers: request.headers_mut(),
            })
        });
        let followers = followers.until(until);
        if is_here {
            // It belongs to the call that needs it. That of a task of its own has none.
            let at = answered.get::<places::Place>().cloned();
            let at = at.unwrap_or_else(|| self.places.beside());
            request.extensions_mut().insert(at);
        }
        let place = self.place.clone();
        let extensions = Arc::clone(&self.extensions);
        let known = self.methods.get(&method).cloned();
        let parts = self.bounds.parts();
        let answer = async move {
            let answer = async {
                for extension in extensions.iter() {
                    extension.send(&answered, request.headers_mut()).await?;
                }
                if let Some(until) = until {
                    waits::say_left(request.headers_mut(), Protocol::Connect, until);
                }
                match place {
                    Place::Here(service) => {
                        let Ok(answer) = service.oneshot(request).await;
                        Ok(answer.map(|body| body.map_err(Into::into).boxed_unsync()))
                    }
                    Place::There(client) => sent(&client, request).await,
                    Place::ThereOverMcp(client) => {
                        let answer = sent(&client, request).await?;
                        weighed(answer, known.as_deref(), parts).await
                    }
                }
            };
            let answer = answer.await;
            let mark = HeaderValue::from_static("1");
            match answer {
                Ok(answer) => {
                    let (mut parts, body) = answer.into_parts();
                    parts.headers.insert(MARK, mark);
                    let body = Read {
                        body,
                        status: parts.status,
                        error: Vec::new(),
                        followers: Some(followers),
                    };
                    Ok(Response::from_parts(parts, body.boxed_unsync()))
                }
                Err(mut error) => {
                    error.response_headers_mut().insert(MARK, mark);
                    followers.ended(End::Failed(&error));
                    Err(error)
                }
            }
        };
        Box::pin(answer.instrument(span))
    }
}

/// The path of the method in that of a request. Behind the address of a gateway more may stand
/// before it.
fn method(path: &str) -> &str {
    let mut slashes = path.rmatch_indices('/').skip(1);
    slashes
        .next()
        .map_or(path, |(begin, _)| path.split_at(begin).1)
}

/// The answer while the client reads it. Those who follow the call hear of its end when all of it is
/// there.
struct Read {
    body: Body,
    status: StatusCode,
    /// What has come of an error.
    error: Vec<u8>,
    followers: Option<Followers>,
}

/// An error that is longer is known by its status alone.
const LONGEST_ERROR: usize = 64 * 1024;

impl http_body::Body for Read {
    type Data = Bytes;
    type Error = Broken;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Broken>>> {
        let this = self.get_mut();
        let frame = ready!(Pin::new(&mut this.body).poll_frame(context));
        match &frame {
            Some(Ok(frame)) => {
                if this.status != StatusCode::OK
                    && let Some(data) = frame.data_ref()
                    && this.error.len() + data.len() <= LONGEST_ERROR
                {
                    this.error.extend_from_slice(data);
                }
            }
            Some(Err(_)) => {
                let error = ConnectError::unavailable("The answer broke off.");
                this.ended(End::Failed(&error));
            }
            None if this.status == StatusCode::OK => this.ended(End::Answered),
            None => {
                let error = serde_json::from_slice(&this.error);
                let error = error.unwrap_or_else(|_| ConnectError::new(code(this.status), ""));
                this.ended(End::Failed(&error));
            }
        }
        Poll::Ready(frame)
    }
}

impl Read {
    fn ended(&mut self, how: End<'_>) {
        if let Some(followers) = self.followers.take() {
            followers.ended(how);
        }
    }
}

/// What the client makes of an answer that is no error of Connect, as when a proxy gives it:
/// <https://connectrpc.com/docs/protocol/#http-to-error-code>
fn code(status: StatusCode) -> ErrorCode {
    match status.as_u16() {
        400 => ErrorCode::Internal,
        401 => ErrorCode::Unauthenticated,
        403 => ErrorCode::PermissionDenied,
        404 => ErrorCode::Unimplemented,
        429 | 502 | 503 | 504 => ErrorCode::Unavailable,
        _ => ErrorCode::Unknown,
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

/// An answer over MCP comes as JSON, and the client counts its parts only when all of them are in the
/// memory. That of a method whose contract the program does not name goes on as it is: nobody here
/// knows what it is.
async fn weighed(
    answer: Response<Body>,
    method: Option<&Method>,
    parts: usize,
) -> Result<Response<Body>, ConnectError> {
    let Some(method) = method else {
        return Ok(answer);
    };
    let (head, body) = answer.into_parts();
    let body = body
        .collect()
        .await
        .map_err(|error| ConnectError::unavailable("The answer broke off.").with_source(error))?;
    let body = body.to_bytes();
    let read = Payload::new(body.clone(), CodecFormat::Json);
    if (method.limits.answer_exceeds)(&read, parts) {
        return Err(too_heavy());
    }
    let body = Full::new(body).map_err(Into::into).boxed_unsync();
    Ok(Response::from_parts(head, body))
}
