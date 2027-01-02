//! The calls of one component to another.

use std::{
    net::SocketAddr,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, ready},
    time::Instant,
};

use axum::body::Bytes;
use connectrpc::{
    CodecFormat, ConnectError, ErrorCode, Payload, Protocol,
    client::{BoxFuture, ClientBody, ClientConfig, ClientTransport},
};
use connectrpc_mcp::McpTransport;
use http::{
    Extensions, HeaderName, HeaderValue, Request, Response, StatusCode, Uri,
    header::ACCEPT_ENCODING, uri::Scheme,
};
use http_body::Frame;
use http_body_util::{BodyExt as _, Full};
use tower::ServiceExt as _;
use tracing::Instrument as _;

use crate::{
    Component, End, Extension, Method, Outgoing, Program, StartError,
    bounds::Bounds,
    connections::{Body, Broken, Connections, Http},
    contract::Methods,
    current::{self, Call},
    follow::{Followed, Followers, LONGEST_ERROR, LastWord},
    grpc::{self, OverGrpc},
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
    chosen: Chosen,
}

/// What the program has said of the way.
#[derive(Clone, Default)]
struct Chosen {
    /// That of the program of the neighbour. There is none in this one.
    address: Option<Uri>,
    over: Option<Over>,
    /// The address of MCP below the other one.
    mcp: Option<Box<str>>,
    compressed: bool,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Over {
    Http1,
    Http2,
    Grpc,
}

impl Over {
    const fn name(self) -> &'static str {
        match self {
            Self::Http1 => "over_http1",
            Self::Http2 => "over_http2",
            Self::Grpc => "over_grpc",
        }
    }
}

#[derive(Clone)]
enum Place {
    /// In this program: the call goes through memory.
    Here(Followed),
    /// In another one, over Connect.
    There(Connections),
    /// In another one, over gRPC.
    ThereOverGrpc(OverGrpc),
    /// In another one, over MCP.
    ThereOverMcp(McpTransport<Connections>),
}

/// Marks every answer of a neighbour, and so every error that a client makes of one: of an answer
/// it keeps the headers. No answer of the program has it, because no such error leaves as it is.
const MARK: HeaderName = HeaderName::from_static("unisono-of-a-neighbour");

/// By these a client of Connect, and one of gRPC, says that it takes answers that are compressed.
const ASKS_TO_COMPRESS: [HeaderName; 3] =
    [ACCEPT_ENCODING, grpc::ACCEPTS_IN_A_STREAM, grpc::ACCEPTS];

/// Whether a neighbour has made the error, or the way to it.
pub(crate) fn has_made(error: &ConnectError) -> bool {
    error.response_headers().contains_key(MARK)
}

impl Neighbour {
    fn new(program: &Program, place: Place, config: ClientConfig, chosen: Chosen) -> Self {
        Self {
            place,
            config: held_to(&program.bounds, config),
            methods: Arc::clone(&program.methods),
            extensions: Arc::clone(&program.extensions),
            places: program.places.clone(),
            bounds: program.bounds,
            chosen,
        }
    }

    pub(crate) fn nearby(program: &Program, component: &Component) -> Self {
        let place = Place::Here(program.answers(component));
        let config = ClientConfig::new(Uri::from_static("http://nearby"));
        Self::new(program, place, config, Chosen::default())
    }

    pub(crate) fn at(program: &Program, address: Uri) -> Result<Self, StartError> {
        let is_http = [&Scheme::HTTP, &Scheme::HTTPS]
            .map(Some)
            .contains(&address.scheme());
        if !is_http || address.host().is_none() {
            return Err(StartError::Address(address));
        }
        let mut chosen = Chosen::default();
        let (place, config) = chosen.way(&address, None, &program.bounds)?;
        chosen.address = Some(address);
        Ok(Self::new(program, place, config, chosen))
    }

    /// The same way, over HTTP/1.1: each call that is on its way has a connection of its own. It is so
    /// too when the program chooses nothing.
    ///
    /// In one program it changes nothing, as all that is said here of the way.
    ///
    /// # Errors
    ///
    /// After [`Self::over_http2`] or [`Self::over_grpc`].
    pub fn over_http1(self) -> Result<Self, StartError> {
        self.over(Over::Http1)
    }

    /// The same way, but over HTTP/2, at `http://…` too. All calls go over one connection, and wait
    /// while there are more of them than the neighbour allows on it, which is often 100 to 250.
    ///
    /// # Errors
    ///
    /// After [`Self::over_http1`] or [`Self::over_grpc`].
    pub fn over_http2(self) -> Result<Self, StartError> {
        self.over(Over::Http2)
    }

    /// The same way, but over gRPC in place of Connect, and so as with [`Self::over_http2`].
    ///
    /// # Errors
    ///
    /// After [`Self::over_http1`], [`Self::over_http2`] or [`Self::over_mcp`].
    pub fn over_grpc(self) -> Result<Self, StartError> {
        self.over(Over::Grpc)
    }

    fn over(mut self, over: Over) -> Result<Self, StartError> {
        if let Some(before) = self.chosen.over.replace(over)
            && before != over
        {
            return Err(StartError::TwoWays(before.name(), over.name()));
        }
        self.goes_as_chosen()
    }

    /// The same way, but over MCP, which the program of the neighbour answers at this address below
    /// its own: `/mcp`, when it does not say another one.
    ///
    /// # Errors
    ///
    /// When it is not what [`Program::with_mcp_at`] takes, or after [`Self::over_grpc`] or
    /// [`Self::with_compressed_answers`].
    pub fn over_mcp(mut self, mcp: &str) -> Result<Self, StartError> {
        if !is_path(mcp) {
            return Err(StartError::McpAddress(mcp.to_owned()));
        }
        self.chosen.mcp = Some(mcp.into());
        self.goes_as_chosen()
    }

    /// The same way, but the neighbour is asked for answers that are compressed with gzip, which it
    /// does from 1 KiB on. Take it where the way is slow, such as to a data centre far away: most
    /// networks between two programs are faster than gzip.
    ///
    /// # Errors
    ///
    /// After [`Self::over_mcp`]: there is no such answer over MCP.
    pub fn with_compressed_answers(mut self) -> Result<Self, StartError> {
        self.chosen.compressed = true;
        self.goes_as_chosen()
    }

    fn goes_as_chosen(mut self) -> Result<Self, StartError> {
        self.chosen.fits()?;
        if let Some(address) = &self.chosen.address {
            let (place, config) = self.chosen.way(address, None, &self.bounds)?;
            self.config = held_to(&self.bounds, config);
            self.place = place;
        }
        Ok(self)
    }

    /// The name and the port of the neighbour, when it lives in another program.
    ///
    /// # Errors
    ///
    /// When nothing streams on the way there.
    pub(crate) fn elsewhere(&self) -> Result<Option<(String, u16)>, ConnectError> {
        if matches!(self.place, Place::ThereOverMcp(_)) {
            return Err(ConnectError::unimplemented(
                "A tool of MCP does not stream.",
            ));
        }
        let address = self.chosen.address.as_ref();
        Ok(address.and_then(|address| {
            let name = address.host()?.trim_matches(['[', ']']).to_owned();
            let usual = if address.scheme() == Some(&Scheme::HTTPS) {
                443
            } else {
                80
            };
            Some((name, address.port_u16().unwrap_or(usual)))
        }))
    }

    /// The way for a subscription, whose stream has no end: to the neighbour in this program, or to
    /// this copy of the one in another program, over a connection of its own.
    pub(crate) fn to_subscribe(
        &self,
        copy: Option<SocketAddr>,
    ) -> Result<(Self, ClientConfig), ConnectError> {
        let mut way = self.clone();
        let mut config = ClientConfig::new(self.config.base_uri().clone());
        if let Some(address) = &self.chosen.address {
            let to_copy = self.chosen.way(address, copy, &self.bounds);
            let no_way = |why| ConnectError::unavailable("There is no way").with_source(why);
            (way.place, config) = to_copy.map_err(no_way)?;
        }
        Ok((way, in_size(&self.bounds, config)))
    }

    /// The generated client of a service that the neighbour has. Leave its form as it is: an
    /// answer that comes in JSON over Connect is held to the limit of its parts only when all of them are
    /// in the memory.
    ///
    /// What a method streams to this client ends after the time of a call too: take
    /// [`Program::subscribe`] for what has no end.
    pub fn client<Client>(&self, new: impl FnOnce(Self, ClientConfig) -> Client) -> Client {
        new(self.clone(), self.config.clone())
    }
}

impl Chosen {
    fn fits(&self) -> Result<(), StartError> {
        let over_mcp = self.mcp.as_ref().map(|_| "over_mcp");
        let other = match self.over {
            Some(Over::Grpc) => Some(Over::Grpc.name()),
            _ if self.compressed => Some("with_compressed_answers"),
            _ => None,
        };
        match over_mcp.zip(other) {
            Some((one, other)) => Err(StartError::TwoWays(one, other)),
            None => Ok(()),
        }
    }

    /// The way to the program at this address, or to one copy of it, and what a client of it has to know.
    fn way(
        &self,
        address: &Uri,
        copy: Option<SocketAddr>,
        bounds: &Bounds,
    ) -> Result<(Place, ClientConfig), StartError> {
        let version = match self.over {
            None | Some(Over::Http1) => Http::One,
            Some(Over::Http2 | Over::Grpc) => Http::Two,
        };
        let connections = Connections::to(address, version, copy);
        let connections = connections.map_err(StartError::Certificates)?;
        let Some(mcp) = &self.mcp else {
            let place = match self.over {
                Some(Over::Grpc) => {
                    Place::ThereOverGrpc(OverGrpc::new(connections, bounds.message))
                }
                _ => Place::There(connections),
            };
            return Ok((place, ClientConfig::new(address.clone())));
        };
        let at_mcp = format!("{}{mcp}", address.to_string().trim_end_matches('/'));
        let at_mcp = at_mcp
            .parse()
            .map_err(|_| StartError::Address(address.clone()))?;
        // It holds the message twice, and once in quotation marks.
        let largest = bounds.message.saturating_mul(4);
        let transport = McpTransport::new(connections, at_mcp).with_largest_answer(largest);
        let config = transport.config();
        Ok((Place::ThereOverMcp(transport), config))
    }
}

/// A client takes no larger answer than the program takes a call, and waits no longer than a call may
/// take. It has a time of its own because a task may call that no call has begun, and then nothing
/// else ends it.
fn held_to(bounds: &Bounds, client: ClientConfig) -> ClientConfig {
    in_size(bounds, client).with_default_timeout(bounds.at_most)
}

fn in_size(bounds: &Bounds, client: ClientConfig) -> ClientConfig {
    client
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
        if is_here || !self.chosen.compressed {
            // Every client asks for it, and knows nothing of the way.
            for asks in ASKS_TO_COMPRESS {
                request.headers_mut().remove(asks);
            }
        }
        let address = (!is_here).then(|| self.config.base_uri());
        let mut nearby = is_here.then(Extensions::new);
        let (followers, span) = Followers::begin(&self.extensions, |extension| {
            extension.follow_out(&mut Outgoing {
                answered: &answered,
                method: &method,
                address,
                headers: request.headers_mut(),
                nearby: nearby.as_mut(),
            })
        });
        let followers = followers.until(until);
        if let Some(handed) = nearby {
            request.extensions_mut().extend(handed);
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
                    Place::There(connections) => connections.send(request).await,
                    Place::ThereOverGrpc(client) => client.send(request).await,
                    Place::ThereOverMcp(client) => {
                        let answer = client.send(request).await?;
                        let answer = answer.map(|body| body.map_err(Into::into).boxed_unsync());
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
                        last: LastWord::of(parts.status, &parts.headers),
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
    /// Where that of a stream stands.
    last: Option<LastWord>,
    followers: Option<Followers>,
}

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
                let data = frame.data_ref().map_or(&[][..], |data| data);
                if let Some(last) = &mut this.last {
                    // Whoever reads it goes then, and does not wait for the end of the answer.
                    if let Some(how) = last.hears(data) {
                        this.ended(End::from(&how));
                    }
                } else if this.status != StatusCode::OK
                    && this.error.len() + data.len() <= LONGEST_ERROR
                {
                    this.error.extend_from_slice(data);
                }
            }
            Some(Err(_)) => this.breaks_off(),
            // A stream has no last word when it breaks off.
            None if this.status == StatusCode::OK && this.last.is_none() => {
                this.ended(End::Answered);
            }
            None if this.status == StatusCode::OK => this.breaks_off(),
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
    fn breaks_off(&mut self) {
        let error = ConnectError::unavailable("The answer broke off.");
        self.ended(End::Failed(&error));
    }

    fn ended(&mut self, how: End<'_>) {
        if let Some(followers) = self.followers.take() {
            followers.ended(how);
        }
    }
}

/// What the client makes of an answer that is no error of Connect, as when a proxy gives it:
/// <https://connectrpc.com/docs/protocol/#http-to-error-code>
pub(crate) fn code(status: StatusCode) -> ErrorCode {
    match status.as_u16() {
        400 => ErrorCode::Internal,
        401 => ErrorCode::Unauthenticated,
        403 => ErrorCode::PermissionDenied,
        404 => ErrorCode::Unimplemented,
        429 | 502 | 503 | 504 => ErrorCode::Unavailable,
        _ => ErrorCode::Unknown,
    }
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
