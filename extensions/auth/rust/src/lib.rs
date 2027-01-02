//! The authentication: who calls. Each call brings a token of OAuth 2 that an issuer of `OpenID`
//! Connect has given out, and it is checked here, in every program that a call goes through. An
//! agent learns from the document of RFC 9728 where to get one. A call to a neighbour takes the
//! token along, so the neighbour sees the same caller.
//!
//! The extension carries out one option, `(unisono.auth.v1.callers)`: every method says with it
//! whom it lets in.

mod issuer;
mod keys;
mod own;
#[cfg(any(test, feature = "test_support"))]
pub mod test_support;
mod token;

use std::{fmt, sync::Arc};

use axum::{Json, Router, routing::get};
use buffa::Enumeration as _;
use connectrpc::{ConnectError, Interceptor, RequestContext, RequestHead, async_trait};
use http::{
    Extensions, HeaderMap, HeaderValue, Uri,
    header::{AUTHORIZATION, WWW_AUTHENTICATE},
};
use serde_json::{Map, Value, json};
use tracing::info;
use unisono::{Extension, Follow, Method, Open, Outgoing};
use unisono_question::whole;

use crate::{
    generated::{__buffa::ext::CALLERS, Callers},
    token::{Refusal, Tokens},
};

pub use crate::own::{NoToken, OwnToken};

#[allow(
    warnings,
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
mod generated {
    include!("generated/unisono.auth.v1.rs");
}

/// Which tokens are good. More settings may come, so it is made with [`Settings::new`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Settings {
    /// Who issues the tokens, exactly as the tokens name it.
    pub issuer: String,
    /// For whom a token has to be meant.
    pub audience: String,
    /// The whole address under which agents reach MCP: `https://library.example/mcp`.
    pub mcp_address: Uri,
    /// Where the public keys of the issuer are read. Without it the issuer is asked, as `OpenID`
    /// Connect Discovery has it.
    pub keys: Option<String>,
}

impl Settings {
    /// What every program has to say.
    #[must_use]
    pub fn new(issuer: impl Into<String>, audience: impl Into<String>, mcp_address: Uri) -> Self {
        Self {
            issuer: issuer.into(),
            audience: audience.into(),
            mcp_address,
            keys: None,
        }
    }
}

/// Who calls, as a valid token says it. Two are equal when their tokens say the same of everything.
#[derive(Clone, Eq, PartialEq)]
pub struct Caller {
    /// By what the issuer knows them: `sub`.
    pub id: String,
    /// The program that they use: `azp` or `client_id`.
    pub client: Option<String>,
    /// Everything that the token says.
    pub claims: Arc<Map<String, Value>>,
}

/// The token with which they have come, for the calls that are made in their name. No component can
/// lay hands on it: none can call in that name when it does not answer them.
#[derive(Clone)]
pub(crate) struct Brought(pub(crate) HeaderValue);

impl Caller {
    /// Who has made the call, for a method whose contract lets no stranger in.
    ///
    /// # Errors
    ///
    /// When nobody is known: the contract lets strangers in after all.
    pub fn of(call: &RequestContext) -> Result<&Self, ConnectError> {
        let caller = call.extensions().get();
        caller.ok_or_else(|| ConnectError::internal("The method does not know who calls."))
    }
}

impl fmt::Debug for Caller {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The claims may hold what no log may.
        formatter
            .debug_struct("Caller")
            .field("id", &self.id)
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

/// The extension.
#[derive(Debug)]
pub struct Auth {
    tokens: Tokens,
    /// The address of the document that tells an agent where to sign in, and the document.
    metadata: (String, Value),
    /// What a caller without a token is told, and one whose token is not good.
    challenges: (HeaderValue, HeaderValue),
}

/// The settings cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// The client for the issuer cannot be made. It checks certificates as the system does, so
    /// this is also what comes where the system has none, such as in a bare image of a container.
    #[error("The client for the issuer: {}", whole(.0))]
    Client(#[from] reqwest::Error),
    /// The address of MCP is none.
    #[error("The address of MCP looks like https://library.example/mcp, and this is {0}")]
    Address(Uri),
}

impl Auth {
    /// Takes tokens as the settings say. The keys of the issuer are read when the first one
    /// comes, so the issuer need not be there yet.
    ///
    /// # Errors
    ///
    /// When the settings cannot be used.
    pub fn new(settings: &Settings) -> Result<Self, SettingsError> {
        let no_address = || SettingsError::Address(settings.mcp_address.clone());
        let (program, path) = parts(&settings.mcp_address).ok_or_else(no_address)?;
        let document = json!({
            "resource": format!("{program}{path}"),
            "authorization_servers": [settings.issuer],
            "bearer_methods_supported": ["header"],
        });
        // RFC 9728 puts it between the host and the path.
        let address = format!("/.well-known/oauth-protected-resource{path}");
        // It says how to sign in and not what exactly was wrong; that is in the log.
        let challenge = |error: &str| {
            let says = format!(r#"Bearer {error}resource_metadata="{program}{address}""#);
            HeaderValue::from_str(&says).map_err(|_| no_address())
        };
        Ok(Self {
            tokens: Tokens::new(settings)?,
            challenges: (challenge("")?, challenge(r#"error="invalid_token", "#)?),
            metadata: (address, document),
        })
    }

    /// The one address that the extension needs, that of the document of RFC 9728: for MCP at `/mcp`
    /// it is `/.well-known/oauth-protected-resource/mcp`. The program opens it itself:
    /// `routes.merge(auth.metadata())`.
    pub fn metadata(&self) -> Router {
        let (address, document) = self.metadata.clone();
        Router::new().route(&address, get(async move || Json(document.clone())))
    }

    fn refuse(&self, refusal: &Refusal) -> ConnectError {
        // As a text and not with `%`: then a line break in it stays inside of the line.
        info!(why = refusal.to_string(), "refused");
        let challenge = match refusal {
            Refusal::Unavailable => {
                return ConnectError::unavailable(
                    "Nobody can say now whether the access token is valid, so nothing was done. \
                     Try again later.",
                );
            }
            Refusal::NoToken => &self.challenges.0,
            Refusal::Invalid(_) => &self.challenges.1,
        };
        let text = "The call needs a valid access token. Sign in and repeat it.";
        let mut error = ConnectError::unauthenticated(text);
        let headers = error.response_headers_mut();
        headers.insert(WWW_AUTHENTICATE, challenge.clone());
        error
    }
}

/// The program and the path in an address such as `https://library.example/mcp`.
fn parts(address: &Uri) -> Option<(String, &str)> {
    let (scheme, host) = (address.scheme_str()?, address.authority()?);
    let path = address.path().trim_end_matches('/');
    let is_plain = |one: u8| one.is_ascii_alphanumeric() || b"-._~/".contains(&one);
    let is_address = matches!(scheme, "https" | "http")
        && !host.host().is_empty()
        && !host.as_str().contains('@')
        && address.query().is_none()
        && path.bytes().all(is_plain)
        && !path
            .split('/')
            .skip(1)
            .any(|name| matches!(name, "" | "." | ".."));
    is_address.then(|| (format!("{scheme}://{host}"), path))
}

fn callers(method: &Method) -> Callers {
    let said = method.option(&CALLERS).and_then(Callers::from_i32);
    said.unwrap_or(Callers::CALLERS_UNSPECIFIED)
}

#[async_trait]
impl Extension for Auth {
    fn options(&self) -> &'static [&'static str] {
        &["unisono.auth.v1.callers"]
    }

    fn check(&self, method: &Method) -> Result<(), String> {
        if callers(method) == Callers::CALLERS_UNSPECIFIED {
            return Err("it does not say who may call it: (unisono.auth.v1.callers)".to_owned());
        }
        Ok(())
    }

    fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
        let own = call.answered.get::<OwnToken>()?;
        Some(Box::new(own.goes_out()))
    }

    async fn send(
        &self,
        answered: &Extensions,
        headers: &mut HeaderMap,
    ) -> Result<(), ConnectError> {
        if let Some(own) = answered.get::<OwnToken>() {
            headers.insert(AUTHORIZATION, own.get().await?);
        } else if let Some(Brought(token)) = answered.get() {
            headers.insert(AUTHORIZATION, token.clone());
        }
        Ok(())
    }
}

#[async_trait]
impl Interceptor for Auth {
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        let lets_strangers_in = |method: &Arc<Method>| callers(method) == Callers::CALLERS_ANYONE;
        let known = head.extensions();
        let is_open = match (known.get::<Arc<Method>>(), known.get::<Open>()) {
            (Some(method), _) => lets_strangers_in(method),
            // When a program has nothing for strangers, they do not learn either what tools there
            // are, and an agent signs in at the beginning.
            (None, Some(Open(methods))) => methods.iter().any(lets_strangers_in),
            (None, None) => false,
        };
        match self.tokens.check(head.headers()).await {
            Ok((caller, brought)) => {
                let known = head.extensions_mut();
                known.insert(caller);
                known.insert(brought);
                Ok(())
            }
            Err(Refusal::NoToken) if is_open => Ok(()),
            Err(refusal) => Err(self.refuse(&refusal)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As RFC 9728 has it. A gateway may have several programs behind one host.
    #[test]
    fn an_agent_finds_the_document_by_the_address_of_mcp() {
        const DOCUMENT: &str = "/.well-known/oauth-protected-resource";
        for (address, program, path) in [
            ("https://library.test/mcp", "https://library.test", "/mcp"),
            ("https://library.test/mcp/", "https://library.test", "/mcp"),
            (
                "http://127.0.0.1:8080/mcp/books",
                "http://127.0.0.1:8080",
                "/mcp/books",
            ),
            ("https://mcp.library.test", "https://mcp.library.test", ""),
        ] {
            let settings =
                Settings::new("https://issuer.test", "library", address.parse().unwrap());
            let auth = Auth::new(&settings).unwrap();
            let (at, document) = &auth.metadata;
            assert_eq!(*at, format!("{DOCUMENT}{path}"), "{address}");
            assert_eq!(
                document["resource"],
                format!("{program}{path}"),
                "{address}"
            );
            let says = format!(r#"Bearer resource_metadata="{program}{DOCUMENT}{path}""#);
            assert_eq!(auth.challenges.0, says, "{address}");
            // It gives no routes that axum does not take.
            let _ = auth.metadata();
        }
    }

    #[test]
    fn what_is_no_address_of_mcp_is_refused() {
        for wrong in [
            "/mcp",
            "library.test",
            "ftp://library.test/mcp",
            "https://:443/mcp",
            "https://somebody@library.test/mcp",
            "https://library.test/{mcp}",
            "https://library.test/a/../mcp",
            "https://library.test/./mcp",
            "https://library.test//mcp",
            "https://library.test/mcp?of=books",
        ] {
            let address = wrong.parse().expect(wrong);
            let settings = Settings::new("https://issuer.test", "library", address);
            let refused = Auth::new(&settings).unwrap_err();
            assert!(matches!(refused, SettingsError::Address(_)), "{wrong}");
        }
    }

    #[test]
    fn a_client_that_cannot_be_made_says_why() {
        // Such as where the system has no certificates. This one fails on every system.
        let error = reqwest::Client::builder().user_agent("\n").build();
        let said = SettingsError::from(error.unwrap_err()).to_string();
        assert!(said.contains("header value"), "{said}");
    }
}
