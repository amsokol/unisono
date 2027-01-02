//! Asks a service that decides who may do what, by the standard `AuthZEN` 1.0.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use tracing::warn;
use unisono_auth::OwnToken;
use unisono_question::{most_of, whole};

use crate::{Decision, Question, Settings, SettingsError, Thing, lock};

/// One that answers by `AuthZEN`.
pub(crate) struct Service {
    http: reqwest::Client,
    address: String,
    everything: Thing,
    own: Option<OwnToken>,
    /// Until when it is asked for one permission at a time.
    one_by_one: Mutex<Option<Instant>>,
}

/// Who asks, in the words of the standard.
#[derive(Serialize)]
struct Subject<'a> {
    r#type: &'static str,
    id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    properties: Option<SubjectProperties<'a>>,
}

#[derive(Serialize)]
struct SubjectProperties<'a> {
    /// The program that the caller uses.
    client: &'a str,
}

#[derive(Serialize)]
struct Resource<'a> {
    r#type: &'a str,
    id: &'a str,
}

#[derive(Serialize)]
struct Action<'a> {
    name: &'a str,
    properties: ActionProperties,
}

#[derive(Serialize)]
struct ActionProperties {
    /// What the caller wants of what the permission is about: to `call` it, or only to `see` that it is
    /// there.
    to: &'static str,
}

#[derive(Serialize)]
struct Evaluation<'a> {
    subject: Subject<'a>,
    action: Action<'a>,
    resource: Resource<'a>,
}

/// Many questions of one caller, about the same.
#[derive(Serialize)]
struct List<'a> {
    subject: Subject<'a>,
    resource: Resource<'a>,
    evaluations: Vec<OnlyAction<'a>>,
}

#[derive(Serialize)]
struct OnlyAction<'a> {
    action: Action<'a>,
}

#[derive(Deserialize)]
struct Answer {
    decision: Option<bool>,
    #[serde(default)]
    context: Value,
}

#[derive(Deserialize)]
struct Answers {
    evaluations: Vec<Answer>,
}

/// Why there is no answer.
enum Unanswered {
    /// It says nothing but that the question was wrong. Of a list it may be that there are no lists, that it
    /// is too long, or that one permission in it is not known.
    NotTaken(String),
    Why(String),
}

impl Unanswered {
    fn why(self) -> String {
        match self {
            Self::NotTaken(why) | Self::Why(why) => why,
        }
    }
}

/// So many questions go to whoever takes only one in a message, side by side.
const AT_ONCE: usize = 8;

/// For so long a program asks for one permission at a time when its list was not taken.
const A_WHILE: Duration = Duration::from_mins(1);

/// So many characters of what somebody else has said come into the log.
const MOST: usize = 300;

impl Service {
    pub(crate) fn new(settings: &Settings) -> Result<Self, SettingsError> {
        let address = Url::parse(&settings.address).map_err(|_| SettingsError::Address)?;
        let is_address = matches!(address.scheme(), "https" | "http")
            && address.has_host()
            && address.username().is_empty()
            && address.password().is_none()
            && address.query().is_none()
            && address.fragment().is_none();
        if !is_address {
            return Err(SettingsError::Address);
        }
        if settings.everything.kind.is_empty() || settings.everything.id.is_empty() {
            return Err(SettingsError::Everything);
        }
        Ok(Self {
            http: unisono_question::client()?,
            address: address.as_str().trim_end_matches('/').to_owned(),
            everything: settings.everything.clone(),
            own: settings.own.clone(),
            one_by_one: Mutex::default(),
        })
    }

    /// Asks for all permissions in one message, for the call that belongs to this chain. Whoever does not
    /// take that is asked for those that are needed now, each by itself.
    pub(crate) async fn decide(
        &self,
        question: &Question,
        needed: &[String],
        chain: Option<&str>,
    ) -> Result<HashMap<String, Decision>, String> {
        let permissions = question.permissions.len();
        let one_by_one = *lock(&self.one_by_one);
        if permissions > 1 && one_by_one.is_none_or(|until| until <= Instant::now()) {
            match self.ask_at_once(question, chain).await {
                Err(Unanswered::NotTaken(why)) => {
                    *lock(&self.one_by_one) = Some(Instant::now() + A_WHILE);
                    warn!(
                        permissions,
                        why,
                        "whoever decides does not take all permissions in one question, and is asked for \
                         one at a time"
                    );
                }
                said => return said.map_err(Unanswered::why),
            }
        }
        let each = needed.iter().map(async |permission| {
            let said = match self.ask_one(question, permission, chain).await {
                Err(Unanswered::NotTaken(why)) => Decision::Nothing(why),
                said => said?,
            };
            Ok((permission.clone(), said))
        });
        let each: Vec<_> = each.collect();
        let each = stream::iter(each).buffer_unordered(AT_ONCE).try_collect();
        each.await.map_err(Unanswered::why)
    }

    #[cfg(test)]
    pub(crate) fn list_was_not_taken_long_ago(&self) {
        let until = lock(&self.one_by_one).replace(Instant::now());
        let left = until.unwrap().duration_since(Instant::now());
        assert!(left > A_WHILE / 2, "a list is tried again in {left:?}");
    }

    fn resource<'a>(&'a self, question: &'a Question) -> Resource<'a> {
        let on = question.on.as_ref().unwrap_or(&self.everything);
        Resource {
            r#type: &on.kind,
            id: &on.id,
        }
    }

    async fn ask_one(
        &self,
        question: &Question,
        permission: &str,
        chain: Option<&str>,
    ) -> Result<Decision, Unanswered> {
        let asked = Evaluation {
            subject: subject(question),
            action: action(question, permission),
            resource: self.resource(question),
        };
        let said: Answer = self.ask("/access/v1/evaluation", &asked, chain).await?;
        Ok(said.decision())
    }

    /// Asks in one message.
    async fn ask_at_once(
        &self,
        question: &Question,
        chain: Option<&str>,
    ) -> Result<HashMap<String, Decision>, Unanswered> {
        let permissions = &question.permissions;
        let actions = permissions.iter().map(|permission| OnlyAction {
            action: action(question, permission),
        });
        let asked = List {
            subject: subject(question),
            resource: self.resource(question),
            evaluations: actions.collect(),
        };
        let said: Answers = self.ask("/access/v1/evaluations", &asked, chain).await?;
        let (asked, said) = (permissions.len(), said.evaluations);
        if said.len() != asked {
            let why = format!("to {asked} questions came {} answers", said.len());
            return Err(Unanswered::Why(why));
        }
        let said = said.into_iter().map(Answer::decision);
        Ok(permissions.iter().cloned().zip(said).collect())
    }

    /// Sends one message, and reads what comes back.
    async fn ask<Said: DeserializeOwned>(
        &self,
        path: &str,
        asked: &impl Serialize,
        chain: Option<&str>,
    ) -> Result<Said, Unanswered> {
        let place = format!("{}{path}", self.address);
        let mut question = self.http.post(&place).json(asked);
        if let Some(chain) = chain {
            question = question.header("x-request-id", chain);
        }
        let token = match &self.own {
            Some(own) => {
                let token = own.get().await;
                Some(token.map_err(|error| Unanswered::Why(error.to_string()))?)
            }
            None => None,
        };
        if let Some(token) = &token {
            question = question.header(http::header::AUTHORIZATION, token);
        }
        let read = async |answer: reqwest::Response| Ok((answer.status(), most_of(answer).await?));
        let answer = unisono_question::ask(question, read).await;
        let (status, said) = answer.map_err(|error| Unanswered::Why(whole(&error)))?;
        if let (StatusCode::UNAUTHORIZED, Some(own), Some(token)) = (status, &self.own, &token) {
            own.forget(token);
        }
        let number = status.as_u16();
        let text = String::from_utf8_lossy(&said);
        let secret = token
            .as_ref()
            .and_then(|token| token.to_str().ok()?.split_once(' '));
        if secret.is_some_and(|(_, secret)| text.contains(secret)) {
            // What they say comes into the log.
            let why = format!("{place} answered {number} and sent back the token of the program");
            return Err(Unanswered::Why(why));
        }
        if status == StatusCode::OK {
            return serde_json::from_slice(&said).map_err(|_| {
                Unanswered::Why(format!(
                    "the answer of {place} is none of AuthZEN, where `decision` is true or false"
                ))
            });
        }
        let why = format!("{place} answered {number}: {}", shortened(&text));
        let why = why.trim_end_matches([':', ' ']).to_owned();
        Err(match status {
            // It says nothing of the question.
            StatusCode::UNAUTHORIZED
            | StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS => Unanswered::Why(why),
            StatusCode::NOT_IMPLEMENTED => Unanswered::NotTaken(why),
            _ if status.is_client_error() => Unanswered::NotTaken(why),
            _ => Unanswered::Why(why),
        })
    }
}

fn subject(question: &Question) -> Subject<'_> {
    let client = question.caller.client.as_deref();
    Subject {
        r#type: "user",
        id: &question.caller.id,
        properties: client.map(|client| SubjectProperties { client }),
    }
}

fn action<'a>(question: &Question, permission: &'a str) -> Action<'a> {
    let to = if question.to_see { "see" } else { "call" };
    Action {
        name: permission,
        properties: ActionProperties { to },
    }
}

impl Answer {
    fn decision(self) -> Decision {
        // So the standard has it when one question of a list cannot be answered.
        let is_error = self
            .context
            .get("error")
            .is_some_and(|error| !error.is_null());
        let why = match self.context {
            Value::Null => String::new(),
            said => shortened(&said.to_string()),
        };
        match self.decision {
            None => Decision::Nothing("an answer has no `decision`".to_owned()),
            Some(_) if is_error => Decision::Nothing(why),
            Some(true) => Decision::Yes,
            Some(false) => Decision::No(why),
        }
    }
}

fn shortened(text: &str) -> String {
    let text = text.chars().take(MOST);
    let text: String = text
        .map(|one| if one.is_control() { ' ' } else { one })
        .collect();
    text.trim().to_owned()
}
