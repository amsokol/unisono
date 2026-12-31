//! Asks a service that decides who may do what, by the standard `AuthZEN` 1.0.

use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use reqwest::{StatusCode, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use unisono_auth::OwnToken;
use unisono_question::{most_of, whole};

use crate::{Decision, Question, Settings, SettingsError, Thing};

/// One that answers by `AuthZEN`.
pub(crate) struct Service {
    http: reqwest::Client,
    address: String,
    everything: Thing,
    own: Option<OwnToken>,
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
    /// Whoever decides knows no such address, or not in this way.
    NotKnown(String),
    Why(String),
}

impl Unanswered {
    fn why(self) -> String {
        match self {
            Self::NotKnown(why) | Self::Why(why) => why,
        }
    }
}

/// So many questions go to whoever takes only one in a message, side by side.
const AT_ONCE: usize = 8;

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
        })
    }

    /// Asks these questions, of the call that belongs to this chain. When there is more than one, they are
    /// of one caller and about everything.
    pub(crate) async fn decide(
        &self,
        questions: &[Question],
        chain: Option<&str>,
    ) -> Result<Vec<Decision>, String> {
        if let [first, _, ..] = questions {
            match self.ask_at_once(first, questions, chain).await {
                // It answers one question at a time.
                Err(Unanswered::NotKnown(_)) => {}
                said => return said.map_err(Unanswered::why),
            }
        }
        let each: Vec<_> = questions
            .iter()
            .map(|question| self.ask_one(question, chain))
            .collect();
        let each = stream::iter(each).buffered(AT_ONCE).try_collect().await;
        each.map_err(Unanswered::why)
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
        chain: Option<&str>,
    ) -> Result<Decision, Unanswered> {
        let asked = Evaluation {
            subject: subject(question),
            action: action(question),
            resource: self.resource(question),
        };
        let said: Answer = self.ask("/access/v1/evaluation", &asked, chain).await?;
        said.decision()
    }

    /// Asks in one message.
    async fn ask_at_once(
        &self,
        first: &Question,
        questions: &[Question],
        chain: Option<&str>,
    ) -> Result<Vec<Decision>, Unanswered> {
        let actions = questions.iter().map(|question| OnlyAction {
            action: action(question),
        });
        let asked = List {
            subject: subject(first),
            resource: self.resource(first),
            evaluations: actions.collect(),
        };
        let said: Answers = self.ask("/access/v1/evaluations", &asked, chain).await?;
        said.evaluations.into_iter().map(Answer::decision).collect()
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
            StatusCode::NOT_FOUND
            | StatusCode::METHOD_NOT_ALLOWED
            | StatusCode::NOT_IMPLEMENTED => Unanswered::NotKnown(why),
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

fn action(question: &Question) -> Action<'_> {
    let to = if question.to_see { "see" } else { "call" };
    Action {
        name: &question.permission,
        properties: ActionProperties { to },
    }
}

impl Answer {
    fn decision(self) -> Result<Decision, Unanswered> {
        let no_decision = || Unanswered::Why("an answer has no `decision`".to_owned());
        let is_yes = self.decision.ok_or_else(no_decision)?;
        let why = match self.context {
            Value::Null => String::new(),
            said => shortened(&said.to_string()),
        };
        Ok(Decision { is_yes, why })
    }
}

fn shortened(text: &str) -> String {
    let text = text.chars().take(MOST);
    let text: String = text
        .map(|one| if one.is_control() { ' ' } else { one })
        .collect();
    text.trim().to_owned()
}
