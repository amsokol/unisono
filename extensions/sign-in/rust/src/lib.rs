//! Who calls. Each call brings a token of OAuth 2 that an issuer of `OpenID` Connect has given
//! out, and it is checked here, in every program that a call goes through. An agent learns from
//! the document of RFC 9728 where to get one. A call to a neighbour takes the token along, so
//! the neighbour sees the same caller.
//!
//! The mark is Smithy's own, `@httpBearerAuth`, and `@optionalAuth` lets a stranger in. The
//! errors stand in `sign-in.v1.smithy`.

mod keys;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod token;

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use async_trait::async_trait;
use axum::{
    Json, Router,
    http::{
        HeaderValue, StatusCode,
        header::{AUTHORIZATION, WWW_AUTHENTICATE},
    },
    response::{IntoResponse as _, Response},
    routing::get,
};
use serde_json::{Map, Value, json};
use tracing::info;
use unisono::{
    Answer, Extension, MCP, Next, NextSent, Operation, Problem, Received, Sent, Unavailable, known,
};

use crate::token::{Refusal, Tokens};

/// The name of `@httpBearerAuth` in the document of a contract.
const TOKEN: &str = "smithy.api.httpBearerAuth";

/// No valid token came with the call.
const SIGN_IN_NEEDED: Problem = Problem::new(
    StatusCode::UNAUTHORIZED,
    "SIGN_IN_NEEDED",
    "The call needs a valid access token. Sign in and repeat it.",
);

/// Tokens cannot be checked now.
const SIGN_IN_UNAVAILABLE: Problem = Problem::new(
    StatusCode::SERVICE_UNAVAILABLE,
    "SIGN_IN_UNAVAILABLE",
    "Nobody can say now whether the access token is valid, so nothing was done. Try again later.",
);

/// Which tokens are good.
#[derive(Clone, Debug)]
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

/// The logic asks who calls, and nobody is known.
#[derive(Clone, Copy, Debug, thiserror::Error)]
#[error("nobody has signed in for this call")]
pub struct NobodySignedIn;

impl Caller {
    /// Who makes the call that is answered now. Nobody when a stranger may make it and does.
    #[must_use]
    pub fn current() -> Option<Self> {
        known()
    }

    /// Who made the call that is being answered, for an operation whose contract lets no
    /// stranger in.
    ///
    /// # Errors
    ///
    /// When nobody is known: the contract lets strangers in after all, or this is no call.
    pub fn signed_in() -> Result<Self, NobodySignedIn> {
        Self::current().ok_or(NobodySignedIn)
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
    /// Whether an operation lets no stranger in. Then a stranger does not learn either what
    /// tools there are, and an agent signs in at the beginning.
    is_needed: AtomicBool,
    /// The address of the document that tells an agent where to sign in, and the document.
    metadata: (String, Value),
    /// What a caller without a token is told, and one whose token is not good.
    challenges: (HeaderValue, HeaderValue),
}

/// The settings cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    /// The client for the issuer cannot be made.
    #[error("the client for the issuer: {0}")]
    Client(#[from] reqwest::Error),
    /// The address of callers cannot stand in a header.
    #[error("the public address cannot stand in a header: {0}")]
    Address(#[from] axum::http::header::InvalidHeaderValue),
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
            "resource": format!("{public}{MCP}"),
            "authorization_servers": [settings.issuer],
            "bearer_methods_supported": ["header"],
        });
        let address = format!("/.well-known/oauth-protected-resource{MCP}");
        // It says how to sign in and not what exactly was wrong; that is in the log.
        let challenge = |error: &str| {
            HeaderValue::from_str(&format!(
                r#"Bearer {error}resource_metadata="{public}{address}""#
            ))
        };
        Ok(Self {
            tokens: Tokens::new(settings)?,
            is_needed: AtomicBool::new(false),
            challenges: (challenge("")?, challenge(r#"error="invalid_token", "#)?),
            metadata: (address, document),
        })
    }

    fn refuse(&self, refusal: &Refusal) -> Response {
        // As a text and not with `%`: then a line break in it stays inside of the line.
        info!(why = refusal.to_string(), "refused");
        let challenge = match refusal {
            Refusal::Unavailable => return SIGN_IN_UNAVAILABLE.into_response(),
            Refusal::NoToken => &self.challenges.0,
            Refusal::Invalid(_) => &self.challenges.1,
        };
        let mut response = SIGN_IN_NEEDED.into_response();
        let headers = response.headers_mut();
        headers.insert(WWW_AUTHENTICATE, challenge.clone());
        response
    }
}

/// Whether the contract lets a stranger call the operation.
fn is_open(operation: &Operation) -> bool {
    operation.sign_in.is_empty() || operation.sign_in.iter().any(Vec::is_empty)
}

#[async_trait]
impl Extension for SignIn {
    fn marks(&self) -> &'static [&'static str] {
        &[TOKEN]
    }

    fn read(&self, operation: &Operation) -> Result<(), String> {
        if !is_open(operation) {
            self.is_needed.store(true, Relaxed);
        }
        let other = |ways: &Vec<String>| ways.len() > 1;
        if operation.sign_in.iter().any(other) {
            return Err("it asks for two ways to sign in at once".to_owned());
        }
        Ok(())
    }

    fn routes(&self) -> Router {
        let (address, document) = self.metadata.clone();
        Router::new().route(&address, get(async move || Json(document.clone())))
    }

    async fn received(&self, call: &mut Received, next: Next<'_>) -> Response {
        let is_open = match &call.operation {
            Some(operation) => is_open(operation),
            None => !self.is_needed.load(Relaxed),
        };
        match self.tokens.check(&call.headers).await {
            Ok(caller) => {
                call.known.insert(caller);
            }
            Err(Refusal::NoToken) if is_open => {}
            Err(refusal) => return self.refuse(&refusal),
        }
        next.run(call).await
    }

    async fn sent(&self, call: &mut Sent, next: NextSent<'_>) -> Result<Answer, Unavailable> {
        if let Some(caller) = call.known.get::<Caller>() {
            call.headers.insert(AUTHORIZATION, caller.token.clone());
        }
        next.run(call).await
    }
}
