//! The token of the program itself, for what it does in its own name.

use std::{
    fmt::{self, Write as _},
    sync::{Arc, MutexGuard, PoisonError},
    time::Duration,
};

use connectrpc::{ConnectError, ErrorCode};
use http::{
    HeaderValue, StatusCode,
    header::{ACCEPT, CONTENT_TYPE},
};
use reqwest::Response;
use serde::Deserialize;
use tokio::{
    sync::{Mutex, OwnedMutexGuard},
    time::Instant,
};
use tracing::{Instrument as _, info_span, warn};
use unisono::{End, Follow, Identity};
use unisono_question::whole;

use crate::{
    SettingsError,
    issuer::{self, Address},
};

/// The way in which a program calls others when no person is behind the call, such as in a job of the
/// night. It gets tokens from the issuer by the client credentials of OAuth 2, and a new one before the
/// old one ends. All its copies have the same token.
///
/// The issuer has to say how long a token holds, in `expires_in`. It is asked at most once a second.
///
/// ```
/// # async fn job(secret: String) -> Result<(), Box<dyn std::error::Error>> {
/// use unisono_auth::OwnToken;
///
/// let own = OwnToken::new("https://issuer.example", "library-nightly", secret)?;
/// own.during(async {
///     // What calls a neighbour here does it in the name of the program.
/// })
/// .await;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct OwnToken {
    http: reqwest::Client,
    address: Arc<Address>,
    client: Arc<str>,
    secret: Arc<str>,
    kept: Arc<std::sync::Mutex<Option<Kept>>>,
    /// Who holds the lock asks the issuer; the others wait for the result.
    turn: Arc<Mutex<Turn>>,
}

/// So a program hears the events of a neighbour in its own name, see [`Program::listen`](unisono::Program::listen).
impl Identity for OwnToken {
    async fn during<Work>(&self, work: Work) -> Work::Output
    where
        Work: Future<Output: Send> + Send,
    {
        Self::during(self, work).await
    }
}

/// The issuer gives the program no token now. Why, stands also in the log.
#[derive(Clone, Debug, thiserror::Error)]
#[error("the program gets no token of its own: {0}")]
pub struct NoToken(Arc<str>);

/// It can be tried again: the issuer is away, or its settings are mended meanwhile.
impl From<NoToken> for ConnectError {
    fn from(error: NoToken) -> Self {
        Self::unavailable("The program cannot sign in now. Try again later.").with_source(error)
    }
}

/// A token that the issuer has given out.
struct Kept {
    /// As it stands in the header.
    token: HeaderValue,
    /// When it was asked for.
    asked: Instant,
    /// From then on a new one is asked for, while this one still holds.
    renewed_from: Instant,
    used_until: Instant,
}

/// The issuer is asked by one at a time.
struct Turn {
    /// Not before this.
    next: Instant,
    /// Why it gave none the last time.
    failed: Option<NoToken>,
}

/// Time between two questions, so that a program which has many calls does not keep an issuer from
/// coming back, nor turns a service that takes no token at all into load on it.
const PAUSE: Duration = Duration::from_secs(1);

/// However long a token holds, a new one is asked for within a day.
const LONGEST: Duration = Duration::from_hours(24);

/// What the issuer answers.
#[derive(Deserialize)]
struct Given {
    access_token: String,
    token_type: String,
    expires_in: Option<u64>,
}

/// What it says when it refuses.
#[derive(Deserialize)]
struct Refused {
    error: String,
}

impl OwnToken {
    /// The program signs in at the issuer, which is named exactly as its tokens name it, as this client
    /// with this secret. The issuer is asked when the first token is needed, so it need not be there
    /// yet, and where it gives out tokens it says itself, as `OpenID` Connect Discovery has it. The secret
    /// goes there, so an issuer at `https://` may name nothing without it. One at `http://` is for a
    /// network that is trusted: whoever listens there reads the secret.
    ///
    /// # Errors
    ///
    /// When the client for the issuer cannot be made.
    pub fn new(
        issuer: impl Into<String>,
        client: impl Into<Arc<str>>,
        secret: impl Into<Arc<str>>,
    ) -> Result<Self, SettingsError> {
        Ok(Self {
            http: unisono_question::client()?,
            address: Arc::new(Address::SaidBy(issuer.into())),
            client: client.into(),
            secret: secret.into(),
            kept: Arc::default(),
            turn: Arc::new(Mutex::new(Turn {
                next: Instant::now(),
                failed: None,
            })),
        })
    }

    /// The tokens are given out at this address, and the issuer is not asked where. The secret goes there
    /// in the message, as OAuth 2.1 has it, and not in the header.
    #[must_use]
    pub fn given_out_at(self, address: impl Into<String>) -> Self {
        let address = Arc::new(Address::At(address.into()));
        Self { address, ..self }
    }

    /// Does this work in the name of the program: whatever calls a neighbour in it, also in the middle
    /// of the call of a person, takes the token of the program along and not that of the person. Each
    /// call gets one that still holds, however long the work goes on. When there is none, the call ends
    /// with `unavailable` and does not go out. When a neighbour refuses one before its time, as when the
    /// issuer has new keys, that call ends with `unauthenticated`, and the next one gets a new token.
    ///
    /// A task that the work begins, `tokio::spawn`, calls in nobody's name, as any other does. To an
    /// extension that follows such a call this `OwnToken` stands in what is known of the call that is
    /// answered, beside the [`Caller`](crate::Caller) who has made that one.
    pub async fn during<Work: Future>(&self, work: Work) -> Work::Output {
        unisono::knowing(self.clone(), work).await
    }

    /// As whom the program signs in.
    #[must_use]
    pub fn client(&self) -> &str {
        &self.client
    }

    /// The header `authorization` for a service that is no neighbour, with a token that still holds.
    /// Whoever writes it into a log writes no token.
    ///
    /// The service gets the same token as the neighbours, and could call them with it in the name of the
    /// program. One that others run is asked with an `OwnToken` of another client, which the neighbours
    /// do not let in.
    ///
    /// # Errors
    ///
    /// When there is none that holds, and the issuer gives no new one.
    pub async fn get(&self) -> Result<HeaderValue, NoToken> {
        if let Some((token, is_old)) = self.look_up() {
            if is_old
                && let Ok(turn) = Arc::clone(&self.turn).try_lock_owned()
                && Instant::now() >= turn.next
            {
                // It still holds, so nobody waits for the new one. Inside of the step that is current
                // here, that one would last until the issuer has answered.
                let step = info_span!(
                    parent: None,
                    "renewal",
                    otel.name = "renew the token of the program",
                    otel.kind = "internal"
                );
                tokio::spawn(self.clone().ask(turn).instrument(step));
            }
            return Ok(token);
        }
        let turn = issuer::turn(&self.turn).await;
        // Someone else may have got one while this caller waited, or have heard why there is none.
        if let Some((token, _)) = self.look_up() {
            return Ok(token);
        }
        if Instant::now() < turn.next
            && let Some(failed) = &turn.failed
        {
            return Err(failed.clone());
        }
        let asked = tokio::spawn(self.clone().ask(turn).in_current_span()).await;
        asked.unwrap_or_else(|_| Err(NoToken("the question broke off".into())))
    }

    /// Throws this token away, because a service that is no neighbour has refused it before its time, as
    /// when the issuer has new keys. The next call gets a new one. One that is no longer kept changes
    /// nothing, so many may say the same. Nor does one that is younger than a second: the issuer has
    /// nothing better, and is not asked for each call that is refused.
    pub fn forget(&self, refused: &HeaderValue) {
        self.throw_away(|kept| kept.token == *refused);
    }

    fn throw_away(&self, which: impl FnOnce(&Kept) -> bool) {
        self.kept()
            .take_if(|kept| kept.asked.elapsed() >= PAUSE && which(kept));
    }

    /// Follows a call to a neighbour that takes the token along.
    pub(crate) fn goes_out(&self) -> impl Follow + use<> {
        GoesOut {
            own: self.clone(),
            begun: Instant::now(),
        }
    }

    fn kept(&self) -> MutexGuard<'_, Option<Kept>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The token that still holds, and whether it is time for a new one.
    fn look_up(&self) -> Option<(HeaderValue, bool)> {
        let (kept, now) = (self.kept(), Instant::now());
        let kept = kept.as_ref().filter(|kept| now < kept.used_until)?;
        Some((kept.token.clone(), now >= kept.renewed_from))
    }

    /// Asks the issuer. It is a task of its own: whoever waits for it may hang up, and it goes on for
    /// all others.
    async fn ask(self, mut turn: OwnedMutexGuard<Turn>) -> Result<HeaderValue, NoToken> {
        match self.fetch().await {
            Ok(given) => {
                let token = given.token.clone();
                *self.kept() = Some(given);
                *turn = Turn {
                    next: Instant::now() + PAUSE,
                    failed: None,
                };
                Ok(token)
            }
            Err(why) => {
                warn!(why, "the program gets no token of its own");
                let failed = NoToken(why.into());
                *turn = Turn {
                    next: Instant::now() + PAUSE,
                    failed: Some(failed.clone()),
                };
                Err(failed)
            }
        }
    }

    /// A new token, or why there is none. Of what the issuer answers to the question nothing is repeated
    /// there but the name of its error: the rest may be a token, or the secret.
    async fn fetch(&self) -> Result<Kept, String> {
        let found = self.address.find(&self.http, "token_endpoint", |said| {
            said.token_endpoint.as_ref()
        });
        let found = found.await;
        let (address, document) = found.map_err(|error| whole(&error))?;
        let (client, secret) = (in_a_form(&self.client), in_a_form(&self.secret));
        let ask = self.http.post(address).header(ACCEPT, "application/json");
        let mut ask = ask.header(CONTENT_TYPE, "application/x-www-form-urlencoded");
        let mut form = "grant_type=client_credentials".to_owned();
        // An issuer has to take it in the message by OAuth 2.1, and in the header by OAuth 2.0.
        if document.is_none_or(|said| said.takes_the_secret_in_the_message()) {
            // Into a string it does not fail.
            let _ = write!(form, "&client_id={client}&client_secret={secret}");
        } else {
            ask = ask.basic_auth(client, Some(secret));
        }
        // It holds for so long from when it was made, which was not before this.
        let asked = Instant::now();
        let read = async |answer: Response| Ok((answer.status(), answer.bytes().await?));
        let answer = unisono_question::ask(ask.body(form), read).await;
        let (status, said) = answer.map_err(|error| whole(&error))?;
        if status != StatusCode::OK {
            let name = refusal(&said).unwrap_or_default();
            return Err(format!("the issuer answered {status} {name}"));
        }
        let kept = Kept::read(&said, asked)?;
        // Else the next one would be asked for at once.
        if kept.used_until < Instant::now() + PAUSE {
            return Err("the token of the issuer holds for too short a time".to_owned());
        }
        Ok(kept)
    }
}

impl Kept {
    /// The token in this answer to a question of then.
    fn read(said: &[u8], asked: Instant) -> Result<Self, &'static str> {
        let given = serde_json::from_slice::<Given>(said).map_err(|_| {
            "the issuer's answer is none of OAuth 2, where `access_token` and `token_type` are texts \
             and `expires_in` is a whole number"
        })?;
        if !given.token_type.eq_ignore_ascii_case("bearer") {
            return Err("the token of the issuer is of another kind than Bearer");
        }
        if given.access_token.is_empty() {
            return Err("the token of the issuer is empty");
        }
        let lasts = given.expires_in;
        let lasts =
            lasts.ok_or("the issuer does not say how long its token holds, `expires_in`")?;
        let lasts = Duration::from_secs(lasts).min(LONGEST);
        let token = HeaderValue::from_str(&format!("Bearer {}", given.access_token));
        let mut token = token.map_err(|_| "the token of the issuer fits into no header")?;
        token.set_sensitive(true);
        Ok(Self {
            token,
            asked,
            renewed_from: asked + lasts / 2,
            // The way to the neighbour, and what the neighbour does with it, take a while.
            used_until: asked + lasts * 9 / 10,
        })
    }
}

/// A call in the name of the program.
struct GoesOut {
    own: OwnToken,
    begun: Instant,
}

impl Follow for GoesOut {
    fn ended(self: Box<Self>, how: End<'_>) {
        if how.code() == Some(ErrorCode::Unauthenticated) {
            // One that was asked for later is not the one that was refused.
            self.own.throw_away(|kept| kept.asked < self.begun);
        }
    }
}

/// The error that the issuer names, such as `invalid_client`.
fn refusal(said: &[u8]) -> Option<String> {
    let name = serde_json::from_slice::<Refused>(said).ok()?.error;
    let is_name = |one: u8| one.is_ascii_lowercase() || one == b'_';
    Some(name).filter(|name| name.len() <= 50 && name.bytes().all(is_name))
}

/// The value as it stands in a form.
fn in_a_form(value: &str) -> String {
    let mut text = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            text.push(char::from(byte));
        } else {
            // Into a string it does not fail.
            let _ = write!(text, "%{byte:02X}");
        }
    }
    text
}

impl fmt::Debug for OwnToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OwnToken")
            .field("address", &self.address)
            .field("client", &self.client)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::{io, slice, sync::LazyLock};

    use axum::{
        Json, Router,
        response::{IntoResponse, Redirect},
        routing::{get, post},
    };
    use base64::prelude::{BASE64_STANDARD, Engine as _};
    use http::{HeaderMap, header::AUTHORIZATION};
    use serde_json::{Value, json};
    use tokio::{
        net::TcpListener,
        task::JoinSet,
        time::{sleep, timeout},
    };

    use super::*;
    use crate::test_support::{Issuer, Key};

    /// What stands in it means something in a form.
    const SECRET: &str = "a+secret&of=the%20program ü";
    const CLIENT: &str = "library-nightly";
    const LONG: Duration = Duration::from_hours(1);
    const SOON: Duration = Duration::from_millis(100);

    /// Its key takes a while to make, so there is one for all tests.
    static KEY: LazyLock<Key> = LazyLock::new(|| Key::new("one"));

    async fn issuer(lasts: Duration) -> (Issuer, OwnToken) {
        let issuer = Issuer::start("test", "an-agent").await;
        issuer.know(CLIENT, SECRET, &KEY, lasts);
        let own = OwnToken::new(&issuer.url, CLIENT, SECRET).unwrap();
        (issuer, own)
    }

    /// All ask at the same time, and hear within the time that one answer takes.
    async fn ask_together(own: &OwnToken) -> Vec<Result<HeaderValue, NoToken>> {
        let mut all = JoinSet::new();
        for _ in 0..100 {
            let own = own.clone();
            all.spawn(async move { own.get().await });
        }
        timeout(Duration::from_secs(1), all.join_all())
            .await
            .expect("nobody waits for the turn of another")
    }

    #[tokio::test]
    async fn many_calls_at_once_ask_the_issuer_once() {
        let (issuer, own) = issuer(LONG).await;
        issuer.answer_after(SOON);
        let tokens: Vec<_> = ask_together(&own).await;
        let tokens: Vec<_> = tokens.into_iter().map(Result::unwrap).collect();
        assert!(tokens.iter().all(|token| *token == tokens[0]));
        assert!(tokens[0].to_str().unwrap().starts_with("Bearer "));
        assert_eq!(own.get().await.unwrap(), tokens[0], "it is kept");
        assert_eq!(issuer.asked_for_tokens(), 1);
    }

    /// Whoever waits may hang up.
    #[tokio::test]
    async fn a_caller_who_does_not_wait_breaks_nothing_off() {
        let (issuer, own) = issuer(LONG).await;
        issuer.answer_after(SOON);
        assert!(timeout(SOON / 2, own.get()).await.is_err(), "the control");
        own.get().await.unwrap();
        assert_eq!(issuer.asked_for_tokens(), 1);
    }

    #[tokio::test]
    async fn an_issuer_that_is_away_is_asked_once_for_all_and_then_after_a_pause() {
        let (issuer, own) = issuer(LONG).await;
        issuer.know_nobody();
        issuer.answer_after(SOON);
        assert!(ask_together(&own).await.iter().all(Result::is_err));
        assert_eq!(issuer.asked_for_tokens(), 1);
        issuer.know(CLIENT, SECRET, &KEY, LONG);
        assert!(own.get().await.is_err(), "it is not asked again at once");
        assert_eq!(issuer.asked_for_tokens(), 1);
        sleep(PAUSE).await;
        own.get().await.unwrap();
    }

    /// It is asked for in the second half of the life of the old one, and nobody waits for it.
    #[tokio::test]
    async fn a_new_token_is_there_before_the_old_one_ends() {
        let (issuer, own) = issuer(Duration::from_secs(4)).await;
        let first = own.get().await.unwrap();
        sleep(Duration::from_secs(1)).await;
        assert_eq!(own.get().await.unwrap(), first);
        assert_eq!(issuer.asked_for_tokens(), 1, "it is young");

        issuer.answer_after(SOON);
        sleep(Duration::from_millis(1100)).await;
        let asked = Instant::now();
        assert_eq!(own.get().await.unwrap(), first, "it still holds");
        assert!(asked.elapsed() < SOON, "it waited {:?}", asked.elapsed());
        sleep(SOON * 2).await;
        assert_ne!(own.get().await.unwrap(), first);
        assert_eq!(issuer.asked_for_tokens(), 2);
    }

    #[tokio::test]
    async fn an_issuer_that_is_away_stops_nobody_whose_token_still_holds() {
        let (issuer, own) = issuer(Duration::from_secs(2)).await;
        let first = own.get().await.unwrap();
        issuer.know_nobody();
        sleep(Duration::from_millis(1200)).await;
        for _ in 0..5 {
            assert_eq!(own.get().await.unwrap(), first);
            sleep(SOON).await;
        }
        assert_eq!(issuer.asked_for_tokens(), 2, "it is left in peace");
        sleep(Duration::from_millis(300)).await;
        assert!(own.get().await.is_err(), "it does not hold any more");
    }

    /// A service that takes none would otherwise turn each call into a question.
    #[tokio::test]
    async fn a_token_that_was_refused_is_thrown_away_once() {
        let (issuer, own) = issuer(LONG).await;
        let refused = own.get().await.unwrap();
        own.forget(&refused);
        assert_eq!(own.get().await.unwrap(), refused, "it is new");
        sleep(PAUSE).await;
        own.forget(&refused);
        let new = own.get().await.unwrap();
        assert_ne!(new, refused);
        // Another call had the same one, and hears later that it was refused.
        own.forget(&refused);
        assert_eq!(own.get().await.unwrap(), new);
        assert_eq!(issuer.asked_for_tokens(), 2);
    }

    /// A neighbour may refuse for other reasons too, and hear of a new token while it still answers.
    #[tokio::test]
    async fn only_the_token_that_a_neighbour_has_refused_is_thrown_away() {
        let (issuer, own) = issuer(LONG).await;
        let ends = |call: Box<dyn Follow>, error: ConnectError| call.ended(End::Failed(&error));
        let no_token = || ConnectError::unauthenticated("");
        let before: Box<dyn Follow> = Box::new(own.goes_out());
        let token = own.get().await.unwrap();
        sleep(PAUSE).await;
        ends(before, no_token());
        ends(
            Box::new(own.goes_out()),
            ConnectError::permission_denied(""),
        );
        assert_eq!(own.get().await.unwrap(), token);
        ends(Box::new(own.goes_out()), no_token());
        assert_ne!(own.get().await.unwrap(), token);
        assert_eq!(issuer.asked_for_tokens(), 2);
    }

    /// When it takes long to answer, its token may be old when it comes.
    #[tokio::test]
    async fn an_issuer_that_has_just_answered_is_left_in_peace() {
        let (issuer, own) = issuer(Duration::from_secs(4)).await;
        issuer.answer_after(Duration::from_millis(2200));
        let token = own.get().await.unwrap();
        issuer.answer_after(Duration::ZERO);
        assert_eq!(own.get().await.unwrap(), token);
        sleep(SOON).await;
        assert_eq!(issuer.asked_for_tokens(), 1);
    }

    /// An issuer that answers with this, and what it was asked: the header `authorization` and the form.
    /// Its document says these ways to prove who asks.
    async fn answers(
        given: impl IntoResponse + Clone + Send + Sync + 'static,
        ways: Value,
    ) -> (String, Arc<std::sync::Mutex<Vec<(String, String)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut document = json!({ "issuer": url, "token_endpoint": format!("{url}/token") });
        if !ways.is_null() {
            document["token_endpoint_auth_methods_supported"] = ways;
        }
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let hears = Arc::clone(&asked);
        let token = async move |headers: HeaderMap, form: String| {
            let header = headers.get(AUTHORIZATION);
            let header = header.map_or("", |header| header.to_str().unwrap());
            hears.lock().unwrap().push((header.to_owned(), form));
            given
        };
        let document = async move || Json(document);
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(document))
            .route("/token", post(token));
        tokio::spawn(async { axum::serve(listener, router).await });
        (url, asked)
    }

    fn good() -> Json<Value> {
        Json(json!({ "access_token": "a-token", "token_type": "bearer", "expires_in": 60 }))
    }

    /// By OAuth 2.0 an issuer has to take it in the header, and by OAuth 2.1 in the message.
    #[tokio::test]
    async fn the_secret_goes_as_the_issuer_takes_it() {
        const FORM: &str = "grant_type=client_credentials";
        const IN_FORM: &str = "a%2Bsecret%26of%3Dthe%2520program%20%C3%BC";
        let header = BASE64_STANDARD.encode(format!("{CLIENT}:{IN_FORM}"));
        let in_the_header = (format!("Basic {header}"), FORM.to_owned());
        let form = format!("{FORM}&client_id={CLIENT}&client_secret={IN_FORM}");
        let in_the_message = (String::new(), form);
        for (ways, expected) in [
            (Value::Null, &in_the_header),
            (json!(["client_secret_basic"]), &in_the_header),
            (
                json!(["client_secret_basic", "client_secret_post"]),
                &in_the_message,
            ),
        ] {
            let (url, asked) = answers(good(), ways.clone()).await;
            let own = OwnToken::new(&url, CLIENT, SECRET).unwrap();
            assert_eq!(own.get().await.unwrap(), "Bearer a-token", "{ways}");
            assert_eq!(*asked.lock().unwrap(), slice::from_ref(expected), "{ways}");
            let own = OwnToken::new("http://127.0.0.1:1", CLIENT, SECRET).unwrap();
            let own = own.given_out_at(format!("{url}/token"));
            own.get().await.unwrap();
            assert_eq!(asked.lock().unwrap()[1], in_the_message, "{ways}");
        }
    }

    #[tokio::test]
    async fn the_secret_goes_nowhere_else_whatever_the_issuer_answers() {
        let (elsewhere, asked) = answers(good(), Value::Null).await;
        let elsewhere = Redirect::temporary(&format!("{elsewhere}/token"));
        let (url, _) = answers(elsewhere, Value::Null).await;
        let own = OwnToken::new(&url, CLIENT, SECRET).unwrap();
        let error = own.get().await.unwrap_err().to_string();
        assert!(error.contains("307"), "{error}");
        assert_eq!(*asked.lock().unwrap(), []);
    }

    /// The program would call with it, and learn only from its neighbours that it is none.
    #[tokio::test]
    async fn what_is_no_token_is_not_taken() {
        let with = |name: &str, value: Value| {
            let Json(mut given) = good();
            given[name] = value;
            given
        };
        for (given, says) in [
            (with("access_token", Value::Null), "none of OAuth 2"),
            (with("access_token", "".into()), "empty"),
            (with("access_token", "a\ntoken".into()), "no header"),
            (with("token_type", "mac".into()), "another kind"),
            (with("expires_in", Value::Null), "how long"),
            (with("expires_in", "60".into()), "a whole number"),
            (with("expires_in", 0.into()), "too short"),
            (with("expires_in", 1.into()), "too short"),
        ] {
            let (url, asked) = answers(Json(given), Value::Null).await;
            let own = OwnToken::new(&url, CLIENT, SECRET).unwrap();
            for error in ask_together(&own).await {
                let error = error.unwrap_err().to_string();
                assert!(error.contains(says), "{says}: {error}");
            }
            assert_eq!(asked.lock().unwrap().len(), 1, "{says}");
        }
    }

    /// It holds from when it was made, and somebody still has to read it when it has arrived.
    #[tokio::test]
    async fn how_long_a_token_is_used_begins_with_the_question() {
        const DAY: u64 = 24 * 60 * 60;
        let asked = Instant::now();
        for (said, renewed, used) in [(100, 50, 90), (u64::MAX, DAY / 2, DAY * 9 / 10)] {
            let Json(mut given) = good();
            given["expires_in"] = said.into();
            let kept = Kept::read(given.to_string().as_bytes(), asked).unwrap();
            assert_eq!(kept.renewed_from - asked, Duration::from_secs(renewed));
            assert_eq!(kept.used_until - asked, Duration::from_secs(used));
        }
        let (issuer, own) = issuer(Duration::from_secs(4)).await;
        issuer.answer_after(Duration::from_millis(2700));
        let error = own.get().await.unwrap_err().to_string();
        assert!(error.contains("too short"), "{error}");
    }

    #[tokio::test]
    async fn the_address_of_the_tokens_can_be_said() {
        let (issuer, _) = issuer(LONG).await;
        // The document of this one cannot be read.
        let own = OwnToken::new("http://127.0.0.1:1", CLIENT, SECRET).unwrap();
        assert!(own.get().await.is_err(), "the control");
        let own = OwnToken::new("http://127.0.0.1:1", CLIENT, SECRET).unwrap();
        let own = own.given_out_at(issuer.tokens_url());
        own.get().await.unwrap();
    }

    /// The log of the tests.
    #[derive(Clone, Default)]
    struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

    impl io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn neither_the_secret_nor_a_token_is_written_anywhere() {
        let (issuer, own) = issuer(LONG).await;
        let wrong = OwnToken::new(&issuer.url, CLIENT, "not-the-secret").unwrap();
        let nobody = OwnToken::new("http://127.0.0.1:1", CLIENT, SECRET).unwrap();
        let log = Log::default();
        let writes = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writes.clone());
        // For all threads, so it hears the other tests too, and they hide the same. With one for this
        // thread alone tracing leaves out lines that another thread was the first to write.
        tracing::subscriber::set_global_default(subscriber.finish()).unwrap();
        let token = own.get().await.unwrap();
        let refused = wrong.get().await.unwrap_err();
        let unheard = nobody.get().await.unwrap_err();
        let errors = [refused, unheard].map(|error| {
            let told = ConnectError::from(error.clone());
            format!("{error} {error:?} {told} {told:?}")
        });
        let said = format!("{own:?} {token:?} {errors:?}");
        let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert!(said.contains(CLIENT), "{said}");
        for text in [&said, &log] {
            assert!(text.contains("invalid_client"), "why it was: {text}");
            for hidden in ["a+secret", "a%2Bsecret", "not-the-secret", "eyJ"] {
                assert!(!text.contains(hidden), "{hidden}: {text}");
            }
        }
    }
}
