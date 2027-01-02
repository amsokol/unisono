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
//! No answer is a refusal. Whoever decides is asked once for a call from outside, and what they say goes
//! along with it from component to component inside of this program. It is kept no longer than that: a
//! permission that is taken away is gone with the next call.

mod authzen;
mod pass;
#[cfg(any(test, feature = "test_support"))]
pub mod test_support;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeSet, HashMap},
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use buffa::{
    Extension as ProtoOption,
    extension::codecs::{Bool, BytesCodec, EnumI32},
};
use connectrpc::{
    ConnectError, Interceptor, Next, RequestHead, async_trait,
    interceptor::{UnaryRequest, UnaryResponse},
};
use futures_util::{FutureExt as _, future::BoxFuture};
use http::Extensions;
use tracing::{error, info, warn};
use unisono::{Extension, Follow, Method, Outgoing, knowing, log::Trace, unhurried};
use unisono_auth::{Caller, OwnToken};
use unisono_question::{LONGEST, whole};

use crate::{
    authzen::Service,
    generated::{
        __buffa::oneof::{to_call::Right as ToCallRight, to_see::Right as ToSeeRight},
        TO_CALL, TO_SEE, ToCall, ToSee,
    },
    pass::Carried,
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

/// What is asked of whoever decides: which of these permissions whoever calls has.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Question {
    /// Who calls, or who wants a list.
    pub caller: Caller,
    /// Those that the contracts name, such as `loans.lend`, each once.
    pub permissions: Vec<String>,
    /// The one thing that the permission is about, and then there is one. Without it they are for
    /// everything.
    pub on: Option<Thing>,
    /// What the answer depends on besides the caller, such as for which of several libraries the call is,
    /// as the function says it that [`Authz::by_within`] was given.
    pub within: Option<String>,
    /// Whether the caller wants to know what there is, and not to call it. A contract may name the same
    /// permission for both.
    pub to_see: bool,
}

impl Question {
    /// Which of these permissions this caller has to call, on everything. A test of what an application
    /// gives to [`Authz::by`] makes one, and says the rest behind it.
    #[must_use]
    pub fn new(caller: Caller, permissions: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            caller,
            permissions: permissions.into_iter().map(Into::into).collect(),
            on: None,
            within: None,
            to_see: false,
        }
    }
}

/// What somebody has said of one permission. Why is for the log, and empty when nothing was said.
#[derive(Clone)]
enum Decision {
    Yes,
    No(String),
    /// They could not say it of this one.
    Nothing(String),
}

impl Decision {
    fn none() -> Self {
        Self::Nothing("nothing was said of it".to_owned())
    }

    const fn is_one(&self) -> bool {
        matches!(self, Self::Yes | Self::No(_))
    }

    fn why(&self) -> Option<&str> {
        match self {
            Self::Yes => None,
            Self::No(why) | Self::Nothing(why) => Some(why),
        }
    }
}

type Answer = BoxFuture<'static, Result<Vec<String>, String>>;

type Within = Box<dyn Fn(&Extensions) -> Option<String> + Send + Sync>;

/// Who decides.
enum Who {
    Service(Service),
    Application(Box<dyn Fn(Question) -> Answer + Send + Sync>),
}

struct Decides {
    who: Who,
    /// The methods that need a permission for everything, with it.
    needs: Mutex<Vec<(String, Method)>>,
}

/// Among what is known of a call while whoever decides is asked. They may ask a neighbour, which needs a
/// permission too. That one gets no pass, for it would wait for the answer that waits for it, and it asks for
/// its own permission alone: for all of them whoever decides would ask the neighbour again. So it is for all
/// that are called on the way.
#[derive(Clone)]
struct Asks;

/// The extension.
pub struct Authz {
    decides: Arc<Decides>,
    within: Within,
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
        let service = Service::new(settings)?;
        Ok(Self::with(|_| None, Who::Service(service)))
    }

    /// Asks this function in place of a service. It gives the names of those permissions in the question
    /// that the caller has, and an error when it cannot say so: then the call is refused as one that may
    /// be tried again. So it is when the function takes longer than 3 seconds, and what it does is dropped.
    /// One that it does not give is a refusal, also when it does not know it.
    ///
    /// It is asked once for a call, for all permissions for everything that the contracts of this program
    /// name, and its answer holds for the components behind it too. So the answer may depend only on what
    /// stands in the question. What else it depends on than who calls, such as for which of several
    /// libraries the call is, comes into it with [`by_within`](Self::by_within).
    ///
    /// For a permission on one thing, and for a list of MCP, it is asked by itself. It may call a component of
    /// this program, and is asked then for the one permission that the method there needs: that one it has to
    /// know without calling the same method. It calls in the name of whoever calls, or in that of the program
    /// with `own.during(…)` of an [`OwnToken`].
    pub fn by<Said, Why>(has: impl Fn(Question) -> Said + Send + Sync + 'static) -> Self
    where
        Said: Future<Output = Result<Vec<String>, Why>> + Send + 'static,
        Why: fmt::Display,
    {
        Self::by_within(|_| None, has)
    }

    /// As [`by`](Self::by), when the answer depends on more than who calls. The first function finds that
    /// among the extensions of the call, and it stands in the question.
    pub fn by_within<Said, Why>(
        within: impl Fn(&Extensions) -> Option<String> + Send + Sync + 'static,
        has: impl Fn(Question) -> Said + Send + Sync + 'static,
    ) -> Self
    where
        Said: Future<Output = Result<Vec<String>, Why>> + Send + 'static,
        Why: fmt::Display,
    {
        let has = move |question| {
            let said = has(question);
            async move { said.await.map_err(|why| why.to_string()) }.boxed()
        };
        Self::with(within, Who::Application(Box::new(has)))
    }

    fn with(
        within: impl Fn(&Extensions) -> Option<String> + Send + Sync + 'static,
        who: Who,
    ) -> Self {
        Self {
            decides: Arc::new(Decides {
                who,
                needs: Mutex::default(),
            }),
            within: Box::new(within),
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
fn refuse(caller: &Caller, permission: &str, why: &str) -> ConnectError {
    info!(permission, caller.id, caller.client, why, "refused");
    ConnectError::permission_denied("Whoever calls may not do this.")
}

fn nobody_says(caller: &Caller, permission: &str, why: &str, told: &str) -> ConnectError {
    warn!(
        permission,
        caller.id, caller.client, why, "nobody can say who may do this"
    );
    ConnectError::unavailable(told)
}

fn lock<Kept>(kept: &Mutex<Kept>) -> MutexGuard<'_, Kept> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the caller hears of a decision.
fn told(caller: &Caller, permission: &str, said: Decision) -> Result<(), ConnectError> {
    match said {
        Decision::Yes => Ok(()),
        Decision::No(why) => Err(refuse(caller, permission, &why)),
        Decision::Nothing(why) => {
            let told = "Nobody can say now whether whoever calls may do this, so nothing was done. \
                        Try again later.";
            Err(nobody_says(caller, permission, &why, told))
        }
    }
}

fn nobody_is_known(permission: &str) -> ConnectError {
    error!(
        permission,
        "nobody is known who could have a permission: the extension auth stands before authz"
    );
    ConnectError::internal("The method does not know who calls.")
}

impl Decides {
    /// The permissions for everything that the methods of this program name, in an order and each once.
    fn named(&self) -> BTreeSet<String> {
        let needs = lock(&self.needs);
        let here = needs.iter().filter(|(_, method)| method.is_here());
        here.map(|(permission, _)| permission.clone()).collect()
    }

    /// Asks which of the permissions in this question there are, and at least of those that are needed now.
    /// Of one that stands nowhere in the answer nothing was said.
    async fn ask(
        &self,
        question: &Question,
        needed: &[String],
        chain: Option<&Trace>,
    ) -> HashMap<String, Decision> {
        let said = async {
            match &self.who {
                Who::Service(service) => {
                    let chain = chain.map(|trace| trace.id.as_str());
                    service.decide(question, needed, chain).await
                }
                Who::Application(has) => {
                    // Others may wait for it longer than the call that it is asked in.
                    let names = unhurried(LONGEST, has(question.clone())).await;
                    let late = |_| "the function of the application took too long".to_owned();
                    let names = names.map_err(late)??;
                    let all = question.permissions.iter().map(|one| {
                        let said = if names.contains(one) {
                            Decision::Yes
                        } else {
                            Decision::No(String::new())
                        };
                        (one.clone(), said)
                    });
                    Ok(all.collect())
                }
            }
        };
        let said: Result<_, String> = knowing(Asks, said).await;
        said.unwrap_or_else(|why| {
            let all = question.permissions.iter();
            all.map(|one| (one.clone(), Decision::Nothing(why.clone())))
                .collect()
        })
    }
}

impl Authz {
    /// Refuses a method that says nothing where another one of its contract names what it needs: it may
    /// have been forgotten.
    fn beside_others(&self, method: &Method, speaks: bool) -> Result<(), String> {
        let contract = method.service().rsplit_once('.');
        let contract = contract.map_or("", |(contract, _)| contract).to_owned();
        let mut contracts = lock(&self.contracts);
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
        let known = head.extensions_mut();
        // At the address of MCP there is none: a tool that is called comes after it.
        let Some(method) = known.get::<Arc<Method>>().cloned() else {
            return Ok(());
        };
        let carried = Carried::of(&self.decides, (self.within)(known), known);
        match &carried {
            Some(carried) => known.insert(carried.clone()),
            None => known.remove(),
        };
        let Some(call) = method.option(&TO_CALL) else {
            return Ok(());
        };
        match (call.permission(), call.on.as_option()) {
            (Some(permission), None) => {
                let carried = carried.ok_or_else(|| nobody_is_known(permission))?;
                let said = carried.says(permission, known).await;
                told(carried.caller(), permission, said)
            }
            // The one on a thing is asked for when the input is read.
            (Some(_), Some(_)) | (None, _) => Ok(()),
        }
    }

    /// Asks for a permission on one thing, which the input names, and ends the pass with the work. That of
    /// a method that streams is over when it has begun, and what it calls later asks anew: it may go on for
    /// days.
    async fn intercept_unary(
        &self,
        request: UnaryRequest,
        next: Next<'_>,
    ) -> Result<UnaryResponse, ConnectError> {
        let known = request.ctx.extensions();
        let _ends = known.get::<Carried>().and_then(Carried::ends);
        let method = known.get::<Arc<Method>>();
        let method = method.ok_or_else(|| ConnectError::internal("The method is not known."))?;
        let call = method.option(&TO_CALL).unwrap_or_default();
        if let (Some(permission), Some(on)) = (call.permission(), call.on.as_option()) {
            let caller = known.get::<Caller>();
            let caller = caller.ok_or_else(|| nobody_is_known(permission))?;
            let name = on.id.as_deref().unwrap_or_default();
            let id = match method.input_field(name) {
                Some(field) => field.text(&request.payload)?,
                None => None,
            };
            let Some(id) = id.filter(|id| !id.is_empty()) else {
                // Whoever decides could take a question without it for one about everything.
                let why = format!("the input does not say in {name} what it is about");
                return Err(refuse(caller, permission, &why));
            };
            let question = Question {
                on: Some(Thing::new(on.r#type.clone().unwrap_or_default(), id)),
                within: (self.within)(known),
                ..Question::new(caller.clone(), [permission])
            };
            let asked = self
                .decides
                .ask(&question, &question.permissions, known.get());
            let said = asked.await.remove(permission);
            told(caller, permission, said.unwrap_or_else(Decision::none))?;
        }
        next.run(request).await
    }
}

#[async_trait]
impl Extension for Authz {
    /// Hands the pass over to a neighbour in this program.
    fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
        let nearby = call.nearby.as_mut()?;
        if let Some(asks) = call.answered.get::<Asks>() {
            nearby.insert(asks.clone());
        } else {
            nearby.insert(call.answered.get::<Carried>()?.to_neighbour()?);
        }
        None
    }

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
        if let Some(call) = call.as_ref().filter(|call| call.on.is_unset())
            && let Some(permission) = call.permission()
        {
            lock(&self.decides.needs).push((permission.to_owned(), method.clone()));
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
        let mut has = HashMap::new();
        if let Some(caller) = asking.get::<Caller>().filter(|_| !permissions.is_empty()) {
            let question = Question {
                within: (self.within)(asking),
                to_see: true,
                ..Question::new(caller.clone(), permissions)
            };
            let names = &question.permissions;
            has = self.decides.ask(&question, names, asking.get()).await;
            // One without an answer is not shown, and the others are.
            if !has.values().any(Decision::is_one) {
                let why = has.values().find_map(Decision::why).unwrap_or_default();
                let told = "Nobody can say now what whoever asks may see. Try again later.";
                return Err(nobody_says(caller, &names.join(" "), why, told));
            }
            for (permission, said) in &has {
                // Else nobody could find out why an agent lacks a tool.
                if let Some(why) = said.why().filter(|why| !why.is_empty()) {
                    info!(permission, caller.id, caller.client, why, "not shown");
                }
            }
        }
        methods.retain(|method| {
            permission_to_see(method)
                .is_none_or(|permission| matches!(has.get(&permission), Some(Decision::Yes)))
        });
        Ok(methods)
    }
}
