//! The authorization: who may do what. The contract of a method names the permission that whoever
//! calls needs, and the one that whoever gets to see the method in a list of MCP needs. Who has a
//! permission, neither the contract says nor this crate: it asks whoever decides, by the standard
//! `AuthZEN`, or a function of the application.
//!
//! The extension carries out two options, `(unisono.authz.v1.to_call)` and
//! `(unisono.authz.v1.to_see)`. It stands in the list of the program behind the one that says who calls,
//! `unisono_auth::Auth`, and behind [`InputCheck`](unisono::InputCheck), so that nobody is asked about a
//! thing whose number is wrong.
//!
//! No answer is a refusal, and nothing is kept: a permission that is taken away is gone with the next
//! call.

mod authzen;
#[cfg(any(test, feature = "test_support"))]
pub mod test_support;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    fmt,
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
};

use buffa::{
    Extension as ProtoOption,
    extension::codecs::{Bool, BytesCodec, EnumI32},
};
use connectrpc::{
    ConnectError, Interceptor, Next, RequestHead, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use http::Extensions;
use tokio::time::timeout;
use tracing::{error, info, warn};
use unisono::{Extension, Method, log::Trace};
use unisono_auth::{Caller, OwnToken};
use unisono_question::{LONGEST, whole};

use crate::{
    authzen::Service,
    generated::{
        __buffa::oneof::{to_call::Right as ToCallRight, to_see::Right as ToSeeRight},
        TO_CALL, TO_SEE, ToCall, ToSee,
    },
};

#[allow(
    warnings,
    clippy::all,
    clippy::pedantic,
    missing_docs,
    reason = "it is generated"
)]
mod generated {
    include!("generated/unisono.authz.v1.rs");
}

/// What a permission is about, such as the book `b-17`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Thing {
    /// Its kind, as the contract names it: `type`.
    pub kind: String,
    /// Its number.
    pub id: String,
}

impl Thing {
    /// The thing of this kind with this number.
    #[must_use]
    pub fn new(kind: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
        }
    }
}

/// Whom to ask. More settings may come, so it is made with [`Settings::new`].
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Settings {
    /// Where whoever decides is asked, by `AuthZEN` 1.0: `https://rights.example`. What the standard has
    /// behind it, `/access/v1/evaluation`, is added here. One at `http://` is for a network that is
    /// trusted: whoever listens there reads who does what, and could answer.
    pub address: String,
    /// What a permission is about when the contract names no thing for it, as `AuthZEN` wants one in each
    /// question. The program names itself, or what it is a part of: `Thing::new("application", "library")`.
    pub everything: Thing,
    /// How the program says to whoever decides who it is, when they want to know that.
    pub own: Option<OwnToken>,
}

impl Settings {
    /// What every program has to say.
    #[must_use]
    pub fn new(address: impl Into<String>, everything: Thing) -> Self {
        Self {
            address: address.into(),
            everything,
            own: None,
        }
    }
}

/// The settings cannot be used.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// The client for whoever decides cannot be made. It checks certificates as the system does, so
    /// this is also what comes where the system has none, such as in a bare image of a container.
    #[error("The client for whoever decides: {}", whole(.0))]
    Client(#[from] reqwest::Error),
    /// Their address is none. It is not repeated: a password may stand in it.
    #[error(
        "The address of whoever decides looks like https://rights.example, with no name before the host \
         and nothing behind ? or #"
    )]
    Address,
    /// Nobody could be asked for a permission that is one for everything.
    #[error(
        "A permission for everything needs a kind and a number of what that is, such as `application` \
         and `library`"
    )]
    Everything,
}

/// What is asked of whoever decides.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Question {
    /// Who calls, or who wants a list.
    pub caller: Caller,
    /// The permission that the contract names, such as `loans.lend`.
    pub permission: String,
    /// The one thing that it is about. Without it the permission is one for everything.
    pub on: Option<Thing>,
    /// Whether the caller wants to know what there is, and not to call it. A contract may name the same
    /// permission for both.
    pub to_see: bool,
}

impl Question {
    /// Whether this caller may call what needs this permission, on everything. A test of what an
    /// application gives to [`Authz::by`] makes one, and says the rest behind it.
    #[must_use]
    pub fn new(caller: Caller, permission: impl Into<String>) -> Self {
        Self {
            caller,
            permission: permission.into(),
            on: None,
            to_see: false,
        }
    }
}

/// What somebody has said to a question.
struct Decision {
    is_yes: bool,
    /// For the log, and empty when nothing was said.
    why: String,
}

type Answer = Pin<Box<dyn Future<Output = Result<bool, String>> + Send>>;

/// Who decides.
enum Decides {
    Service(Service),
    Application(Box<dyn Fn(Question) -> Answer + Send + Sync>),
}

/// The extension.
pub struct Authz {
    decides: Decides,
    /// The contracts whose methods have been looked at, by their packages.
    contracts: Mutex<HashMap<String, Sayings>>,
}

impl fmt::Debug for Authz {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Authz").finish_non_exhaustive()
    }
}

/// What the methods of one contract say, by the path of the first one of each kind.
#[derive(Default)]
struct Sayings {
    speaks: Option<String>,
    is_silent: Option<String>,
}

impl Authz {
    /// Asks at the address of the settings, by `AuthZEN` 1.0. It need not be there yet.
    ///
    /// # Errors
    ///
    /// When the settings cannot be used.
    pub fn new(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(Self::with(Decides::Service(Service::new(settings)?)))
    }

    /// Asks this function in place of a service. It says whether the caller may, and an error when it
    /// cannot say so: then the call is refused as one that may be tried again. So it is when the function
    /// takes longer than 3 seconds, and what it does is dropped. It is asked for each call, and for a list
    /// once for each permission that the methods in it name, one after the other.
    pub fn by<Said, Why>(may_they: impl Fn(Question) -> Said + Send + Sync + 'static) -> Self
    where
        Said: Future<Output = Result<bool, Why>> + Send + 'static,
        Why: fmt::Display,
    {
        Self::with(Decides::Application(Box::new(move |question| {
            let said = may_they(question);
            Box::pin(async move { said.await.map_err(|why| why.to_string()) })
        })))
    }

    fn with(decides: Decides) -> Self {
        Self {
            decides,
            contracts: Mutex::default(),
        }
    }
}

/// `(unisono.auth.v1.callers)`, and its value for everybody.
const CALLERS: ProtoOption<EnumI32> = ProtoOption::new(50110, "google.protobuf.MethodOptions");
const ANYONE: i32 = 1;

/// `(unisono.mcp.v1.tool)`
const TOOL: ProtoOption<Bool> = ProtoOption::new(50130, "google.protobuf.MethodOptions");

/// `(unisono.mcp.v1.event)`, of which it matters only that it is there.
const EVENT: ProtoOption<BytesCodec> = ProtoOption::new(50133, "google.protobuf.MethodOptions");

impl ToCall {
    /// The permission that whoever calls needs, and none when they need none.
    fn permission(&self) -> Option<&str> {
        match &self.right {
            Some(ToCallRight::Needs(name)) if !name.is_empty() => Some(name),
            Some(ToCallRight::Needs(_) | ToCallRight::NeedsNothing(_)) | None => None,
        }
    }

    /// Whether it says neither what is needed nor that nothing is.
    fn is_unnamed(&self) -> bool {
        self.permission().is_none() && self.right != Some(ToCallRight::NeedsNothing(true))
    }
}

impl ToSee {
    /// The permission that whoever wants to see the method needs, and none when they need none.
    fn permission(&self) -> Option<&str> {
        match &self.right {
            Some(ToSeeRight::Needs(name)) if !name.is_empty() => Some(name),
            Some(ToSeeRight::Needs(_) | ToSeeRight::NeedsNothing(_)) | None => None,
        }
    }

    fn is_unnamed(&self) -> bool {
        self.permission().is_none() && self.right != Some(ToSeeRight::NeedsNothing(true))
    }
}

/// The permission that a method needs in a list, and none when it needs none.
fn permission_to_see(method: &Method) -> Option<String> {
    match method.option(&TO_SEE) {
        Some(said) => said.permission().map(str::to_owned),
        None => method.option(&TO_CALL)?.permission().map(str::to_owned),
    }
}

/// So the caller learns only that they may not. Why is in the log, in the words of whoever decides: this
/// adds nothing of what was sent.
fn refuse(permission: &str, why: &str) -> ConnectError {
    info!(permission, why, "refused");
    ConnectError::permission_denied("Whoever calls may not do this.")
}

fn nobody_says(permission: &str, why: &str, told: &str) -> ConnectError {
    warn!(permission, why, "nobody can say who may do this");
    ConnectError::unavailable(told)
}

impl Authz {
    /// Asks these questions, and gives an answer for each in their order. They come from one caller, and
    /// more than one is only asked for a list, about everything.
    async fn ask(
        &self,
        questions: Vec<Question>,
        known: &Extensions,
    ) -> Result<Vec<Decision>, String> {
        let asked = questions.len();
        let said = match &self.decides {
            Decides::Service(service) => {
                let chain = known.get::<Trace>().map(|trace| trace.id.as_str());
                service.decide(&questions, chain).await?
            }
            Decides::Application(may_they) => {
                let mut said = Vec::with_capacity(asked);
                for question in questions {
                    let is_yes = timeout(LONGEST, may_they(question)).await;
                    let is_yes = is_yes.map_err(|_| {
                        "the function of the application took too long".to_owned()
                    })??;
                    said.push(Decision {
                        is_yes,
                        why: String::new(),
                    });
                }
                said
            }
        };
        if said.len() != asked {
            return Err(format!("to {asked} questions came {} answers", said.len()));
        }
        Ok(said)
    }

    async fn may_call(
        &self,
        known: &Extensions,
        permission: &str,
        on: Option<Thing>,
    ) -> Result<(), ConnectError> {
        let Some(caller) = known.get::<Caller>().cloned() else {
            error!(
                permission,
                "nobody is known who could have a permission: the extension auth stands before authz"
            );
            return Err(ConnectError::internal(
                "The method does not know who calls.",
            ));
        };
        let question = Question {
            on,
            ..Question::new(caller, permission)
        };
        let said = self.ask(vec![question], known).await.map_err(|why| {
            let told = "Nobody can say now whether whoever calls may do this, so nothing was done. \
                        Try again later.";
            nobody_says(permission, &why, told)
        })?;
        match said.first() {
            Some(said) if said.is_yes => Ok(()),
            Some(said) => Err(refuse(permission, &said.why)),
            None => Err(refuse(permission, "")),
        }
    }

    /// Refuses a method that says nothing where another one of its contract names what it needs: it may
    /// have been forgotten.
    fn beside_others(&self, method: &Method, speaks: bool) -> Result<(), String> {
        let contract = method.service().rsplit_once('.');
        let contract = contract.map_or("", |(contract, _)| contract).to_owned();
        let mut contracts = self
            .contracts
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let others = contracts.entry(contract).or_default();
        let path = Some(method.path.clone());
        if speaks {
            if let Some(silent) = &others.is_silent {
                return Err(format!(
                    "it says what whoever calls needs, and {silent} does not: (unisono.authz.v1.to_call)"
                ));
            }
            others.speaks = path;
        } else {
            if let Some(speaks) = &others.speaks {
                return Err(format!(
                    "it does not say what whoever calls needs, and {speaks} does: \
                     (unisono.authz.v1.to_call)"
                ));
            }
            others.is_silent = path;
        }
        Ok(())
    }
}

/// Refuses a permission on one thing where nobody could say which one it is.
fn wrong_thing(method: &Method, call: &ToCall) -> Result<(), String> {
    let Some(on) = call.on.as_option() else {
        return Ok(());
    };
    if call.permission().is_none() {
        return Err("it needs nothing, and says on what: (unisono.authz.v1.to_call)".to_owned());
    }
    if on.r#type.as_deref().unwrap_or_default().is_empty() {
        return Err(
            "it needs a permission on a thing and does not say of which kind it is".to_owned(),
        );
    }
    let field = on.id.as_deref().unwrap_or_default();
    if method.input_field(field).is_none() {
        return Err(format!(
            "it needs a permission on {field:?}, and its input has no such text or whole number that \
             always counts"
        ));
    }
    let is_listed = method.option(&TOOL) == Some(true) || method.option(&EVENT).is_some();
    if is_listed && method.option(&TO_SEE).is_none() {
        return Err(
            "it needs a permission on one thing, and does not say who sees it: (unisono.authz.v1.to_see)"
                .to_owned(),
        );
    }
    Ok(())
}

#[async_trait]
impl Interceptor for Authz {
    /// Asks for a permission that is one for everything, before the call is read.
    async fn intercept_head(&self, head: &mut RequestHead<'_>) -> Result<(), ConnectError> {
        let known = head.extensions();
        // At the address of MCP there is none: a tool that is called comes after it.
        let Some(method) = known.get::<Arc<Method>>() else {
            return Ok(());
        };
        let Some(call) = method.option(&TO_CALL) else {
            return Ok(());
        };
        match (call.permission(), call.on.as_option()) {
            (Some(permission), None) => self.may_call(known, permission, None).await,
            // The one on a thing is asked for when the input is read.
            (Some(_), Some(_)) | (None, _) => Ok(()),
        }
    }

    /// Asks for a permission on one thing, which the input names.
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let known = request.ctx.extensions();
        let method = known.get::<Arc<Method>>();
        let method = method.ok_or_else(|| ConnectError::internal("The method is not known."))?;
        let call = method.option(&TO_CALL).unwrap_or_default();
        if let (Some(permission), Some(on)) = (call.permission(), call.on.as_option()) {
            let name = on.id.as_deref().unwrap_or_default();
            let id = match method.input_field(name) {
                Some(field) => field.text(&request.payload)?,
                None => None,
            };
            let Some(id) = id.filter(|id| !id.is_empty()) else {
                // Whoever decides could take a question without it for one about everything.
                let why = format!("the input does not say in {name} what it is about");
                return Err(refuse(permission, &why));
            };
            let on = Thing::new(on.r#type.clone().unwrap_or_default(), id);
            self.may_call(known, permission, Some(on)).await?;
        }
        next.run(request).await
    }
}

#[async_trait]
impl Extension for Authz {
    fn options(&self) -> &'static [&'static str] {
        &["unisono.authz.v1.to_call", "unisono.authz.v1.to_see"]
    }

    /// Refuses a method whose contract could mean more than one thing.
    fn check(&self, method: &Method) -> Result<(), String> {
        let (call, see) = (method.option(&TO_CALL), method.option(&TO_SEE));
        let is_for_all = method.option(&CALLERS) == Some(ANYONE);
        if call.as_ref().is_some_and(ToCall::is_unnamed) {
            return Err("it names no permission: (unisono.authz.v1.to_call)".to_owned());
        }
        if see.as_ref().is_some_and(ToSee::is_unnamed) {
            return Err("it names no permission: (unisono.authz.v1.to_see)".to_owned());
        }
        let needs_one = call.as_ref().and_then(ToCall::permission).is_some()
            || see.as_ref().and_then(ToSee::permission).is_some();
        if is_for_all && needs_one {
            return Err(
                "it needs a permission and lets everybody in, also who has none".to_owned(),
            );
        }
        match (&call, &see) {
            (Some(call), _) => wrong_thing(method, call)?,
            // Nobody is asked who calls it, so nothing was forgotten.
            (None, None) if is_for_all => return Ok(()),
            (None, Some(_)) if !is_for_all => {
                return Err(
                    "it says who sees it, and not what whoever calls needs: (unisono.authz.v1.to_call)"
                        .to_owned(),
                );
            }
            (None, _) => {}
        }
        self.beside_others(method, call.is_some() || see.is_some())
    }

    /// Leaves out what the caller has no permission to see. Who is not known has none, and sees what
    /// needs none.
    async fn visible_in_mcp(
        &self,
        asking: &Extensions,
        mut methods: Vec<Arc<Method>>,
    ) -> Result<Vec<Arc<Method>>, ConnectError> {
        let mut permissions: Vec<String> = Vec::new();
        for permission in methods
            .iter()
            .filter_map(|method| permission_to_see(method))
        {
            if !permissions.contains(&permission) {
                permissions.push(permission);
            }
        }
        let has = match asking.get::<Caller>() {
            Some(caller) if !permissions.is_empty() => {
                let questions = permissions.iter().map(|permission| Question {
                    to_see: true,
                    ..Question::new(caller.clone(), permission)
                });
                let said = self.ask(questions.collect(), asking).await;
                let said = said.map_err(|why| {
                    let told = "Nobody can say now what whoever asks may see. Try again later.";
                    nobody_says(&permissions.join(" "), &why, told)
                })?;
                let said = permissions.into_iter().zip(said);
                said.filter_map(|(permission, said)| {
                    // Else nobody could find out why an agent lacks a tool.
                    if !said.is_yes && !said.why.is_empty() {
                        info!(permission, why = said.why, "not shown");
                    }
                    said.is_yes.then_some(permission)
                })
                .collect()
            }
            _ => Vec::new(),
        };
        methods.retain(|method| {
            permission_to_see(method).is_none_or(|permission| has.contains(&permission))
        });
        Ok(methods)
    }
}
