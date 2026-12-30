//! The way to the issuer of the tokens, and what it says of itself.
//!
//! Each question to it is a step in the chain of the call that asks, and so is the wait for the question
//! of another call. A step is a span with the field `otel.kind`: who does not send steps anywhere needs
//! nothing for it.

use std::{error::Error, iter, sync::Arc, time::Duration};

use reqwest::{RequestBuilder, Response};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tracing::{Instrument as _, field::Empty, info_span};

/// What an error says, with all that has led to it. By itself one of reqwest only says at what it
/// failed, and not that a certificate was not good.
pub(crate) fn whole(error: &(dyn Error + 'static)) -> String {
    let causes = iter::successors(Some(error), |&error| error.source());
    let texts: Vec<_> = causes.map(ToString::to_string).collect();
    texts.join(": ")
}

/// A client that asks the issuer.
pub(crate) fn client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        // Else an answer could send the secret of the program anywhere.
        .redirect(reqwest::redirect::Policy::none())
        // Else the environment could name one, and it would choose who signs in.
        .no_proxy()
        .build()
}

/// Where the issuer has something.
#[derive(Clone, Debug)]
pub(crate) enum Address {
    At(String),
    /// In the document in which this issuer describes itself.
    SaidBy(String),
}

/// The document of `OpenID` Connect Discovery, as far as it is needed here.
#[derive(Deserialize)]
pub(crate) struct Described {
    issuer: String,
    /// Its public keys.
    pub(crate) jwks_uri: Option<String>,
    /// Where it gives out tokens.
    pub(crate) token_endpoint: Option<String>,
    /// How a program that asks for one may prove who it is.
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

impl Described {
    /// The address that it has by this name.
    fn names(
        &self,
        name: &'static str,
        of: fn(&Self) -> Option<&String>,
    ) -> Result<String, Unread> {
        let address = of(self).ok_or(Unread::NoAddress(name))?;
        // Else whoever sits in between could change the keys, or read the secret of a program.
        if is_secure(&self.issuer) && !is_secure(address) {
            return Err(Unread::NotSecure(address.clone()));
        }
        Ok(address.clone())
    }

    /// Whether the secret of a program may stand in its message. If the issuer does not say how it takes
    /// one, it has to stand in the header: RFC 8414 has it so.
    pub(crate) fn takes_the_secret_in_the_message(&self) -> bool {
        let ways = self.token_endpoint_auth_methods_supported.as_ref();
        ways.is_some_and(|ways| ways.iter().any(|way| way == "client_secret_post"))
    }
}

/// Why something was not learned from the issuer.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Unread {
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("the document of the issuer is that of another one, {0}")]
    AnotherIssuer(String),
    #[error("the document of the issuer has no such address: {0}")]
    NoAddress(&'static str),
    #[error("the issuer is at https://, and what its document names is not: {0}")]
    NotSecure(String),
}

impl Address {
    /// The address itself, and the document when it was read for it. What the document calls the address
    /// is for whoever mends it.
    pub(crate) async fn find(
        &self,
        http: &reqwest::Client,
        name: &'static str,
        of: fn(&Described) -> Option<&String>,
    ) -> Result<(String, Option<Described>), Unread> {
        let issuer = match self {
            Self::At(address) => return Ok((address.clone(), None)),
            Self::SaidBy(issuer) => issuer,
        };
        let base = issuer.trim_end_matches('/');
        let document = format!("{base}/.well-known/openid-configuration");
        let described: Described = read_from(http, &document).await?;
        if described.issuer != *issuer {
            return Err(Unread::AnotherIssuer(described.issuer));
        }
        let address = described.names(name, of)?;
        Ok((address, Some(described)))
    }
}

fn is_secure(address: &str) -> bool {
    let scheme = address.split_once("://").map(|(scheme, _)| scheme);
    scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("https"))
}

pub(crate) async fn read_from<Said: DeserializeOwned>(
    http: &reqwest::Client,
    address: &str,
) -> Result<Said, reqwest::Error> {
    let read = async |answer: Response| answer.error_for_status()?.json().await;
    ask(http.get(address), read).await
}

/// Asks the issuer and reads its answer, as one step. The step says where the question went and how it
/// ended, and nothing of what either side has said: neither a name with a password in the address, nor
/// what stands there behind the `?`. Nor does the error, which comes into the log.
pub(crate) async fn ask<Said>(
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

/// The turn to ask the issuer. While another call asks, the wait for its answer is a step of this one:
/// else nobody could see what it waited for.
pub(crate) async fn turn<Kept>(of: &Arc<Mutex<Kept>>) -> OwnedMutexGuard<Kept> {
    if let Ok(turn) = Arc::clone(of).try_lock_owned() {
        return turn;
    }
    let step = info_span!(
        "wait",
        otel.name = "wait for the issuer",
        otel.kind = "internal"
    );
    Arc::clone(of).lock_owned().instrument(step).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_secure_issuer_names_is_secure_too() {
        let described = |issuer: &str, address: &str| Described {
            issuer: issuer.to_owned(),
            jwks_uri: Some(address.to_owned()),
            token_endpoint: None,
            token_endpoint_auth_methods_supported: None,
        };
        for (issuer, address, is_taken) in [
            ("https://issuer.test", "https://issuer.test/keys", true),
            ("https://issuer.test", "HTTPS://keys.test", true),
            ("https://issuer.test", "http://issuer.test/keys", false),
            ("HTTPS://issuer.test", "http://issuer.test/keys", false),
            ("https://issuer.test", "/keys", false),
            ("http://issuer.test", "http://issuer.test/keys", true),
            ("http://issuer.test", "https://issuer.test/keys", true),
        ] {
            let named = described(issuer, address).names("jwks_uri", |said| said.jwks_uri.as_ref());
            assert_eq!(named.is_ok(), is_taken, "{issuer}, {address}: {named:?}");
        }
    }
}
