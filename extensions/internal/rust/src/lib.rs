//! How the extensions of unisono ask a service that others run over HTTP: whom they ask, for how long,
//! and what of it the chain of calls and the log get to know. An application needs nothing of it.
//!
//! Each question is a step in the chain of the call that asks. A step is a span with the field
//! `otel.kind`: who does not send steps anywhere needs nothing for it.

use std::{error::Error, iter, time::Duration};

use reqwest::{RequestBuilder, Response};
use tracing::{Instrument as _, field::Empty, info_span};

/// What an error says, with all that has led to it. By itself one of reqwest only says at what it
/// failed, and not that a certificate was not good.
#[must_use]
pub fn whole(error: &(dyn Error + 'static)) -> String {
    let causes = iter::successors(Some(error), |&error| error.source());
    let texts: Vec<_> = causes.map(ToString::to_string).collect();
    texts.join(": ")
}

/// How long an answer may take. Then there is none.
pub const LONGEST: Duration = Duration::from_secs(3);

/// A client that asks a service on which it depends who may do what: the issuer of the tokens, or
/// whoever decides.
///
/// # Errors
///
/// When it cannot be made, such as where the system has no certificates.
pub fn client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(LONGEST)
        // Else an answer could send the secret of the program anywhere.
        .redirect(reqwest::redirect::Policy::none())
        // Else the environment could name one, and it would choose who signs in.
        .no_proxy()
        .build()
}

/// Asks and reads the answer, as one step. The step says where the question went and how it
/// ended, and nothing of what either side has said: neither a name with a password in the address, nor
/// what stands there behind the `?`. Nor does the error, which comes into the log.
///
/// # Errors
///
/// When the question cannot be sent, when no answer comes, and what `read` gives.
pub async fn ask<Said>(
    question: RequestBuilder,
    read: impl AsyncFnOnce(Response) -> Result<Said, reqwest::Error>,
) -> Result<Said, reqwest::Error> {
    let (http, question) = question.build_split();
    let question = question?;
    let (verb, url) = (question.method().as_str(), question.url());
    let step = info_span!(
        "question",
        otel.name = format!("{verb} {}", url.path()),
        otel.kind = "client",
        otel.status_code = Empty,
        http.request.method = verb,
        http.response.status_code = Empty,
        server.address = url.host_str(),
        server.port = url.port_or_known_default(),
        error.type = Empty,
    );
    let mut status = None;
    let said = async {
        let answer = http.execute(question).await?;
        status = Some(answer.status());
        read(answer).await
    };
    let said = said.instrument(step.clone()).await;
    if let Some(status) = status {
        step.record("http.response.status_code", status.as_u16());
    }
    let refused = status.filter(|status| status.is_client_error() || status.is_server_error());
    let why = match (&refused, &said) {
        (Some(status), _) => Some(status.as_str()),
        (None, Err(error)) if error.is_timeout() => Some("timeout"),
        (None, Err(error)) if error.is_connect() => Some("connect"),
        (None, Err(_)) => Some("_OTHER"),
        (None, Ok(_)) => None,
    };
    if let Some(why) = why {
        step.record("error.type", why);
        step.record("otel.status_code", "ERROR");
    }
    said.map_err(|mut error| {
        // The name and the password reqwest has taken out itself.
        if let Some(address) = error.url_mut() {
            address.set_query(None);
            address.set_fragment(None);
        }
        error
    })
}

/// So much of an answer is read: a decision is one word.
const MOST: usize = 1 << 20;

/// What an answer says, as far as it is read.
///
/// # Errors
///
/// When it breaks off.
pub async fn most_of(mut answer: Response) -> Result<Vec<u8>, reqwest::Error> {
    let mut said = Vec::new();
    while let Some(more) = answer.chunk().await? {
        let room = MOST.saturating_sub(said.len());
        said.extend(more.iter().take(room));
        if more.len() > room {
            break;
        }
    }
    Ok(said)
}
