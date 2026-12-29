//! The public keys with which the issuer signs its tokens.

use std::{collections::HashMap, error::Error, fmt, iter, sync::Arc, time::Duration};

use jsonwebtoken::{
    DecodingKey,
    jwk::{AlgorithmParameters, Jwk, PublicKeyUse},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::{
    sync::{Mutex, OwnedMutexGuard, RwLock},
    time::Instant,
};
use tracing::warn;

/// What an error says, with all that has led to it. By itself one of reqwest only says at what it
/// failed, and not that a certificate was not good.
pub(crate) fn whole(error: &(dyn Error + 'static)) -> String {
    let causes = iter::successors(Some(error), |&error| error.source());
    let texts: Vec<_> = causes.map(ToString::to_string).collect();
    texts.join(": ")
}

/// How long keys are used.
#[derive(Clone, Copy, Debug)]
struct Limits {
    /// After this they are read again, so that a key which the issuer took back stops working.
    read_again: Duration,
    /// After this they are not used any more, when they could not be read again for so long.
    at_most: Duration,
    /// Time between two readings, so that tokens with made-up keys do not turn into load on the
    /// issuer.
    pause: Duration,
}

const LIMITS: Limits = Limits {
    read_again: Duration::from_mins(5),
    at_most: Duration::from_hours(1),
    pause: Duration::from_secs(1),
};

/// The issuer does not answer, so nobody can say whether a key is good.
#[derive(Debug)]
pub(crate) struct Unavailable;

/// The keys of the issuer. They are kept in memory and read again when a token names one that is
/// not known, which is how a new key of the issuer gets here.
#[derive(Clone)]
pub(crate) struct KeySet {
    http: reqwest::Client,
    published: Arc<Published>,
    limits: Limits,
    known: Arc<RwLock<Known>>,
    /// When the keys may be read next. Who holds the lock reads; the others wait for the result.
    next_reading: Arc<Mutex<Instant>>,
}

/// Where the issuer publishes its keys.
#[derive(Debug)]
enum Published {
    At(String),
    /// In the document in which this issuer describes itself.
    SaidBy(String),
}

/// Why the keys were not read.
#[derive(Debug, thiserror::Error)]
enum Unread {
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error("the document of the issuer is that of another one, {0}")]
    AnotherIssuer(String),
}

#[derive(Default)]
struct Known {
    keys: HashMap<String, Arc<DecodingKey>>,
    read_at: Option<Instant>,
    last_reading_failed: bool,
}

impl KeySet {
    /// The keys of this issuer. Without an address for them the issuer is asked for it.
    pub(crate) fn new(issuer: &str, address: Option<String>) -> Result<Self, reqwest::Error> {
        let said = || Published::SaidBy(issuer.to_owned());
        Self::with_limits(address.map_or_else(said, Published::At), LIMITS)
    }

    fn with_limits(published: Published, limits: Limits) -> Result<Self, reqwest::Error> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            // Else the environment could name one, and it would choose who signs in.
            .no_proxy()
            .build()?;
        Ok(Self {
            http,
            published: Arc::new(published),
            limits,
            known: Arc::default(),
            next_reading: Arc::new(Mutex::new(Instant::now())),
        })
    }

    /// The key with this id, or `None` when the issuer has none.
    pub(crate) async fn find(&self, id: &str) -> Result<Option<Arc<DecodingKey>>, Unavailable> {
        match self.look_up(id).await {
            Ok(Some((key, age))) if age < self.limits.read_again => return Ok(Some(key)),
            // The key is still good, so only one caller waits for the reading, and nobody else.
            Ok(Some((key, _))) => match Arc::clone(&self.next_reading).try_lock_owned() {
                Ok(turn) => self.read(turn).await,
                Err(_) => return Ok(Some(key)),
            },
            Ok(None) | Err(Unavailable) => {
                let turn = Arc::clone(&self.next_reading).lock_owned().await;
                // Someone else may have read them while this caller waited.
                if let Ok(Some((key, _))) = self.look_up(id).await {
                    return Ok(Some(key));
                }
                self.read(turn).await;
            }
        }
        Ok(self.look_up(id).await?.map(|(key, _)| key))
    }

    /// The key with its age, from memory.
    async fn look_up(&self, id: &str) -> Result<Option<(Arc<DecodingKey>, Duration)>, Unavailable> {
        let known = self.known.read().await;
        let age = known.read_at.ok_or(Unavailable)?.elapsed();
        if age >= self.limits.at_most {
            return Err(Unavailable);
        }
        match known.keys.get(id) {
            Some(key) => Ok(Some((Arc::clone(key), age))),
            // It may be a new one that could not be read.
            None if known.last_reading_failed => Err(Unavailable),
            None => Ok(None),
        }
    }

    /// Reads the keys, when the time for it has come. It is a task of its own: whoever waits for it
    /// may hang up, and it goes on for all others.
    async fn read(&self, turn: OwnedMutexGuard<Instant>) {
        if Instant::now() >= *turn {
            // If it broke, the keys are not there, which is what the caller finds.
            let _ = tokio::spawn(self.clone().read_now(turn)).await;
        }
    }

    async fn read_now(self, mut turn: OwnedMutexGuard<Instant>) {
        let answer = self.fetch().await;
        *turn = Instant::now() + self.limits.pause;
        let mut known = self.known.write().await;
        known.last_reading_failed = answer.is_err();
        match answer {
            Ok(keys) => {
                known.keys = keys;
                known.read_at = Some(Instant::now());
            }
            Err(error) => {
                let why = whole(&error);
                warn!(why, "the keys of the issuer cannot be read");
            }
        }
    }

    async fn fetch(&self) -> Result<HashMap<String, Arc<DecodingKey>>, Unread> {
        #[derive(Deserialize)]
        struct Answer {
            keys: Vec<Value>,
        }
        #[derive(Deserialize)]
        struct Described {
            issuer: String,
            jwks_uri: String,
        }
        let address = match &*self.published {
            Published::At(address) => address.clone(),
            Published::SaidBy(issuer) => {
                let base = issuer.trim_end_matches('/');
                let document = format!("{base}/.well-known/openid-configuration");
                let described: Described = self.read_from(&document).await?;
                if described.issuer != *issuer {
                    return Err(Unread::AnotherIssuer(described.issuer));
                }
                described.jwks_uri
            }
        };
        let answer: Answer = self.read_from(&address).await?;
        // One by one: an issuer also publishes keys of kinds that this program does not know.
        Ok(answer.keys.into_iter().filter_map(signing_key).collect())
    }

    async fn read_from<Said: DeserializeOwned>(
        &self,
        address: &str,
    ) -> Result<Said, reqwest::Error> {
        let answer = self.http.get(address).send().await?;
        answer.error_for_status()?.json().await
    }
}

impl fmt::Debug for KeySet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let published = &self.published;
        formatter
            .debug_struct("KeySet")
            .field("published", published)
            .finish_non_exhaustive()
    }
}

fn signing_key(key: Value) -> Option<(String, Arc<DecodingKey>)> {
    let key: Jwk = serde_json::from_value(key).ok()?;
    // The issuer may leave out what a key is for.
    let used = key.common.public_key_use.as_ref();
    let signs = used.is_none_or(|used| *used == PublicKeyUse::Signature);
    if !signs || !matches!(key.algorithm, AlgorithmParameters::RSA(_)) {
        return None;
    }
    let decoding_key = DecodingKey::from_jwk(&key).ok()?;
    Some((key.common.key_id?, Arc::new(decoding_key)))
}

#[cfg(test)]
mod tests {
    use tokio::{
        task::JoinSet,
        time::{sleep, timeout},
    };

    use super::*;
    use crate::test_support::{Issuer, Key};

    const NEVER: Duration = Duration::from_hours(1);
    const SOON: Duration = Duration::from_millis(50);

    async fn issuer(keys: &[&Key]) -> Issuer {
        let issuer = Issuer::start("test", "an-agent").await;
        issuer.publish(Some(keys.iter().map(|key| key.published()).collect()));
        issuer
    }

    fn key_set(
        issuer: &Issuer,
        read_again: Duration,
        at_most: Duration,
        pause: Duration,
    ) -> KeySet {
        KeySet::with_limits(
            Published::At(issuer.keys_url()),
            Limits {
                read_again,
                at_most,
                pause,
            },
        )
        .unwrap()
    }

    #[tokio::test]
    async fn the_issuer_says_where_its_keys_are() {
        let key = Key::new("current");
        let issuer = issuer(&[&key]).await;
        let keys = KeySet::new(&issuer.url, None).unwrap();
        assert!(keys.find("current").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn made_up_keys_do_not_turn_into_load_on_the_issuer() {
        let key = Key::new("current");
        let issuer = issuer(&[&key]).await;
        let keys = Arc::new(key_set(&issuer, NEVER, NEVER, NEVER));
        // The first reading is allowed at once; everyone who comes at the same time shares it.
        let mut callers = JoinSet::new();
        for caller in 0..100 {
            let keys = Arc::clone(&keys);
            let id = if caller % 2 == 0 {
                "current".to_owned()
            } else {
                format!("made-up-{caller}")
            };
            callers
                .spawn(async move { (caller % 2 == 0) == keys.find(&id).await.unwrap().is_some() });
        }
        assert!(callers.join_all().await.into_iter().all(|right| right));
        assert_eq!(issuer.asked(), 1);
        // Later ones wait for the end of the pause.
        assert!(keys.find("made-up-later").await.unwrap().is_none());
        assert_eq!(issuer.asked(), 1);
    }

    /// Whoever calls may hang up as soon as they have asked.
    #[tokio::test]
    async fn callers_who_do_not_wait_are_no_load_on_the_issuer_either() {
        let key = Key::new("current");
        let issuer = issuer(&[&key]).await;
        issuer.answer_after(SOON * 2);
        let keys = key_set(&issuer, NEVER, NEVER, SOON / 10);
        for _ in 0..20 {
            let hangs_up = timeout(SOON / 5, keys.find("current")).await;
            if hangs_up.is_ok() {
                break;
            }
        }
        // The reading that the first of them has begun was finished for all.
        assert!(keys.find("current").await.unwrap().is_some());
        assert_eq!(issuer.asked(), 1);
    }

    /// `OpenID` Connect Discovery wants the names to be the same, to the letter.
    #[tokio::test]
    async fn the_document_of_another_issuer_is_not_taken() {
        let key = Key::new("current");
        let issuer = issuer(&[&key]).await;
        let keys = KeySet::new(&format!("{}/", issuer.url), None).unwrap();
        assert!(keys.find("current").await.is_err());
        assert_eq!(issuer.asked(), 0, "the keys that it names are not read");
    }

    #[tokio::test]
    async fn only_one_caller_waits_while_good_keys_are_read_again() {
        let key = Key::new("current");
        let issuer = issuer(&[&key]).await;
        let keys = Arc::new(key_set(&issuer, SOON, NEVER, Duration::ZERO));
        assert!(keys.find("current").await.unwrap().is_some());
        issuer.answer_after(SOON * 20);
        sleep(SOON).await;

        let reads = tokio::spawn({
            let keys = Arc::clone(&keys);
            async move { keys.find("current").await.unwrap().is_some() }
        });
        sleep(SOON).await;
        let started = Instant::now();
        assert!(keys.find("current").await.unwrap().is_some());
        assert!(
            started.elapsed() < SOON * 5,
            "it waited {:?}",
            started.elapsed()
        );
        assert!(
            !reads.is_finished(),
            "the control: the reading is not over yet"
        );
        assert!(reads.await.unwrap());
    }

    #[tokio::test]
    async fn a_key_that_was_taken_back_stops_working() {
        let (kept, gone) = (Key::new("kept"), Key::new("gone"));
        let issuer = issuer(&[&kept, &gone]).await;
        let keys = key_set(&issuer, SOON, NEVER, Duration::ZERO);
        assert!(keys.find("gone").await.unwrap().is_some());
        issuer.publish(Some(vec![kept.published()]));
        sleep(SOON).await;
        assert!(keys.find("gone").await.unwrap().is_none());
        assert!(keys.find("kept").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn known_keys_outlive_an_issuer_that_does_not_answer_but_not_forever() {
        let key = Key::new("current");
        let issuer = issuer(&[&key]).await;
        let keys = key_set(&issuer, SOON, SOON * 6, Duration::ZERO);
        assert!(keys.find("current").await.unwrap().is_some());
        issuer.publish(None);
        sleep(SOON).await;
        assert!(
            keys.find("current").await.unwrap().is_some(),
            "it was read a moment ago"
        );
        assert!(
            keys.find("other").await.is_err(),
            "it may be new, and nobody can say"
        );
        sleep(SOON * 6).await;
        assert!(
            keys.find("current").await.is_err(),
            "it was read too long ago"
        );
        issuer.publish(Some(vec![key.published()]));
        assert!(
            keys.find("current").await.unwrap().is_some(),
            "the issuer is back"
        );
    }
}
