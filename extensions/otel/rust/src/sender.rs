//! What brings a message to the collector.

use std::time::Duration;

use connectrpc::async_trait;
use http::{Request, Response, header::CONTENT_TYPE};
use opentelemetry_http::{Bytes, HttpClient, HttpError};
use reqwest::{Client, redirect::Policy};
use tokio::runtime;

/// The most that is read of an answer. It says little more than that all is well.
const LONGEST_ANSWER: usize = 64 * 1024;

/// It goes to the address that the program has named, and nowhere else: not by a proxy that a
/// variable of the environment names, and not where an answer sends it.
#[derive(Clone, Debug)]
pub(crate) struct Sender(Client);

impl Sender {
    pub(crate) fn new(to_wait: Duration) -> Result<Self, String> {
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(to_wait)
            // A connection does not outlive the runtime in which it was made.
            .pool_max_idle_per_host(0)
            .build();
        client.map(Self).map_err(|error| error.to_string())
    }

    async fn send(&self, message: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let (parts, body) = message.into_parts();
        let call = self.0.post(parts.uri.to_string()).body(body);
        // The variable OTEL_EXPORTER_OTLP_HEADERS adds some to those of the message, and replaces this.
        let call = call.header(CONTENT_TYPE, "application/x-protobuf");
        let mut answer = call.send().await?;
        let mut said = Vec::new();
        while let Some(part) = answer.chunk().await? {
            if said.len() + part.len() > LONGEST_ANSWER {
                break;
            }
            said.extend_from_slice(&part);
        }
        // The headers say when it may be sent again.
        let (status, headers) = (answer.status(), std::mem::take(answer.headers_mut()));
        let mut answer = Response::new(said.into());
        (*answer.status_mut(), *answer.headers_mut()) = (status, headers);
        Ok(answer)
    }
}

#[async_trait]
impl HttpClient for Sender {
    /// The SDK calls it in a thread of its own that has no runtime and nothing else to do.
    async fn send_bytes(&self, message: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let runtime = runtime::Builder::new_current_thread().enable_all().build();
        runtime?.block_on(self.send(message))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::pin,
        task::{Context, Poll, Waker},
        time::Duration,
    };

    use axum::{Router, response::Redirect};
    use http::Request;
    use opentelemetry_http::{Bytes, HttpClient as _};
    use tokio::{net::TcpListener, task::spawn_blocking};

    use super::Sender;
    use crate::test_support::Collector;

    /// The program has named one address, and says to whoever reads it that it calls no other.
    #[tokio::test]
    async fn an_answer_sends_it_nowhere_else() {
        let elsewhere = Collector::start().await;
        let to = elsewhere.address.to_string();
        let sends_on = Router::new().fallback(async move || Redirect::temporary(&to));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, sends_on).await });
        // The SDK calls it so too: in a thread that may wait, and it is done at once.
        let sent = spawn_blocking(move || {
            let sender = Sender::new(Duration::from_secs(5)).unwrap();
            let message = Request::post(address).body(Bytes::new()).unwrap();
            let answer = pin!(sender.send_bytes(message));
            let Poll::Ready(answer) = answer.poll(&mut Context::from_waker(Waker::noop())) else {
                panic!("it waits for something");
            };
            answer.unwrap().status()
        });
        assert_eq!(sent.await.unwrap(), 307);
        assert_eq!(elsewhere.asked(), 0);
    }
}
