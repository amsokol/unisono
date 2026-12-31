//! The check of a token.

use std::sync::Arc;

use http::{HeaderMap, HeaderValue, header::AUTHORIZATION};
use jsonwebtoken::{Algorithm, Validation, decode, decode_header, errors::ErrorKind};
use serde_json::{Map, Value};

use crate::{Brought, Caller, Settings, keys::KeySet};

/// Why a token is not taken.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Refusal {
    #[error("no token")]
    NoToken,
    #[error("the token is not valid: {0}")]
    Invalid(String),
    #[error("the keys of the issuer cannot be read")]
    Unavailable,
}

/// What is wrong with a token. The library quotes what it cannot read, and whoever sends a token
/// without being signed in must not write into the log, so only those of its texts are used that
/// say nothing of the token.
fn invalid(error: &jsonwebtoken::errors::Error) -> Refusal {
    Refusal::Invalid(match error.kind() {
        ErrorKind::ExpiredSignature
        | ErrorKind::ImmatureSignature
        | ErrorKind::InvalidAlgorithm
        | ErrorKind::InvalidAudience
        | ErrorKind::InvalidIssuer
        | ErrorKind::InvalidSignature
        | ErrorKind::MissingRequiredClaim(_) => error.to_string(),
        _ => "it cannot be read".to_owned(),
    })
}

/// Checks tokens.
#[derive(Debug)]
pub(crate) struct Tokens {
    keys: KeySet,
    validation: Validation,
}

impl Tokens {
    pub(crate) fn new(settings: &Settings) -> Result<Self, reqwest::Error> {
        // Only this algorithm: with a choice, the public key could be used as the secret of
        // another one.
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[&settings.issuer]);
        validation.set_audience(&[&settings.audience]);
        validation.set_required_spec_claims(&["exp", "iss", "aud"]);
        validation.validate_nbf = true;
        let keys = KeySet::new(&settings.issuer, settings.keys.clone())?;
        Ok(Self { keys, validation })
    }

    pub(crate) async fn check(&self, headers: &HeaderMap) -> Result<(Caller, Brought), Refusal> {
        let (header, token) = bearer_token(headers)?;
        let key_id = decode_header(token).map_err(|error| invalid(&error))?.kid;
        let key_id = key_id.ok_or_else(|| Refusal::Invalid("it names no key".to_owned()))?;
        let key = self.keys.find(&key_id).await;
        let key = key.map_err(|_| Refusal::Unavailable)?;
        let key =
            key.ok_or_else(|| Refusal::Invalid("its key is not one of the issuer".to_owned()))?;
        let claims = decode::<Map<String, Value>>(token, &key, &self.validation);
        let claims = claims.map_err(|error| invalid(&error))?.claims;
        let said = |name: &str| {
            let text = claims.get(name).and_then(Value::as_str);
            text.filter(|text| !text.is_empty()).map(str::to_owned)
        };
        let id = said("sub").ok_or_else(|| Refusal::Invalid("it names nobody".to_owned()))?;
        let client = said("azp").or_else(|| said("client_id"));
        let mut token = header.clone();
        token.set_sensitive(true);
        let caller = Caller {
            id,
            client,
            claims: Arc::new(claims),
        };
        Ok((caller, Brought(token)))
    }
}

/// The header with the token, and the token in it.
fn bearer_token(headers: &HeaderMap) -> Result<(&HeaderValue, &str), Refusal> {
    let mut values = headers.get_all(AUTHORIZATION).iter();
    let header = values.next().ok_or(Refusal::NoToken)?;
    if values.next().is_some() {
        return Err(Refusal::Invalid("there is more than one".to_owned()));
    }
    let text = header.to_str().ok();
    let (scheme, token) = text
        .and_then(|text| text.split_once(' '))
        .ok_or(Refusal::NoToken)?;
    if scheme.eq_ignore_ascii_case("bearer") {
        Ok((header, token.trim()))
    } else {
        Err(Refusal::NoToken)
    }
}
