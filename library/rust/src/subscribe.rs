//! One component publishes data, and another one in the same program has subscribed to them.

use std::{
    any::{Any, TypeId, type_name},
    collections::{HashMap, VecDeque},
    error::Error,
    fmt,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering::AcqRel, Ordering::Relaxed},
    },
    time::Duration,
};

use buffa::{Message, MessageName};
use connectrpc::{ConnectError, ErrorCode};
use futures_util::{FutureExt as _, future::BoxFuture, future::join_all};
use http::Extensions;
use tokio::{
    runtime::Handle,
    sync::{OwnedSemaphorePermit, Semaphore},
    task::{JoinHandle, yield_now},
    time::{Instant, sleep, timeout},
};
use tokio_util::task::{TaskTracker, task_tracker::TaskTrackerToken};
use tracing::{Instrument as _, error, warn};

use crate::{
    Delivery, Extension, Neighbour, Program, StartError,
    connections::unreached,
    current::{self, Call},
    follow::{End, Followers},
    log::Trace,
    places::Places,
    problem,
};

/// How many messages a subscriber may have before it, beside the one that it is at.
const TO_DO: usize = 1000;

/// How long whoever publishes waits for a place among them. They may have a place of the program
/// meanwhile, and somebody who waits for the answer.
const FOR_A_PLACE: Duration = Duration::from_secs(1);

/// How long the log hears no more of the same of one subscriber.
const A_LINE: Duration = Duration::from_secs(1);

/// Gives data to whoever has subscribed to them in the same program. The program makes it with
/// [`Program::publisher`], and the component gets it when it is made. The default one reaches nobody:
/// take it for a test of the component alone.
pub struct Publisher<Data>(Option<Arc<Publication<Data>>>);

impl<Data> Clone for Publisher<Data> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<Data> Default for Publisher<Data> {
    fn default() -> Self {
        Self(None)
    }
}

impl<Data: MessageName> fmt::Debug for Publisher<Data> {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.debug_tuple("Publisher").field(&Data::FULL_NAME).finish()
    }
}

impl<Data: Message + MessageName + 'static> Publisher<Data> {
    /// Gives these data to each subscriber, and does not wait until any of them has done anything with
    /// them:
    ///
    /// ```ignore
    /// transaction.commit().await?;
    /// self.returned.publish(returned).await;
    /// ```
    ///
    /// What one task publishes comes in its order. A subscriber may have 1000 messages before it. When
    /// one has as many, this waits for a place, for a second at most and no longer than the call lasts
    /// that publishes. All the others have the data before that. Without a place they are lost for that
    /// one, and the log says so. When the second has brought none, nobody waits for that subscriber again
    /// until it has a place. That nobody waits for the call any more loses nothing alone.
    ///
    /// Nothing is kept: a program that is killed loses what was not done yet. What must not be lost
    /// belongs into a database of the application.
    ///
    /// # Panics
    ///
    /// Outside of a runtime of Tokio.
    pub async fn publish(&self, data: Data) {
        let Some(publication) = &self.0 else { return };
        let (data, trace) = (Arc::new(data), current::current().known.get().cloned());
        let waits: Vec<_> = publication
            .subscribers()
            .into_iter()
            .filter_map(|queue| queue.take(Arc::clone(&data), trace.clone()))
            .collect();
        join_all(waits.into_iter().map(Waiting::for_a_place)).await;
    }
}

/// Gets what a neighbour in the same program publishes: [`Program::subscribe`].
///
/// ```ignore
/// impl unisono::Subscriber<ReturnedBook> for Letters {
///     type Error = LettersError;
///
///     async fn receive(&self, returned: &ReturnedBook) -> Result<(), LettersError> { … }
/// }
/// ```
pub trait Subscriber<Data>: Send + Sync + 'static {
    /// Why it could not do its work.
    type Error: Error + Send + Sync + 'static;

    /// Gets one message after the other, each once, and beside all calls: in nobody's name, and for as
    /// long as a call may take. Then it is dropped at an `await`.
    ///
    /// # Errors
    ///
    /// An error, as a panic, is a line in the log, which has the type of an error and not its words. Then
    /// the next message comes.
    fn receive(&self, data: &Data) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

impl<Data: Sync, Shared: Subscriber<Data>> Subscriber<Data> for Arc<Shared> {
    type Error = Shared::Error;

    async fn receive(&self, data: &Data) -> Result<(), Self::Error> {
        Shared::receive(self, data).await
    }
}

impl Program {
    /// What a component of this program publishes these messages with. It is given before anybody can
    /// subscribe to them: `Shelf::new(program.publisher::<ReturnedBook>()?)`.
    ///
    /// # Errors
    ///
    /// When it was given already: a message has one publisher in a program.
    pub fn publisher<Data>(&self) -> Result<Publisher<Data>, StartError>
    where
        Data: Message + MessageName + 'static,
    {
        let publication = Arc::new(Publication(Mutex::default()));
        let all = &mut *locked(&self.subscriptions.published);
        if all.contains_key(&TypeId::of::<Data>()) {
            return Err(StartError::TwoPublishers(Data::FULL_NAME));
        }
        all.insert(TypeId::of::<Data>(), Arc::clone(&publication) as _);
        Ok(Publisher(Some(publication)))
    }

    /// Lets the subscriber get what a neighbour in this program publishes from now on. The neighbour is
    /// named by the way to it: `program.subscribe::<ReturnedBook>(&to_books, letters)?`, and
    /// [`Self::nearby`] gives `to_books`. It keeps the times that the program has now, so set them before.
    /// [`Self::serve`] ends when the subscriber has done all that was published.
    ///
    /// Whether that neighbour is the one that publishes them nobody checks: name the right one, for it
    /// will matter when the two live in two programs.
    ///
    /// # Errors
    ///
    /// When the neighbour is not in this program, which is not built yet, or when nobody publishes this
    /// message.
    pub fn subscribe<Data>(
        &self,
        publishes: &Neighbour,
        subscriber: impl Subscriber<Data>,
    ) -> Result<(), StartError>
    where
        Data: Message + MessageName + 'static,
    {
        if !publishes.is_in(self) {
            return Err(StartError::SubscribesElsewhere(Data::FULL_NAME));
        }
        let publication = locked(&self.subscriptions.published)
            .get(&TypeId::of::<Data>())
            .and_then(|one| Arc::clone(one).downcast::<Publication<Data>>().ok());
        let publication = publication.ok_or(StartError::NobodyPublishes(Data::FULL_NAME))?;
        let queue = Arc::new(Queue::new(self, subscriber));
        locked(&self.subscriptions.full).push(Arc::clone(&queue.full));
        locked(&publication.0).push(queue);
        Ok(())
    }

    /// Waits until the subscribers of this program have done all that was published, also by one of them
    /// meanwhile. [`Self::serve`] does it by itself. It is for a test, and for a server of the
    /// application's own, when its calls have ended.
    pub async fn delivered(&self) {
        self.subscriptions.undone.wait().await;
        self.subscriptions.tells_the_rest();
    }
}

/// All subscriptions of a program.
pub(crate) struct Subscriptions {
    /// A [`Publication`] for each message that somebody publishes, by the type of the message.
    published: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
    /// What was published and is not done yet, for each subscriber.
    undone: TaskTracker,
    /// What the log hears of each subscriber.
    full: Mutex<Vec<Arc<Full>>>,
    /// At how many addresses the program answers.
    serving: AtomicUsize,
}

impl Default for Subscriptions {
    fn default() -> Self {
        let undone = TaskTracker::new();
        // Whoever waits for it waits until it is empty.
        undone.close();
        Self {
            published: Mutex::default(),
            undone,
            full: Mutex::default(),
            serving: AtomicUsize::new(0),
        }
    }
}

impl Subscriptions {
    pub(crate) fn undone(&self) -> usize {
        self.undone.len()
    }

    /// The program ends, or somebody looks: the log hears now of what it would hear in a while.
    pub(crate) fn tells_the_rest(&self) {
        for one in &*locked(&self.full) {
            let rest = locked(&one.said).rest();
            if let Some(lost) = rest {
                one.has_lost(lost);
            }
        }
    }

    /// The program begins to answer at one more address.
    pub(crate) fn serves(self: &Arc<Self>) -> Serving {
        self.serving.fetch_add(1, AcqRel);
        Serving(Some(Arc::clone(self)))
    }
}

/// One address at which the program answers.
pub(crate) struct Serving(Option<Arc<Subscriptions>>);

impl Serving {
    /// It ends there, and tells whether that was the last address. Only the first time counts.
    pub(crate) fn ends(&mut self) -> bool {
        let all = self.0.take();
        all.is_some_and(|all| all.serving.fetch_sub(1, AcqRel) == 1)
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.ends();
    }
}

/// One message of a program, and who has subscribed to it.
struct Publication<Data>(Mutex<Vec<Arc<Queue<Data>>>>);

impl<Data> Publication<Data> {
    fn subscribers(&self) -> Vec<Arc<Queue<Data>>> {
        locked(&self.0).clone()
    }
}

/// What a subscriber does with one message.
type Receive<Data> =
    Box<dyn Fn(Arc<Data>) -> BoxFuture<'static, Result<(), Failure>> + Send + Sync>;

/// What one subscriber has before it. It has a task only while there is something.
struct Queue<Data> {
    receive: Receive<Data>,
    extensions: Arc<[Arc<dyn Extension>]>,
    places: Places,
    /// Not all the subscriptions: they hold the queue, and nobody would ever let go of both.
    undone: TaskTracker,
    at_most: Duration,
    /// The places that are free in it. Whoever waits for one gets it in turn.
    free: Arc<Semaphore>,
    /// From when somebody has waited for a place in vain until there is one again.
    is_stuck: AtomicBool,
    line: Mutex<Line<Data>>,
    full: Arc<Full>,
}

struct Line<Data> {
    waiting: VecDeque<Published<Data>>,
    /// The task that does them. One that has ended by itself left nothing here, and one that went with
    /// its runtime may have.
    work: Option<JoinHandle<()>>,
}

/// What the log hears of one subscriber when its queue is full.
struct Full {
    data: &'static str,
    subscriber: &'static str,
    said: Mutex<Said>,
}

#[derive(Default)]
struct Said {
    /// When the log was told last that somebody waits for a place.
    waits: Option<Instant>,
    /// How many messages had no place, and of how many of them it knows.
    lost: u64,
    told: u64,
    /// The task that tells of the next ones in a while.
    tells: Option<JoinHandle<()>>,
}

impl Said {
    /// How many were lost, when the log does not know it yet.
    fn rest(&mut self) -> Option<u64> {
        let is_more = self.lost > self.told;
        self.told = self.lost;
        is_more.then_some(self.lost)
    }
}

impl Full {
    /// Says, and not more often than the log wants to hear it, that somebody waits.
    fn warns(&self) {
        {
            let (now, mut said) = (Instant::now(), locked(&self.said));
            if said.waits.is_some_and(|last| now - last < A_LINE) {
                return;
            }
            said.waits = Some(now);
        }
        let Self {
            data, subscriber, ..
        } = self;
        warn!(
            data,
            subscriber, "the queue of a subscriber is full, and whoever publishes waits"
        );
    }

    /// Counts one more. The log hears of the first at once, and then of all together that come within a
    /// while.
    fn loses(self: &Arc<Self>, runtime: &Handle) {
        let rest = {
            let mut said = locked(&self.said);
            said.lost += 1;
            if goes_on(said.tells.as_ref()) {
                return;
            }
            said.tells = Some(runtime.spawn(Arc::clone(self).tells()));
            said.rest()
        };
        if let Some(lost) = rest {
            self.has_lost(lost);
        }
    }

    async fn tells(self: Arc<Self>) {
        loop {
            sleep(A_LINE).await;
            let rest = {
                let mut said = locked(&self.said);
                let rest = said.rest();
                if rest.is_none() {
                    said.tells = None;
                }
                rest
            };
            let Some(lost) = rest else { return };
            self.has_lost(lost);
        }
    }

    fn has_lost(&self, lost: u64) {
        let Self {
            data, subscriber, ..
        } = self;
        error!(
            data,
            subscriber, lost, "a subscriber has lost data: its queue is full"
        );
    }
}

/// Whether it goes on. It may have gone with its runtime.
fn goes_on(task: Option<&JoinHandle<()>>) -> bool {
    task.is_some_and(|task| !task.is_finished())
}

/// One message in the queue of one subscriber.
struct Published<Data> {
    data: Arc<Data>,
    /// The place of whoever has published it in the chain of calls.
    trace: Option<Trace>,
    left: Left,
    /// Its place in the queue, until the subscriber begins with it.
    place: Option<OwnedSemaphorePermit>,
}

/// As long as it is there, the program waits for the message when it stops.
struct Left {
    _undone: TaskTrackerToken,
    _at_work: TaskTrackerToken,
}

impl<Data: Message + MessageName + 'static> Queue<Data> {
    fn new(program: &Program, subscriber: impl Subscriber<Data>) -> Self {
        let subscriber = Arc::new(subscriber);
        let full = Full {
            data: Data::FULL_NAME,
            subscriber: name_of(&subscriber),
            said: Mutex::default(),
        };
        Self {
            full: Arc::new(full),
            receive: Box::new(move |data| {
                let subscriber = Arc::clone(&subscriber);
                let receives = async move { subscriber.receive(&data).await.map_err(Failure::of) };
                receives.boxed()
            }),
            extensions: Arc::clone(&program.extensions),
            places: program.places.clone(),
            undone: program.subscriptions.undone.clone(),
            at_most: program.bounds.at_most,
            free: Arc::new(Semaphore::new(TO_DO)),
            is_stuck: AtomicBool::new(false),
            line: Mutex::new(Line {
                waiting: VecDeque::new(),
                work: None,
            }),
        }
    }

    /// Puts it into the queue when there is a place, and else gives back what waits for one.
    fn take(self: Arc<Self>, data: Arc<Data>, trace: Option<Trace>) -> Option<Waiting<Data>> {
        let published = Published {
            data,
            trace,
            left: Left {
                // Somebody who waits for all to be done sees at no moment that nothing is left.
                _at_work: self.places.message(),
                _undone: self.undone.token(),
            },
            place: None,
        };
        let waiting = Waiting {
            runtime: Handle::current(),
            queue: self,
            published: Some(published),
        };
        waiting.take()
    }

    /// Lets a task begin when none is at work.
    fn put(self: &Arc<Self>, runtime: &Handle, published: Published<Data>) {
        let mut line = locked(&self.line);
        line.waiting.push_back(published);
        self.begins(runtime, &mut line);
        self.is_stuck.store(false, Relaxed);
    }

    /// Gives whether a task has begun, because none was at work.
    fn begins(self: &Arc<Self>, runtime: &Handle, line: &mut Line<Data>) -> bool {
        let is_needed = !line.waiting.is_empty() && !goes_on(line.work.as_ref());
        if is_needed {
            line.work = Some(runtime.spawn(Arc::clone(self).work()));
        }
        is_needed
    }

    async fn work(self: Arc<Self>) {
        while let Some(one) = self.next() {
            self.does(one).await;
            // A subscriber that waits for nothing would keep the thread from all others.
            yield_now().await;
        }
    }

    fn next(&self) -> Option<Published<Data>> {
        let mut line = locked(&self.line);
        let next = line.waiting.pop_front();
        if next.is_none() {
            line.work = None;
        }
        next
    }

    /// Lets the subscriber do one, in nobody's name. Only the place in the chain of calls is that of
    /// whoever has published it.
    async fn does(&self, one: Published<Data>) {
        let Published {
            data,
            trace,
            left,
            place,
        } = one;
        drop(place);
        let mut known = Extensions::new();
        if let Some(trace) = trace {
            known.insert(trace);
        }
        let (followers, span) = Followers::begin(&self.extensions, |extension| {
            // Nobody tries it again, so one that breaks keeps nothing from the subscriber.
            let follows = || {
                extension.follow_delivery(&mut Delivery {
                    data: Data::FULL_NAME,
                    subscriber: self.full.subscriber,
                    known: &mut known,
                })
            };
            catch_unwind(AssertUnwindSafe(follows)).unwrap_or_default()
        });
        let until = Some(std::time::Instant::now() + self.at_most);
        let receives = async {
            // What is dropped when the time is over may break too.
            let received = async { timeout(self.at_most, (self.receive)(data)).await };
            // Nobody touches again what a panic has left half done.
            let received = AssertUnwindSafe(received).catch_unwind().await;
            let received = match received {
                Ok(Ok(received)) => received,
                Ok(Err(_)) => Err(Failure::from(ConnectError::deadline_exceeded(
                    "It took too long.",
                ))),
                Err(_) => Err(Failure::from(ConnectError::internal(
                    "The subscriber broke.",
                ))),
            };
            if let Err(failure) = &received {
                self.says(failure);
            }
            let tells = || followers.ended(End::from(&received.map_err(|one| one.error)));
            let _ = catch_unwind(AssertUnwindSafe(tells));
        };
        current::during(Call { known, until }, receives)
            .instrument(span)
            .await;
        drop(left);
    }

    fn says(&self, failure: &Failure) {
        let (data, subscriber) = (Data::FULL_NAME, self.full.subscriber);
        if let Some(types) = failure.of {
            error!(data, subscriber, types, "a subscriber did not do its work");
            return;
        }
        let error = &failure.error;
        let (code, name) = (error.code.as_str(), problem::name(error));
        let (at, why) = unreached(error).unzip();
        error!(
            data,
            subscriber, code, name, at, why, "a subscriber did not do its work"
        );
    }
}

/// One message that has no place yet.
struct Waiting<Data: Message + MessageName + 'static> {
    runtime: Handle,
    queue: Arc<Queue<Data>>,
    published: Option<Published<Data>>,
}

impl<Data: Message + MessageName + 'static> Waiting<Data> {
    /// Takes a place when there is one, and asks nothing else: whoever has published may have gone.
    fn take(mut self) -> Option<Self> {
        if let Ok(place) = Arc::clone(&self.queue.free).try_acquire_owned() {
            self.goes_on(place);
            return None;
        }
        // When the runtime of the last task has ended, nobody else makes a place any more.
        let queue = &self.queue;
        if queue.begins(&self.runtime, &mut locked(&queue.line)) {
            queue.is_stuck.store(false, Relaxed);
        }
        Some(self)
    }

    fn goes_on(&mut self, place: OwnedSemaphorePermit) {
        if let Some(mut published) = self.published.take() {
            published.place = Some(place);
            self.queue.put(&self.runtime, published);
        }
    }

    /// Waits for one, in turn with all others who do.
    async fn for_a_place(mut self) {
        if self.queue.is_stuck.load(Relaxed) {
            return;
        }
        self.queue.full.warns();
        let place = Arc::clone(&self.queue.free).acquire_owned();
        if let Ok(Ok(place)) = timeout(FOR_A_PLACE, place).await {
            self.goes_on(place);
        } else {
            self.queue.is_stuck.store(true, Relaxed);
        }
    }
}

/// Nobody waits any more, or for too long. Without a place the message is lost for the one subscriber.
impl<Data: Message + MessageName + 'static> Drop for Waiting<Data> {
    fn drop(&mut self) {
        if self.published.is_none() {
            return;
        }
        // It may have come at the same moment.
        if let Ok(place) = Arc::clone(&self.queue.free).try_acquire_owned() {
            self.goes_on(place);
            return;
        }
        self.queue.full.loses(&self.runtime);
    }
}

/// Why a subscriber did not do its work.
struct Failure {
    error: ConnectError,
    /// The type of what it gave, when that is no error of Connect: its words may quote the data.
    of: Option<&'static str>,
}

impl From<ConnectError> for Failure {
    fn from(error: ConnectError) -> Self {
        Self { error, of: None }
    }
}

impl Failure {
    fn of<Given: Error + Send + Sync + 'static>(given: Given) -> Self {
        of_connect(&given).map_or_else(
            || Self {
                of: Some(type_name::<Given>()),
                error: ConnectError::new(ErrorCode::Unknown, "").with_source(given),
            },
            Self::from,
        )
    }
}

/// The error of Connect that stands behind one of the subscriber, such as of a neighbour that it has
/// called.
fn of_connect(error: &(dyn Error + 'static)) -> Option<ConnectError> {
    if let Some(error) = error.downcast_ref::<ConnectError>() {
        return Some(error.clone());
    }
    of_connect(error.source()?)
}

/// Its type, so that the log can say who has subscribed.
fn name_of<Named>(_: &Arc<Named>) -> &'static str {
    let name = type_name::<Named>();
    let shared = name.strip_prefix("alloc::");
    shared
        .and_then(|name| name.split_once("::Arc<")?.1.strip_suffix('>'))
        .unwrap_or(name)
}

fn locked<Held>(of: &Mutex<Held>) -> MutexGuard<'_, Held> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}
