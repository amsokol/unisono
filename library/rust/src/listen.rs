//! A component that hears the events of another one.

use std::{
    error::Error,
    future::pending,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use connectrpc::ConnectError;
use tokio::time::timeout;
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

use crate::{Event, Neighbour, Program, StartError, hearing::Hearing};

/// Hears the events of a neighbour. The program asks what is new since its mark, and the three
/// functions keep that mark and do the work. Each listener has a mark of its own: two that share one
/// lose events, because one moves it past what the other has not heard. Whoever wants other events with
/// `only` begins with another mark.
///
/// ```ignore
/// impl unisono::Listener<ListReturnedBooks> for Notices {
///     type Error = std::io::Error;
///
///     async fn mark(&self) -> Result<Option<String>, Self::Error> { … }
///     async fn heard(&self, after: &str, news: ListReturnedBooksResponse) -> Result<bool, Self::Error> { … }
///     async fn begin(&self, after: Option<&str>, mark: &str) -> Result<bool, Self::Error> { … }
/// }
/// ```
///
/// Several copies of a program may run with the same mark. All of them get the same events, and the one
/// that moves the mark first has done the work.
///
/// Each function runs in the task of the listener, so what stood around it, such as a `task_local`, is
/// there, and it calls neighbours in the name that the listener was given. It is dropped at an `await`
/// when the longest time for a call is over, see
/// [`Program::with_time_for_a_call`]. When the listener is told to stop, `heard` and `begin` are carried
/// to their end. An error, and a panic, is written into the log, of an error its type and not its words.
/// Then the program tries again, after a second and then after longer pauses, up to a minute, for as long
/// as it takes. So it does not go past an event that fails: only `heard` can say that one is to be left
/// out, and move the mark.
pub trait Listener<Told: Event>: Send + Sync + 'static {
    /// Why one of the functions could not do its part.
    type Error: Error + Send + Sync + 'static;

    /// Which events it wants, by the fields of the question. By itself it wants all. `after` and `limit`
    /// are not its to say.
    fn only(&self) -> Told::Input {
        Told::Input::default()
    }

    /// How many events come at once at most. By itself it is as many as the contract allows. After an
    /// error it is one, and then more again.
    fn limit(&self) -> u32 {
        Told::MOST
    }

    /// How long the program waits after an answer that was not full before it asks again. By itself it is
    /// a second. After a full one it asks at once.
    fn every(&self) -> Duration {
        Duration::from_secs(1)
    }

    /// The mark that is kept, and none when there is none yet.
    fn mark(&self) -> impl Future<Output = Result<Option<String>, Self::Error>> + Send;

    /// Does the work for these events, and moves the mark from `after` to that of the news, both in one
    /// transaction. It moves it only from there, and says whether it has: when another copy of the
    /// program was faster, the mark stands elsewhere, the work is undone and it has not. The program then
    /// reads the mark and asks again. A database may send the transaction away because of another one,
    /// `40001` and `40P01` of SQL. That is no failure and no answer yet: this function does it once more,
    /// until its time is over. There may be no events: then only the mark goes on.
    fn heard(
        &self,
        after: &str,
        news: Told::Answer,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Keeps the first mark, and looks how things stand now: what was before it nobody will tell. The
    /// mark was taken before that, so nothing is missed in between, and what comes may be known already.
    /// It is asked too when the neighbour no longer knows the mark `after`, and there is none the first
    /// time. It says whether it has moved the mark, as [`Self::heard`] does.
    fn begin(
        &self,
        after: Option<&str>,
        mark: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;
}

impl<Told: Event, Shared: Listener<Told>> Listener<Told> for Arc<Shared> {
    type Error = Shared::Error;

    fn only(&self) -> Told::Input {
        Shared::only(self)
    }

    fn limit(&self) -> u32 {
        Shared::limit(self)
    }

    fn every(&self) -> Duration {
        Shared::every(self)
    }

    fn mark(&self) -> impl Future<Output = Result<Option<String>, Self::Error>> + Send {
        Shared::mark(self)
    }

    fn heard(
        &self,
        after: &str,
        news: Told::Answer,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        Shared::heard(self, after, news)
    }

    fn begin(
        &self,
        after: Option<&str>,
        mark: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send {
        Shared::begin(self, after, mark)
    }
}

/// In whose name a program calls its neighbours when nobody has called it. That of a program that signs
/// in is its `unisono_auth::OwnToken`.
pub trait Identity: Clone + Send + Sync + 'static {
    /// Does this work so.
    fn during<Work>(&self, work: Work) -> impl Future<Output = Work::Output> + Send
    where
        Work: Future<Output: Send> + Send;
}

/// An [`Identity`] for a neighbour that answers strangers too. One that does not says so, and then
/// nothing is heard.
#[derive(Clone, Copy, Debug, Default)]
pub struct Nobody;

impl Identity for Nobody {
    async fn during<Work>(&self, work: Work) -> Work::Output
    where
        Work: Future<Output: Send> + Send,
    {
        work.await
    }
}

/// Why a listener hears no more.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ListenError {
    /// It could hear nothing from the beginning.
    #[error(transparent)]
    Start(#[from] StartError),
    /// The neighbour refuses the question itself, such as for a book that it does not have.
    #[error("the neighbour refuses what the listener asks: {0}")]
    Refused(#[source] ConnectError),
}

/// Before a neighbour that has refused a question is asked the same again.
const AGAIN: Duration = Duration::from_mins(1);

impl Program {
    /// Lets the program hear an event of a neighbour for as long as [`Self::serve`] answers, in this
    /// name. An application with a server of its own, which does not call `serve`, hears by
    /// [`Self::listen_until`]. The method that tells the event says which one:
    ///
    /// ```ignore
    /// program.listen::<ListReturnedBooks>(&own, &books, notices)?;
    /// ```
    ///
    /// When the neighbour refuses the question itself, such as for a book that it does not have, the log
    /// says so, and the program asks again after a minute: [`Self::listen_until`] gives that error to
    /// whoever has begun it.
    ///
    /// # Errors
    ///
    /// When the listener is not whole, or when the program was not given the contract of the method.
    pub fn listen<Told: Event>(
        &self,
        own: &impl Identity,
        neighbour: &Neighbour,
        listener: impl Listener<Told>,
    ) -> Result<(), StartError> {
        let hearing = Hearing::<Told, _, _>::new(self, own.clone(), neighbour.clone(), listener)?;
        let hearing = Arc::new(hearing);
        // It stands among the listeners itself, so to hold them would hold all of it for ever.
        let tracker = self.listeners.at_work.clone();
        self.listeners.add(Arc::new(move |running| {
            let hearing = Arc::clone(&hearing);
            let at_work = tracker.token();
            let hears = async move {
                while let Err(refused) = hearing.until(&running).await {
                    hearing.is_refused(&refused, AGAIN);
                    // It ends sooner when the program stops.
                    let _ = timeout(AGAIN, running.cancelled()).await;
                }
                drop(at_work);
            };
            drop(tokio::spawn(hears));
        }));
        Ok(())
    }

    /// Hears an event of a neighbour until `stop` ends, or the program stops. So an application for many
    /// organisations has one listener for each, and begins and ends them while it runs. All of it runs in
    /// the task of whoever calls, so what stands around it, such as a `task_local`, is there for the
    /// question and for all three functions. One that ends or fails touches no other.
    ///
    /// ```ignore
    /// let hears = program.listen_until::<ListReturnedBooks>(stop, &own, &books, notices);
    /// ORGANISATION.scope(organisation, hears).await?;
    /// ```
    ///
    /// It comes back when the work that has begun is done, and [`Self::serve`] waits for it. Whoever drops
    /// it instead breaks that work off.
    ///
    /// # Errors
    ///
    /// At once for what [`Self::listen`] refuses, and later when the neighbour refuses the question
    /// itself, `not_found` or `invalid_argument`: to ask again would change nothing. When the neighbour is
    /// away, does not let the program in or has not got the method, it goes on trying, because that may be
    /// over soon, as when programs are replaced.
    pub async fn listen_until<Told: Event>(
        &self,
        stop: impl Future<Output = ()> + Send,
        own: &impl Identity,
        neighbour: &Neighbour,
        listener: impl Listener<Told>,
    ) -> Result<(), ListenError> {
        let hearing = Hearing::<Told, _, _>::new(self, own.clone(), neighbour.clone(), listener)?;
        let (until, _at_work) = self.listeners.enter();
        let hears = hearing.until(&until);
        let told = async {
            stop.await;
            until.cancel();
            // The listener says when it has done its work.
            pending::<()>().await;
        };
        tokio::select! {
            ended = hears => ended.map_err(ListenError::Refused),
            () = told => Ok(()),
        }
    }
}

impl<Told: Event, By: Listener<Told>, Own: Identity> Hearing<Told, By, Own> {
    /// Refuses a listener that could hear nothing.
    fn new(
        program: &Program,
        own: Own,
        neighbour: Neighbour,
        listener: By,
    ) -> Result<Self, StartError> {
        let path = Told::SPEC.procedure;
        let Some(method) = program.methods.get(path).cloned() else {
            return Err(StartError::UnknownMethod(
                path.trim_start_matches('/').to_owned(),
            ));
        };
        let refuse = |why| {
            Err(StartError::Listener {
                method: path.to_owned(),
                why,
            })
        };
        let (only, limit, every) = (listener.only(), listener.limit(), listener.every());
        if !(1..=Told::MOST).contains(&limit) {
            let most = Told::MOST;
            return refuse(format!(
                "it takes {limit} events at once, and the contract allows from 1 to {most}"
            ));
        }
        if every.is_zero() {
            return refuse("it cannot ask again without a pause".to_owned());
        }
        if !Told::is_new(&only) {
            return refuse(
                "`only` says which events it wants, and not `after` or `limit`: those the program says \
                 itself"
                    .to_owned(),
            );
        }
        Ok(Self {
            extensions: Arc::clone(&program.extensions),
            at_most: program.bounds.at_most,
            method,
            most: limit,
            every,
            only,
            own,
            neighbour,
            listener,
        })
    }
}

type Starts = Arc<dyn Fn(CancellationToken) + Send + Sync>;

/// Those of a program.
#[derive(Default)]
pub(crate) struct Listeners {
    at_work: TaskTracker,
    those: Mutex<Those>,
}

#[derive(Default)]
struct Those {
    /// The ones that hear for as long as the program answers.
    all: Vec<Starts>,
    /// At how many addresses it does.
    serves: usize,
    /// Ends when the program stops. It is made anew when it answers again.
    running: CancellationToken,
}

impl Listeners {
    fn those(&self) -> MutexGuard<'_, Those> {
        self.those.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets one more hear, at once when the program answers already.
    fn add(&self, one: Starts) {
        let mut those = self.those();
        if those.serves > 0 {
            one(those.running.clone());
        }
        those.all.push(one);
    }

    /// Lets all of them hear until what it gives ends.
    pub(crate) fn begin(self: &Arc<Self>) -> Listening {
        let mut those = self.those();
        those.serves += 1;
        if those.serves == 1 {
            if those.running.is_cancelled() {
                those.running = CancellationToken::new();
            }
            for one in &those.all {
                one(those.running.clone());
            }
        }
        Listening {
            those: Arc::clone(self),
            has_ended: AtomicBool::new(false),
        }
    }

    /// Counts one that somebody else has begun. It ends with the program too.
    fn enter(&self) -> (CancellationToken, TaskTrackerToken) {
        (self.those().running.child_token(), self.at_work.token())
    }

    /// Whether the program answers nowhere any more.
    pub(crate) fn have_stopped(&self) -> bool {
        self.those().running.is_cancelled()
    }

    /// Whether one is still at work.
    pub(crate) fn are_at_work(&self) -> bool {
        !self.at_work.is_empty()
    }

    /// Waits until none is at work any more.
    pub(crate) async fn all_done(&self) {
        self.at_work.close();
        self.at_work.wait().await;
    }
}

/// The time in which a program answers at one address.
pub(crate) struct Listening {
    those: Arc<Listeners>,
    has_ended: AtomicBool,
}

impl Listening {
    /// Tells the listeners to stop, when the program answers nowhere else.
    pub(crate) fn end(&self) {
        if self.has_ended.swap(true, Relaxed) {
            return;
        }
        let mut those = self.those.those();
        those.serves -= 1;
        if those.serves == 0 {
            those.running.cancel();
        }
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.end();
    }
}
