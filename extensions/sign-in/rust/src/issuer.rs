//! The way to the issuer of the tokens, and what it says of itself.

use std::{error::Error, iter, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};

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
    let answer = http.get(address).send().await?;
    answer.error_for_status()?.json().await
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
