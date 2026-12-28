//! Who calls. Each call brings a token of OAuth 2 that an issuer of `OpenID` Connect has given
//! out, and it is checked here, in every program that a call goes through. An agent learns from
//! the document of RFC 9728 where to get one. A call to a neighbour takes the token along, so
//! the neighbour sees the same caller.
//!
//! The extension carries out one option, `(unisono.signin.v1.callers)`: every method says with it
//! whom it lets in.

mod keys;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod token;

use std::{fmt, sync::Arc};

use axum::{Json, Router, routing::get};
use buffa::Enumeration as _;
use connectrpc::{ConnectError, Interceptor, RequestContext, RequestHead, async_trait};
use http::{
    Extensions, HeaderMap, HeaderValue,
    header::{AUTHORIZATION, InvalidHeaderValue, WWW_AUTHENTICATE},
};
use serde_json::{Map, Value, json};
use tracing::info;
use unisono::{Extension, Method, Open};

use crate::{
    generated::{__buffa::ext::CALLERS, Callers},
    keys::whole,
    token::{Refusal, Tokens},
};

#[allow(
    warnings,
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
mod generated {
    include!("generated/unisono.signin.v1.rs");
}

/// Which tokens are good. More settings may come, so it is made with [`Settings::new`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Settings {
    /// Who issues the tokens, exactly as the tokens name it.
    pub issuer: String,
    /// For whom a token has to be meant.
    pub audience: String,
    /// The address under which callers reach the program.
    pub public_address: String,
    /// Where the public keys of the issuer are read. Without it the issuer is asked, as `OpenID`
    /// Connect Discovery has it.
    pub keys: Option<String>,
}

impl Settings {
    /// What every program has to say.
    #[must_use]
    pub fn new(
        issuer: impl Into<String>,
        audience: impl Into<String>,
        public_address: impl Into<String>,
    ) -> Self {
        Self {
            issuer: issuer.into(),
            audience: audience.into(),
            public_address: public_address.into(),
            keys: None,
        }
    }
}

/// Who calls, as a valid token says it.
#[derive(Clone)]
pub struct Caller {
    /// By what the issuer knows them: `sub`.
    pub id: String,
    /// The program that they use: `azp` or `client_id`.
    pub client: Option<String>,
    /// Everything that the token says.
    pub claims: Arc<Map<String, Value>>,
    /// The token itself, for the calls that are made in their name.
    token: HeaderValue,
}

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
pub struct SignIn {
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
    /// The address of callers cannot stand in a header.
    #[error("The public address cannot stand in a header: {0}")]
    Address(#[from] InvalidHeaderValue),
}

impl SignIn {
    /// Takes tokens as the settings say. The keys of the issuer are read when the first one
    /// comes, so the issuer need not be there yet.
    ///
    /// # Errors
    ///
    /// When the settings cannot be used.
    pub fn new(settings: &Settings) -> Result<Self, SettingsError> {
        let public = settings.public_address.trim_end_matches('/');
        let document = json!({
            "resource": format!("{public}/mcp"),
            "authorization_servers": [settings.issuer],
            "bearer_methods_supported": ["header"],
        });
        let address = "/.well-known/oauth-protected-resource/mcp";
        // It says how to sign in and not what exactly was wrong; that is in the log.
        let challenge = |error: &str| {
            HeaderValue::from_str(&format!(
                r#"Bearer {error}resource_metadata="{public}{address}""#
            ))
        };
        Ok(Self {
            tokens: Tokens::new(settings)?,
            challenges: (challenge("")?, challenge(r#"error="invalid_token", "#)?),
            metadata: (address.to_owned(), document),
        })
    }

    /// The one address that the extension needs: `/.well-known/oauth-protected-resource/mcp`, the
    /// document of RFC 9728. The program opens it itself: `routes.merge(sign_in.metadata())`.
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

fn callers(method: &Method) -> Callers {
    let said = method.option(&CALLERS).and_then(Callers::from_i32);
    said.unwrap_or(Callers::CALLERS_UNSPECIFIED)
}

impl Extension for SignIn {
    fn options(&self) -> &'static [&'static str] {
        &["unisono.signin.v1.callers"]
    }

    fn check(&self, method: &Method) -> Result<(), String> {
        if callers(method) == Callers::CALLERS_UNSPECIFIED {
            return Err("it does not say who may call it: (unisono.signin.v1.callers)".to_owned());
        }
        Ok(())
    }

    fn send(&self, answered: &Extensions, headers: &mut HeaderMap) {
        if let Some(caller) = answered.get::<Caller>() {
            headers.insert(AUTHORIZATION, caller.token.clone());
        }
    }
}

#[async_trait]
impl Interceptor for SignIn {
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
            Ok(caller) => {
                head.extensions_mut().insert(caller);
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

    #[test]
    fn a_client_that_cannot_be_made_says_why() {
        // Such as where the system has no certificates. This one fails on every system.
        let error = reqwest::Client::builder().user_agent("\n").build();
        let said = SettingsError::from(error.unwrap_err()).to_string();
        assert!(said.contains("header value"), "{said}");
    }
}
