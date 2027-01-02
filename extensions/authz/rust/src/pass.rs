//! What whoever calls may do in this program, for as long as the work of one call lasts.

use std::{
    any::Any,
    collections::HashMap,
    panic::{AssertUnwindSafe, resume_unwind},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
};

use futures_util::{
    FutureExt as _, TryFutureExt as _,
    future::{BoxFuture, Shared, WeakShared},
};
use http::Extensions;
use unisono::log::Trace;
use unisono_auth::Caller;

use crate::{Asks, Decides, Decision, Question, lock};

/// A pass goes from component to component through the memory and has no form in bytes: nothing that
/// comes over the network can be one, and a neighbour in another program asks by itself.
pub(crate) struct Pass {
    /// It holds for nobody else, for nothing else, and not for another program in the same process.
    of: Arc<Decides>,
    caller: Caller,
    within: Option<String>,
    is_over: AtomicBool,
    answers: Mutex<Answers>,
}

/// What is said of each permission for everything.
type Said = HashMap<String, Decision>;

/// All who wait for an answer drive the question on, so it comes also when whoever has asked has hung up.
type Asking = BoxFuture<'static, Result<Arc<Said>, Broken>>;

/// With what the function of the application has panicked. It goes on in one of those who wait, and the
/// others ask anew. Inside of the question it would wake none of them.
type Broken = Arc<Mutex<Option<Box<dyn Any + Send>>>>;

#[derive(Default)]
struct Answers {
    said: Said,
    /// The question that is on its way. It is dropped when nobody waits for it any more.
    asking: Option<WeakShared<Asking>>,
}

/// The pass among the extensions of a call, for the calls that its work makes.
#[derive(Clone)]
pub(crate) struct Carried {
    pass: Arc<Pass>,
    /// Whether it was made in this call, and ends with its work.
    is_own: bool,
}

/// Ends a pass when the work of its call does, also when that is dropped.
pub(crate) struct Ends(Arc<Pass>);

impl Drop for Ends {
    fn drop(&mut self) {
        self.0.is_over.store(true, Relaxed);
    }
}

impl Carried {
    /// The pass of whoever has made this call: the one that came along with it, or a new one. Who calls,
    /// and within what, is what has been found out here, and not what whoever calls says.
    pub(crate) fn of(
        of: &Arc<Decides>,
        within: Option<String>,
        known: &Extensions,
    ) -> Option<Self> {
        let caller = known.get::<Caller>()?;
        let come = known.get::<Self>().and_then(Self::to_neighbour);
        let come = come.filter(|Self { pass, .. }| {
            Arc::ptr_eq(&pass.of, of) && pass.caller == *caller && pass.within == within
        });
        Some(come.unwrap_or_else(|| Self {
            pass: Arc::new(Pass {
                of: Arc::clone(of),
                caller: caller.clone(),
                within,
                is_over: AtomicBool::new(false),
                answers: Mutex::default(),
            }),
            is_own: true,
        }))
    }

    pub(crate) fn caller(&self) -> &Caller {
        &self.pass.caller
    }

    /// What goes along to a neighbour in this program, and nothing when the work of the call is over: the
    /// stream that it has begun goes on, maybe for days.
    pub(crate) fn to_neighbour(&self) -> Option<Self> {
        (!self.pass.is_over.load(Relaxed)).then(|| Self {
            pass: Arc::clone(&self.pass),
            is_own: false,
        })
    }

    /// Ends the pass when it is dropped, if this is the call in which it was made.
    pub(crate) fn ends(&self) -> Option<Ends> {
        self.is_own.then(|| Ends(Arc::clone(&self.pass)))
    }

    /// Whether whoever calls has this permission on everything. The first who needs to know asks for all
    /// that there are, and those who come meanwhile wait for the same answer. What is none is not kept, and
    /// whoever needs to know next asks again.
    pub(crate) async fn says(&self, permission: &str, known: &Extensions) -> Decision {
        let pass = &self.pass;
        loop {
            let (asking, is_first) = {
                let mut answers = lock(&pass.answers);
                if let Some(said) = answers.said.get(permission) {
                    return said.clone();
                }
                let asking = answers.asking.as_ref().and_then(WeakShared::upgrade);
                asking.map_or_else(
                    || {
                        let asking = pass.asks(permission, known);
                        answers.asking = asking.downgrade();
                        (asking, true)
                    },
                    |asking| (asking, false),
                )
            };
            let said = asking.clone().await;
            {
                let mut answers = lock(&pass.answers);
                let last = answers.asking.as_ref().and_then(WeakShared::upgrade);
                if last.is_some_and(|last| last.ptr_eq(&asking)) {
                    answers.asking = None;
                    let kept = said.iter().flat_map(|said| said.iter());
                    let kept = kept.filter(|(_, one)| one.is_one());
                    let kept = kept.map(|(name, one)| (name.clone(), one.clone()));
                    answers.said.extend(kept);
                }
            }
            let said = match said {
                Ok(said) => said,
                Err(broken) => {
                    let broken = lock(&broken).take();
                    if let Some(broken) = broken {
                        resume_unwind(broken);
                    }
                    continue;
                }
            };
            match said.get(permission) {
                Some(said) => return said.clone(),
                None if is_first => return Decision::none(),
                // Whoever decides takes one permission at a time, and that was another one.
                None => {}
            }
        }
    }
}

impl Pass {
    fn asks(&self, permission: &str, known: &Extensions) -> Shared<Asking> {
        let (of, needed) = (Arc::clone(&self.of), [permission.to_owned()]);
        let asked_for = if known.get::<Asks>().is_some() {
            needed.iter().cloned().collect()
        } else {
            of.named()
        };
        let question = Question {
            within: self.within.clone(),
            ..Question::new(self.caller.clone(), asked_for)
        };
        let chain = known.get::<Trace>().cloned();
        let said = async move { Arc::new(of.ask(&question, &needed, chain.as_ref()).await) };
        let said = AssertUnwindSafe(said).catch_unwind();
        said.map_err(|broken| Arc::new(Mutex::new(Some(broken))))
            .boxed()
            .shared()
    }
}
