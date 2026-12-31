//! Somebody who decides who may do what, made up for a test. They speak `AuthZEN`, and answer a
//! question that is not one of that standard with an error.
#![allow(
    clippy::unwrap_used,
    clippy::missing_panics_doc,
    reason = "a test fails by them"
)]

use std::{
    fmt,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::State as Of,
    http::{HeaderMap, Method, StatusCode, Uri, header::CONTENT_TYPE},
    response::{IntoResponse as _, Response},
};
use serde_json::{Value, json};
use tokio::{net::TcpListener, time::sleep};

use crate::Thing;

/// One message that has come: one question, or many at once.
#[derive(Clone, Debug)]
pub struct Asked {
    /// The address behind [`Rights::url`], such as `/access/v1/evaluation`.
    pub path: String,
    /// What went along.
    pub headers: HeaderMap,
    /// What was asked.
    pub body: Value,
}

type Instead = Arc<dyn Fn(&Asked) -> Response + Send + Sync>;

#[derive(Eq, PartialEq)]
struct Right {
    person: String,
    permission: String,
    on: Thing,
    /// `call` or `see`.
    to: String,
}

#[derive(Default)]
struct State {
    given: Vec<Right>,
    asked: Vec<Asked>,
    instead: Option<Instead>,
    wait: Duration,
    is_alone: bool,
    /// Whether everybody may do everything.
    is_for_all: bool,
}

/// Who may do what. At first nobody may do anything.
#[derive(Clone)]
pub struct Rights {
    /// Where they are asked: [`Settings::address`](crate::Settings::address).
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl fmt::Debug for Rights {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut said = formatter.debug_struct("Rights");
        said.field("url", &self.url).finish_non_exhaustive()
    }
}

impl Rights {
    /// Somebody who answers as long as the test runs.
    pub async fn start() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .fallback(answer)
            .with_state(Arc::clone(&state));
        tokio::spawn(async { axum::serve(listener, router).await });
        Self { url, state }
    }

    /// Gives a person a permission on one thing, to call and to see. The one on everything is that on
    /// [`Settings::everything`](crate::Settings::everything).
    pub fn give(&self, person: &str, permission: &str, on: Thing) {
        self.give_to_call(person, permission, on.clone());
        self.give_to_see(person, permission, on);
    }

    /// Gives one that is only to call: whoever has it does not find the method in a list by it.
    pub fn give_to_call(&self, person: &str, permission: &str, on: Thing) {
        self.give_to("call", person, permission, on);
    }

    /// Gives one that is only to see that a method is there.
    pub fn give_to_see(&self, person: &str, permission: &str, on: Thing) {
        self.give_to("see", person, permission, on);
    }

    fn give_to(&self, to: &str, person: &str, permission: &str, on: Thing) {
        self.state.lock().unwrap().given.push(Right {
            person: person.to_owned(),
            permission: permission.to_owned(),
            on,
            to: to.to_owned(),
        });
    }

    /// Gives everybody every permission on everything, for a test that is about something else.
    pub fn give_all(&self) {
        self.state.lock().unwrap().is_for_all = true;
    }

    /// Takes every permission away.
    pub fn take_all(&self) {
        let mut state = self.state.lock().unwrap();
        state.given.clear();
        state.is_for_all = false;
    }

    /// From now on they answer one question at a time, as somebody does who knows only that part of the
    /// standard.
    pub fn one_by_one(&self) {
        self.state.lock().unwrap().is_alone = true;
    }

    /// From now on they answer everything with this.
    pub fn answer_with(&self, instead: impl Fn(&Asked) -> Response + Send + Sync + 'static) {
        self.state.lock().unwrap().instead = Some(Arc::new(instead));
    }

    /// From now on they answer as at first.
    pub fn answer_as_before(&self) {
        let mut state = self.state.lock().unwrap();
        (state.instead, state.wait) = (None, Duration::ZERO);
    }

    /// From now on they take so long to answer.
    pub fn answer_after(&self, wait: Duration) {
        self.state.lock().unwrap().wait = wait;
    }

    /// The messages that have come since the last time.
    #[must_use]
    pub fn asked(&self) -> Vec<Asked> {
        std::mem::take(&mut self.state.lock().unwrap().asked)
    }
}

async fn answer(
    Of(state): Of<Arc<Mutex<State>>>,
    verb: Method,
    address: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let refuse = |why: &'static str| (StatusCode::BAD_REQUEST, why).into_response();
    let Ok(body) = serde_json::from_slice::<Value>(&body) else {
        return refuse("this is no JSON");
    };
    let asked = Asked {
        path: address.path().to_owned(),
        headers,
        body,
    };
    let (instead, wait, is_alone) = {
        let mut state = state.lock().unwrap();
        state.asked.push(asked.clone());
        (state.instead.clone(), state.wait, state.is_alone)
    };
    sleep(wait).await;
    if let Some(instead) = instead {
        return instead(&asked);
    }
    let is_json = asked
        .headers
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind == "application/json");
    if verb != Method::POST || !is_json {
        return refuse("a question comes with POST and as application/json");
    }
    let no_question = "a question has a subject, an action and a resource";
    match &*asked.path {
        "/access/v1/evaluation" => match may(&state, &asked.body, &Value::Null) {
            Some(is_yes) => Json(json!({ "decision": is_yes })).into_response(),
            None => refuse(no_question),
        },
        "/access/v1/evaluations" if !is_alone => {
            let all = asked.body["evaluations"].as_array().into_iter().flatten();
            // What one does not say, stands above.
            let all = all.map(|one| {
                let is_yes = may(&state, one, &asked.body)?;
                Some(json!({ "decision": is_yes }))
            });
            match all.collect::<Option<Vec<_>>>() {
                Some(all) => Json(json!({ "evaluations": all })).into_response(),
                None => refuse(no_question),
            }
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Whether they may, and nothing when it has not all that the standard wants, or does not say whether it
/// is to call or to see.
fn may(state: &Mutex<State>, question: &Value, above: &Value) -> Option<bool> {
    let text = |of: &str, name: &str| {
        let whole = question.get(of).or_else(|| above.get(of))?;
        Some(whole.get(name)?.as_str()?.to_owned())
    };
    let kind = text("subject", "type")?;
    let to = question.pointer("/action/properties/to")?;
    let right = Right {
        person: text("subject", "id")?,
        permission: text("action", "name")?,
        on: Thing::new(text("resource", "type")?, text("resource", "id")?),
        to: to.as_str()?.to_owned(),
    };
    let state = state.lock().unwrap();
    Some(state.is_for_all || kind == "user" && state.given.contains(&right))
}
