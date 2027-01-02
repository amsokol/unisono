//! The connections to the programs of the neighbours.

use std::{error::Error, fmt, io, iter, net::SocketAddr, sync::Arc, time::Duration};

use axum::body::Bytes;
use connectrpc::{
    ConnectError, SharedSource,
    client::{BoxFuture, ClientBody, ClientTransport, Http2Connection, SharedHttp2Connection},
};
use http::{Request, Response, Uri, uri::Scheme};
use http_body_util::{BodyExt as _, combinators::UnsyncBoxBody};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder, MaybeHttpsStream};
use hyper_util::{
    client::legacy::{
        self, Client,
        connect::{HttpConnector, dns::GaiResolver},
    },
    rt::{TokioExecutor, TokioIo, TokioTimer},
};
use rustls::crypto::aws_lc_rs;
use tokio::net::TcpStream;
use tower::{ServiceExt as _, service_fn, timeout::Timeout, util::BoxCloneSyncService};

pub(crate) type Broken = Box<dyn Error + Send + Sync>;
pub(crate) type Body = UnsyncBoxBody<Bytes, Broken>;

/// Over TLS or without it.
type Connector = BoxCloneSyncService<Uri, MaybeHttpsStream<TokioIo<TcpStream>>, Broken>;

/// The version of HTTP.
#[derive(Clone, Copy)]
pub(crate) enum Http {
    One,
    Two,
}

/// How long it may take until somebody answers at the address, and until there is a connection, with
/// the TLS of it. Whoever calls waits for longer, and would else hear only that their time is over.
const TO_REACH: Duration = Duration::from_secs(5);
const TO_CONNECT: Duration = Duration::from_secs(10);

/// The most bytes of headers that a neighbour may send over HTTP/2. Over gRPC an error stands there as a
/// whole, twice, and hyper usually takes 16 KiB. Each header counts for 32 bytes more than it has, so
/// there are never more of them than a `HeaderMap` holds, which would else panic.
const LARGEST_HEAD: u32 = 256 * 1024;

/// Those to the program at one address, or to one of the programs that have its name. They are kept for the
/// next calls.
#[derive(Clone)]
pub(crate) enum Connections {
    /// Each call has a connection of its own, and none waits for the others.
    Each(Client<Connector, ClientBody>),
    /// All calls go over one. It is made for all who wait for it, and not for the first of them: that
    /// one may be given up meanwhile.
    Shared(SharedHttp2Connection),
}

impl Connections {
    /// Over this version, with TLS and without: nobody agrees on another one.
    ///
    /// # Errors
    ///
    /// When it needs TLS, and the system has no certificates that it takes for good.
    pub(crate) fn to(address: &Uri, version: Http, one: Option<SocketAddr>) -> io::Result<Self> {
        let mut plain = HttpConnector::new_with_resolver(service_fn(move |name| async move {
            match one {
                Some(one) => Ok(vec![one]),
                None => GaiResolver::new()
                    .oneshot(name)
                    .await
                    .map(Iterator::collect),
            }
            .map(Vec::into_iter)
        }));
        plain.set_nodelay(true);
        // Nobody else would notice that a neighbour who streams has gone without a word. After 25 seconds
        // the connection has broken, as one of HTTP/2 has.
        plain.set_keepalive(Some(Duration::from_secs(15)));
        plain.set_keepalive_interval(Some(Duration::from_secs(5)));
        plain.set_keepalive_retries(Some(2));
        plain.set_connect_timeout(Some(TO_REACH));
        let connector = if address.scheme() == Some(&Scheme::HTTPS) {
            plain.enforce_http(false);
            in_time(over_tls(plain, version)?.map_result(move |connection| {
                let connection = connection?;
                match version {
                    Http::Two if !speaks_http2(&connection) => {
                        Err(Broken::from("the neighbour does not speak HTTP/2"))
                    }
                    _ => Ok(connection),
                }
            }))
        } else {
            in_time(plain.map_response(MaybeHttpsStream::Http))
        };
        Ok(Self::by(connector, address, version))
    }

    fn by(connector: Connector, address: &Uri, version: Http) -> Self {
        if matches!(version, Http::One) {
            let mut client = Client::builder(TokioExecutor::new());
            return Self::Each(client.timer(TokioTimer::new()).build(connector));
        }
        // Of a connection that is gone without a word the calls on it would hear only after minutes.
        let connection = Http2Connection::builder()
            .no_establishment_timeout()
            .keep_alive_interval(Duration::from_secs(15))
            .keep_alive_timeout(Duration::from_secs(10))
            .h2_settings(|settings| {
                settings.max_header_list_size(LARGEST_HEAD);
            })
            .lazy_with_connector(connector, address.clone());
        // How many calls there are is for whoever calls to say.
        Self::Shared(connection.shared(usize::MAX))
    }
}

/// Whether the two have agreed on it. One that does not say what it speaks would else get HTTP/2 and
/// may not know it.
fn speaks_http2(connection: &MaybeHttpsStream<TokioIo<TcpStream>>) -> bool {
    match connection {
        MaybeHttpsStream::Http(_) => false,
        MaybeHttpsStream::Https(connection) => {
            connection.inner().get_ref().1.alpn_protocol() == Some(b"h2")
        }
    }
}

/// Which certificates are good the system says: on Linux by its list, and elsewhere by its functions.
fn over_tls<Finds>(
    plain: HttpConnector<Finds>,
    version: Http,
) -> io::Result<HttpsConnector<HttpConnector<Finds>>> {
    let builder = HttpsConnectorBuilder::new()
        .with_provider_and_platform_verifier(aws_lc_rs::default_provider())?
        .https_only();
    Ok(match version {
        Http::One => builder.enable_http1().wrap_connector(plain),
        Http::Two => builder.enable_http2().wrap_connector(plain),
    })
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
    BoxCloneSyncService::new(
        Timeout::new(connects, TO_CONNECT)
            .map_err(NoConnection)
            .map_err(Into::into),
    )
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
        let unreached = |why: SharedSource| {
            let error = Unreached { at, why };
            ConnectError::unavailable_from_transport("The neighbour does not answer", error)
        };
        let this = self.clone();
        Box::pin(async move {
            let answer = match this {
                Self::Each(client) => {
                    let answer = client.request(request).await;
                    answer.map_err(|why| unreached(Arc::new(why)))?
                }
                Self::Shared(connection) => {
                    let answer = connection.send(request).await;
                    answer.map_err(|error| match error.source_arc() {
                        Some(why) => unreached(why),
                        None => error,
                    })?
                }
            };
            Ok(answer.map(|body| body.map_err(Into::into).boxed_unsync()))
        })
    }
}

/// Marks that there was no connection at all.
#[derive(Debug, thiserror::Error)]
#[error("no connection")]
struct NoConnection(#[source] Broken);

/// A neighbour that could not be asked.
#[derive(Debug)]
struct Unreached {
    at: String,
    why: SharedSource,
}

impl Error for Unreached {}

/// Of the neighbour itself nothing stands in it but the names in its certificate.
impl fmt::Display for Unreached {
    fn fmt(&self, text: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why: &(dyn Error + 'static) = &*self.why;
        let causes = iter::successors(Some(why), |&one| one.source());
        let none = causes.clone().skip_while(|one| !one.is::<NoConnection>());
        let mut said: Vec<_> = none.map(ToString::to_string).collect();
        if said.is_empty() {
            // Over HTTP/2 a neighbour may say in words why it closes the connection. The first causes have
            // only those of hyper, and after them only the system is heard, and the code of HTTP/2.
            let of_hyper = if why.is::<legacy::Error>() { 2 } else { 1 };
            let words = causes.enumerate().filter_map(|(place, one)| {
                if let Some(error) = one.downcast_ref::<h2::Error>() {
                    let of_the_system = error.get_io().map(ToString::to_string);
                    return of_the_system.or_else(|| Some(error.reason()?.to_string()));
                }
                (place < of_hyper || one.is::<io::Error>()).then(|| one.to_string())
            });
            said.extend(words);
        }
        text.write_str(&said.join(": "))
    }
}

/// Where the neighbour is that could not be asked, and why, for the log.
pub(crate) fn unreached(error: &ConnectError) -> Option<(&str, String)> {
    let unreached: &Unreached = error.source()?.downcast_ref()?;
    Some((&unreached.at, unreached.to_string()))
}

#[cfg(test)]
mod tests {
    use std::{future::IntoFuture as _, net::Ipv4Addr};

    use connectrpc::client::full_body;
    use tokio::{net::TcpListener, task::JoinSet, time::sleep};

    use super::*;

    /// The one for whom the connection is being made may go before it is there.
    #[tokio::test]
    async fn a_call_that_is_given_up_takes_no_other_with_it() {
        for version in [Http::One, Http::Two] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let there = listener.local_addr().unwrap();
            let answers = axum::Router::new().fallback(|| async {});
            tokio::spawn(connectrpc::axum::serve(listener, answers).into_future());
            let slowly = service_fn(move |_| async move {
                sleep(Duration::from_millis(300)).await;
                let connection = TcpStream::connect(there).await;
                connection.map(|one| MaybeHttpsStream::Http(TokioIo::new(one)))
            });
            let address: Uri = format!("http://{there}").parse().unwrap();
            let connections = Connections::by(in_time(slowly), &address, version);
            let ask = || {
                let request = Request::post(&address).body(full_body(Bytes::new()));
                connections.send(request.unwrap())
            };
            let first = tokio::spawn(ask());
            sleep(Duration::from_millis(50)).await;
            let mut others: JoinSet<_> = (0..5).map(|_| ask()).collect();
            sleep(Duration::from_millis(50)).await;
            first.abort();
            while let Some(other) = others.join_next().await {
                assert_eq!(other.unwrap().unwrap().status(), 200);
            }
        }
    }
}
