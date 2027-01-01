//! The connections to the programs of the neighbours.

use std::{error::Error, fmt, io, iter, time::Duration};

use axum::body::Bytes;
use connectrpc::{
    ConnectError,
    client::{BoxFuture, ClientBody, ClientTransport},
};
use http::{Request, Response, Uri, uri::Scheme};
use http_body_util::{BodyExt as _, combinators::UnsyncBoxBody};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder, MaybeHttpsStream};
use hyper_util::{
    client::legacy::{self, Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use rustls::crypto::aws_lc_rs;
use tokio::net::TcpStream;
use tower::{ServiceExt as _, timeout::Timeout, util::BoxCloneSyncService};

pub(crate) type Broken = Box<dyn Error + Send + Sync>;
pub(crate) type Body = UnsyncBoxBody<Bytes, Broken>;

/// Over TLS or without it.
type Connector = BoxCloneSyncService<Uri, MaybeHttpsStream<TokioIo<TcpStream>>, Broken>;

/// How long it may take until somebody answers at the address, and until there is a connection, with
/// the TLS of it. Whoever calls waits for longer, and would else hear only that their time is over.
const TO_REACH: Duration = Duration::from_secs(5);
const TO_CONNECT: Duration = Duration::from_secs(10);

/// Those to the program at one address. They are kept for the next calls.
#[derive(Clone)]
pub(crate) struct Connections(Client<Connector, ClientBody>);

impl Connections {
    /// It is HTTP/1.1, with TLS and without: each call has a connection of its own, and none waits
    /// for the others.
    ///
    /// # Errors
    ///
    /// When it needs TLS, and the system has no certificates that it takes for good.
    pub(crate) fn to(address: &Uri) -> io::Result<Self> {
        let mut plain = HttpConnector::new();
        plain.set_nodelay(true);
        plain.set_connect_timeout(Some(TO_REACH));
        let connector = if address.scheme() == Some(&Scheme::HTTPS) {
            plain.enforce_http(false);
            in_time(over_tls(plain)?)
        } else {
            in_time(plain.map_response(MaybeHttpsStream::Http))
        };
        let mut client = Client::builder(TokioExecutor::new());
        Ok(Self(client.timer(TokioTimer::new()).build(connector)))
    }
}

/// Which certificates are good the system says: on Linux by its list, and elsewhere by its functions.
fn over_tls(plain: HttpConnector) -> io::Result<HttpsConnector<HttpConnector>> {
    let builder = HttpsConnectorBuilder::new()
        .with_provider_and_platform_verifier(aws_lc_rs::default_provider())?;
    Ok(builder.https_only().enable_http1().wrap_connector(plain))
}

/// Finds the address, connects and agrees on the TLS, all in a time of its own.
fn in_time<Connects>(connects: Connects) -> Connector
where
    Connects: tower::Service<Uri, Response = MaybeHttpsStream<TokioIo<TcpStream>>>
        + Clone
        + Send
        + Sync
        + 'static,
    Connects::Error: Into<Broken>,
    Connects::Future: Send,
{
    BoxCloneSyncService::new(Timeout::new(connects, TO_CONNECT))
}

impl ClientTransport for Connections {
    type ResponseBody = Body;
    type Error = ConnectError;

    fn send(
        &self,
        request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Body>, ConnectError>> {
        // All but what may be a secret.
        let at = request.uri().authority();
        let at = at.and_then(|at| at.as_str().rsplit('@').next());
        let at = at.unwrap_or_default().to_owned();
        let answer = self.0.request(request);
        Box::pin(async move {
            let answer = answer.await.map_err(|why| {
                let error = Unreached { at, why };
                ConnectError::unavailable_from_transport("The neighbour does not answer", error)
            })?;
            Ok(answer.map(|body| body.map_err(Into::into).boxed_unsync()))
        })
    }
}

/// A neighbour that could not be asked.
#[derive(Debug)]
struct Unreached {
    at: String,
    why: legacy::Error,
}

impl Error for Unreached {}

/// Of the neighbour itself nothing stands in it but the names in its certificate.
impl fmt::Display for Unreached {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(text, "{}", self.why)?;
        iter::successors(self.why.source(), |&one| one.source())
            .try_for_each(|one| write!(text, ": {one}"))
    }
}

/// Where the neighbour is that could not be asked, and why, for the log.
pub(crate) fn unreached(error: &ConnectError) -> Option<(&str, String)> {
    let unreached: &Unreached = error.source()?.downcast_ref()?;
    Some((&unreached.at, unreached.to_string()))
}
