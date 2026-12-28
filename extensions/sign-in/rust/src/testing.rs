//! An issuer of tokens made up for a test, which can also make the tokens that a real one never
//! would.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::missing_panics_doc,
    reason = "a test fails by them"
)]

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use aws_lc_rs::{
    encoding::{AsDer, Pkcs8V1Der},
    rsa::{KeyPair, KeySize, PublicKeyComponents},
    signature::KeyPair as _,
};
use axum::{Json, Router, http::StatusCode, routing::get};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use serde_json::{Value, json};
use tokio::{net::TcpListener, time::sleep};

/// A key pair with the id under which the issuer publishes it.
#[derive(Clone, Debug)]
pub struct Key {
    /// Its id.
    pub id: String,
    private: Vec<u8>,
}

impl Key {
    /// A new pair.
    #[must_use]
    pub fn new(id: &str) -> Self {
        let pair = KeyPair::generate(KeySize::Rsa2048).unwrap();
        let private: Pkcs8V1Der<'_> = pair.as_der().unwrap();
        Self {
            id: id.to_owned(),
            private: private.as_ref().to_vec(),
        }
    }

    /// The public half, as the issuer publishes it.
    #[must_use]
    pub fn published(&self) -> Value {
        let mut key = Jwk::from_encoding_key(&self.encoding(), Algorithm::RS256).unwrap();
        key.common.key_id = Some(self.id.clone());
        let mut key = serde_json::to_value(key).unwrap();
        key["use"] = "sig".into();
        key
    }

    /// A token with these claims.
    #[must_use]
    pub fn sign(&self, claims: &Value) -> String {
        self.sign_as(Algorithm::RS256, claims)
    }

    /// A token that is signed in another way.
    #[must_use]
    pub fn sign_as(&self, algorithm: Algorithm, claims: &Value) -> String {
        let header = Header {
            kid: Some(self.id.clone()),
            ..Header::new(algorithm)
        };
        encode(&header, claims, &self.encoding()).unwrap()
    }

    /// The public half as bytes, for whoever tries to use it as a secret.
    #[must_use]
    pub fn public_bytes(&self) -> Vec<u8> {
        let pair = KeyPair::from_pkcs8(&self.private).unwrap();
        PublicKeyComponents::<Vec<u8>>::from(pair.public_key()).n
    }

    fn encoding(&self) -> EncodingKey {
        // jsonwebtoken wants the key itself (PKCS #1), which begins after the 26 bytes that name
        // its kind.
        EncodingKey::from_rsa_der(&self.private[26..])
    }
}

/// What the issuer answers now, and how often it was asked.
#[derive(Debug, Default)]
struct State {
    keys: Option<Vec<Value>>,
    asked: usize,
    answers_after: Duration,
}

/// The issuer.
#[derive(Clone, Debug)]
pub struct Issuer {
    /// Its name in the tokens, and its address.
    pub url: String,
    audience: String,
    client: String,
    state: Arc<Mutex<State>>,
}

impl Issuer {
    /// An issuer that publishes no keys yet. Its tokens are meant for this audience and issued to
    /// this client.
    pub async fn start(audience: &str, client: &str) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let answers = Arc::clone(&state);
        let certs = async move || {
            let (keys, wait) = {
                let mut state = answers.lock().unwrap();
                state.asked += 1;
                (state.keys.clone(), state.answers_after)
            };
            sleep(wait).await;
            keys.map(|keys| Json(json!({ "keys": keys })))
                .ok_or(StatusCode::BAD_GATEWAY)
        };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/issuer", listener.local_addr().unwrap());
        let described = json!({ "issuer": url, "jwks_uri": format!("{url}/keys") });
        let router = Router::new().route("/issuer/keys", get(certs)).route(
            "/issuer/.well-known/openid-configuration",
            get(async move || Json(described.clone())),
        );
        tokio::spawn(async { axum::serve(listener, router).await });
        Self {
            url,
            audience: audience.to_owned(),
            client: client.to_owned(),
            state,
        }
    }

    /// From now on it publishes these keys, or answers with an error.
    pub fn publish(&self, keys: Option<Vec<Value>>) {
        self.state.lock().unwrap().keys = keys;
    }

    /// From now on it takes so long to answer.
    pub fn answer_after(&self, wait: Duration) {
        self.state.lock().unwrap().answers_after = wait;
    }

    /// How often it was asked for its keys.
    #[must_use]
    pub fn asked(&self) -> usize {
        self.state.lock().unwrap().asked
    }

    /// The address of its keys.
    #[must_use]
    pub fn keys_url(&self) -> String {
        format!("{}/keys", self.url)
    }

    /// The claims of a token that is good for a minute.
    #[must_use]
    pub fn claims(&self) -> Value {
        json!({
            "iss": self.url,
            "aud": ["another", self.audience],
            "exp": now() + 60,
            "sub": PERSON,
            "azp": self.client,
        })
    }
}

/// The person of the tokens above.
pub const PERSON: &str = "anna";

/// This moment, as tokens count.
#[must_use]
pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}
