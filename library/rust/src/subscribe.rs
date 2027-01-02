//! Hears what a method of a neighbour streams, for as long as the program runs.

use std::{
    any::type_name,
    collections::HashMap,
    error::Error,
    io,
    net::SocketAddr,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use buffa::{DecodeOptions, HasMessageView, Message, MessageName};
use connectrpc::{
    ConnectError, ErrorCode, SpecOrigin, StreamType,
    client::{
        BoxFuture, CallOptions, ClientBody, ClientConfig, ClientTransport, ServerStream,
        call_server_stream,
    },
};
use futures_util::{FutureExt as _, future::pending};
use http::{Extensions, Request, Response};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    net::lookup_host,
    task::coop::consume_budget,
    time::{self, sleep, timeout},
};
use tokio_util::sync::{CancellationToken, DropGuard};
use tracing::{Instrument as _, error, info, warn};
use uuid::Uuid;

use crate::{
    Delivery, Neighbour, Program, Rpc,
    connections::{Body, unreached},
    current::{self, Call},
    follow::{End, Followers},
    places::Place,
    problem,
    stream::{Heard, Own},
};

/// How often a subscription looks for new copies of the neighbour.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// How long a stream has to last until the log takes it for one that is heard again.
const GOES_WELL: Duration = Duration::from_secs(10);

/// Gets what a method of a neighbour streams: [`Program::subscribe`].
///
/// ```ignore
/// impl unisono::Subscriber<WatchReturnsResponse> for Letters {
///     type Error = LettersError;
///
///     async fn receive(&self, news: &WatchReturnsResponse) -> Result<(), LettersError> { … }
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
    /// Asks a neighbour what one of its methods streams, and lets the subscriber get each message, for as
    /// long as the program runs. Whether the neighbour lives in this program or in another one, only the
    /// way to it says:
    ///
    /// ```ignore
    /// let to_books = program.nearby(&books); // or program.at(address)?
    /// program.subscribe::<WatchReturns>(&to_books, WatchReturnsRequest::default(), letters).await?;
    /// ```
    ///
    /// To a neighbour in this program it comes back when it listens, or with the error when the method
    /// refuses. It does not wait for one in another program. Every address that the name of that one has is
    /// heard, each over a connection of its own, and looked for every 5 seconds: give a name whose addresses
    /// are the copies themselves, such as that of a headless service of Kubernetes. Behind one address for
    /// all of them it hears one.
    ///
    /// A stream that ends with an error is asked for again after about a second, and what was published
    /// meanwhile is missing. One that the method ends by itself is over. What [`crate::knowing`] has told of
    /// whoever subscribes goes along with the question, as the token of the program does.
    /// [`Self::serve`] and [`Self::finish`] end all of it, when what was published in this program is done.
    ///
    /// # Errors
    ///
    /// That of the method when the neighbour is in this program, but for `unavailable`, which may pass, and
    /// `unimplemented` when the way to the neighbour goes over MCP.
    ///
    /// # Panics
    ///
    /// Outside of a runtime of Tokio.
    pub async fn subscribe<Method>(
        &self,
        to: &Neighbour,
        question: Method::Input,
        subscriber: impl Subscriber<Method::Answer>,
    ) -> Result<(), ConnectError>
    where
        Method: Rpc<
                Input: Message + Serialize + Clone,
                Answer: HasMessageView + MessageName + DeserializeOwned,
            >,
    {
        const {
            let streams = matches!(Method::SPEC.stream_type, StreamType::ServerStream);
            assert!(streams, "whoever subscribes needs a method that streams");
        }
        let elsewhere = to.elsewhere()?;
        // The call in which it subscribes ends before it does.
        let mut known = current::current().known;
        known.remove::<Place>();
        let its = Arc::new(Subscription::<Method, _> {
            program: self.clone(),
            to: to.clone(),
            question,
            known,
            subscriber,
        });
        if let Some((name, port)) = elsewhere {
            let of = name.clone();
            let finds = move || {
                let found = lookup_host((of.clone(), port));
                found.map(|found| Ok(of_one_kind(found?.collect())))
            };
            tokio::spawn(its.looks(name, finds));
            return Ok(());
        }
        let here = Hearing::new(to, None, self.ends.publishing.child_token())?;
        let asked = match its.asks(&here).await {
            // What may pass is tried again, as it is when the neighbour lives elsewhere.
            Err(why) if why.code != ErrorCode::Unavailable => return Err(why),
            asked => asked,
        };
        tokio::spawn(its.hears(here, asked));
        Ok(())
    }
}

/// One of the program to one method.
struct Subscription<Method: Rpc, Receives> {
    program: Program,
    to: Neighbour,
    question: Method::Input,
    /// What goes along with the question.
    known: Extensions,
    subscriber: Receives,
}

/// What a subscription has of its neighbour: of the one in this program, or of one copy of it at an
/// address.
struct Hearing {
    at: Option<SocketAddr>,
    way: Neighbour,
    config: ClientConfig,
    /// It is so while the stream lasts.
    is_heard: Arc<AtomicBool>,
    until: CancellationToken,
}

impl Hearing {
    fn new(
        of: &Neighbour,
        at: Option<SocketAddr>,
        until: CancellationToken,
    ) -> Result<Self, ConnectError> {
        let (way, config) = of.to_subscribe(at)?;
        let is_heard = Arc::default();
        Ok(Self {
            at,
            way,
            config,
            is_heard,
            until,
        })
    }
}

/// A copy of the neighbour that is heard, for as long as this is there.
struct Copy {
    is_heard: Arc<AtomicBool>,
    _ends: DropGuard,
}

impl<Method, Receives> Subscription<Method, Receives>
where
    Method: Rpc<
            Input: Message + Serialize + Clone,
            Answer: HasMessageView + MessageName + DeserializeOwned,
        >,
    Receives: Subscriber<Method::Answer>,
{
    const DATA: &'static str = <Method::Answer as MessageName>::FULL_NAME;

    /// Hears each copy of a neighbour that its name gives the address of.
    async fn looks<Finds>(self: Arc<Self>, name: String, finds: impl Fn() -> Finds)
    where
        Finds: Future<Output = io::Result<Vec<SocketAddr>>>,
    {
        let (data, subscriber) = (Self::DATA, name_of::<Receives>());
        let hearing = &self.program.ends.hearing;
        let (mut copies, mut known) = (HashMap::new(), None);
        loop {
            let Some(found) = hearing.run_until_cancelled(finds()).await else {
                return;
            };
            let why = found.as_ref().err().map(ToString::to_string);
            if why.is_some() && why != known {
                warn!(
                    data,
                    subscriber, name, why, "a neighbour is not found, and is looked for again"
                );
            }
            known = why;
            let found = found.unwrap_or_default();
            for &at in &found {
                if copies.contains_key(&at) {
                    continue;
                }
                info!(data, subscriber, name, address = %at.ip(), "a neighbour is asked");
                let until = hearing.child_token();
                match Hearing::new(&self.to, Some(at), until.clone()) {
                    Ok(one) => {
                        let is_heard = Arc::clone(&one.is_heard);
                        copies.insert(
                            at,
                            Copy {
                                is_heard,
                                _ends: until.drop_guard(),
                            },
                        );
                        let its = Arc::clone(&self);
                        tokio::spawn(async move {
                            let asked = its.asks(&one).await;
                            its.hears(one, asked).await;
                        });
                    }
                    Err(why) => Self::misses(Some(at), &Said::from(&why)),
                }
            }
            // One that is heard may still have something to say when its name is gone.
            copies.retain(|at, one| found.contains(at) || one.is_heard.load(Relaxed));
            if hearing
                .run_until_cancelled(sleep(LOOK_EVERY))
                .await
                .is_none()
            {
                return;
            }
        }
    }

    /// Hears the neighbour, and asks it again and again, until the program ends or the method ends its
    /// stream by itself.
    async fn hears(
        self: Arc<Self>,
        one: Hearing,
        mut asked: Result<Answers<Method::Answer>, ConnectError>,
    ) {
        let mut known = None;
        loop {
            let (begun, is_first) = (time::Instant::now(), known.is_none());
            let goes_well = async {
                if is_first {
                    // Nobody has missed it yet.
                    pending::<()>().await;
                }
                sleep(GOES_WELL).await;
                let (data, subscriber) = (Self::DATA, name_of::<Receives>());
                let address = one.at.map(|at| at.ip().to_string());
                info!(data, subscriber, address, "the neighbour is heard again");
                pending().await
            };
            let why = match asked {
                Ok(answers) => tokio::select! {
                    why = self.takes(&one, answers) => why,
                    never = goes_well => never,
                },
                Err(why) => Some(why),
            };
            one.is_heard.store(false, Relaxed);
            let Some(why) = why.as_ref().map(Said::from) else {
                return;
            };
            if one.until.is_cancelled() {
                return;
            }
            if known.as_ref() != Some(&why) || begun.elapsed() > GOES_WELL {
                Self::misses(one.at, &why);
                known = Some(why);
            }
            // Not all of them at the same moment, when a neighbour comes back.
            let random = Uuid::now_v7().as_u128() % 1000;
            let a_while = Duration::from_millis(500 + random as u64);
            let asks = async {
                sleep(a_while).await;
                self.asks(&one).await
            };
            let Some(again) = one.until.run_until_cancelled(asks).await else {
                return;
            };
            asked = again;
        }
    }

    async fn asks(&self, one: &Hearing) -> Result<Answers<Method::Answer>, ConnectError> {
        let heard = Arc::default();
        let way = Way(one.way.clone(), Arc::clone(&heard));
        let spec = Method::SPEC.with_origin(SpecOrigin::Client);
        let question = self.question.clone();
        let asks = call_server_stream(&way, &one.config, spec, question, CallOptions::default());
        // It is large, and a subscription would keep the room for it while it listens.
        let asks = Box::pin(asks);
        let call = Call {
            known: self.known.clone(),
            until: None,
        };
        let bounds = &self.program.bounds;
        let asked = timeout(bounds.at_most, current::during(call, asks)).await;
        let late = |_| ConnectError::deadline_exceeded("The neighbour does not begin its answer.");
        let mut answers = asked.map_err(late)??;
        let own = heard.take();
        if one.at.is_none() && own.is_none() {
            // The method has refused it.
            answers.message::<Method::Answer>().await?;
        }
        let reads = DecodeOptions::new()
            .with_max_message_size(bounds.message)
            .with_element_memory_limit(bounds.parts());
        Ok(Answers {
            own,
            from_network: answers,
            reads,
        })
    }

    /// Does one message after the other, and gives why no more of them come, when that is not as it
    /// should be.
    async fn takes(
        &self,
        one: &Hearing,
        mut answers: Answers<Method::Answer>,
    ) -> Option<ConnectError> {
        one.is_heard.store(true, Relaxed);
        loop {
            // A subscriber that waits for nothing would keep the thread from all others.
            consume_budget().await;
            match one.until.run_until_cancelled(answers.next()).await? {
                Ok(data) => self.does(&one.until, &data?).await,
                Err(why) => return Some(why),
            }
        }
    }

    /// Lets the subscriber do one, in nobody's name.
    async fn does(&self, until: &CancellationToken, data: &Method::Answer) {
        // The program waits for it when it stops, or it is not begun any more.
        let _at_work = self.program.places.message();
        if until.is_cancelled() {
            return;
        }
        let mut known = Extensions::new();
        let (followers, span) = Followers::begin(&self.program.extensions, |extension| {
            // Nobody tries it again, so one that breaks keeps nothing from the subscriber.
            let follows = || {
                extension.follow_delivery(&mut Delivery {
                    data: Self::DATA,
                    subscriber: name_of::<Receives>(),
                    known: &mut known,
                })
            };
            catch_unwind(AssertUnwindSafe(follows)).unwrap_or_default()
        });
        let at_most = self.program.bounds.at_most;
        let receives = async {
            // What is dropped when the time is over may break too.
            let received = async { timeout(at_most, self.subscriber.receive(data)).await };
            // Nobody touches again what a panic has left half done.
            let received = AssertUnwindSafe(received).catch_unwind().await;
            let received = match received {
                Ok(Ok(received)) => received.map_err(Failure::of),
                Ok(Err(_)) => Err(ConnectError::deadline_exceeded("It took too long.").into()),
                Err(_) => Err(ConnectError::internal("The subscriber broke.").into()),
            };
            if let Err(failure) = &received {
                Self::says(failure);
            }
            let tells = || followers.ended(End::from(&received.map_err(|one| one.error)));
            let _ = catch_unwind(AssertUnwindSafe(tells));
        };
        let until = Some(Instant::now() + at_most);
        let receives = current::during(Call { known, until }, receives);
        receives.instrument(span).await;
    }

    fn says(failure: &Failure) {
        let (data, subscriber) = (Self::DATA, name_of::<Receives>());
        if let Some(types) = failure.of {
            error!(data, subscriber, types, "a subscriber did not do its work");
            return;
        }
        let Said {
            code,
            name,
            at,
            why,
        } = Said::from(&failure.error);
        error!(
            data,
            subscriber, code, name, at, why, "a subscriber did not do its work"
        );
    }

    fn misses(address: Option<SocketAddr>, said: &Said) {
        let (data, subscriber) = (Self::DATA, name_of::<Receives>());
        let address = address.map(|at| at.ip().to_string());
        let Said {
            code,
            name,
            at,
            why,
        } = said;
        warn!(
            data,
            subscriber,
            address,
            code,
            name,
            at,
            why,
            "a neighbour is not heard, and is asked again"
        );
    }
}

/// What the neighbour streams to one subscription.
struct Answers<Data: HasMessageView> {
    /// What a neighbour in this program does.
    own: Option<Own>,
    /// What another one does, and how the stream of both ends.
    from_network: ServerStream<Body, Data::View<'static>>,
    reads: DecodeOptions,
}

impl<Data: HasMessageView + DeserializeOwned> Answers<Data> {
    async fn next(&mut self) -> Result<Option<Data>, ConnectError> {
        if let Some(own) = &mut self.own
            && let Some(one) = own.next().await
        {
            // The network would not bring it either.
            let too_large = |_| ConnectError::resource_exhausted("The message is too large.");
            return self
                .reads
                .decode_from_slice(&one)
                .map(Some)
                .map_err(too_large);
        }
        let next = self.from_network.message::<Data>().await?;
        Ok(next.map(|one| one.to_owned_message()))
    }
}

/// The way to a neighbour, which takes along where one in this program puts its stream.
#[derive(Clone)]
struct Way(Neighbour, Arc<Heard>);

impl ClientTransport for Way {
    type ResponseBody = Body;
    type Error = ConnectError;

    fn send(
        &self,
        mut request: Request<ClientBody>,
    ) -> BoxFuture<'static, Result<Response<Body>, ConnectError>> {
        request.extensions_mut().insert(Arc::clone(&self.1));
        self.0.send(request)
    }
}

/// The addresses of one kind, those of IPv4 when there are any: a copy that has one of each would be
/// heard twice.
fn of_one_kind(mut found: Vec<SocketAddr>) -> Vec<SocketAddr> {
    if found.iter().any(SocketAddr::is_ipv4) {
        found.retain(SocketAddr::is_ipv4);
    }
    found
}

/// What the log may say of an error, and never its words, which may quote the data.
#[derive(Eq, PartialEq)]
struct Said {
    code: &'static str,
    name: Option<String>,
    at: Option<String>,
    why: Option<String>,
}

impl From<&ConnectError> for Said {
    fn from(error: &ConnectError) -> Self {
        let (at, why) = unreached(error).unzip();
        Self {
            code: error.code.as_str(),
            name: problem::name(error),
            at: at.map(str::to_owned),
            why,
        }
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
fn name_of<Named>() -> &'static str {
    let name = type_name::<Named>();
    let shared = name.strip_prefix("alloc::");
    shared
        .and_then(|name| name.split_once("::Arc<")?.1.strip_suffix('>'))
        .unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use std::{
        future::{IntoFuture as _, ready},
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering::SeqCst},
        },
    };

    use buffa_types::google::protobuf::{Empty, StringValue};
    use connectrpc::{RequestContext, Router, Spec, streaming_handler_fn};
    use futures_util::stream;
    use http::Uri;
    use tokio::{net::TcpListener, sync::broadcast};

    use super::*;
    use crate::{StartError, problem::Problem};

    /// A method that tells words.
    #[derive(Clone, Copy)]
    enum Watch {}

    impl Problem for Watch {
        const ALL: &'static [Self] = &[];

        fn name(self) -> &'static str {
            match self {}
        }
    }

    impl Rpc for Watch {
        type Input = Empty;
        type Answer = StringValue;
        const SPEC: Spec = Spec::server("/test.v1.News/Watch", StreamType::ServerStream);
    }

    /// One copy of the neighbour that has it.
    struct One {
        at: SocketAddr,
        /// Nothing ends the stream with an error.
        tells: broadcast::Sender<Option<String>>,
        asked: Arc<AtomicUsize>,
        refuses: Arc<AtomicBool>,
    }

    impl One {
        async fn start() -> Self {
            let tells = broadcast::Sender::new(8);
            let (asked, refuses) = (Arc::<AtomicUsize>::default(), Arc::<AtomicBool>::default());
            let its = (tells.clone(), Arc::clone(&asked), Arc::clone(&refuses));
            let watch = move |_: RequestContext, _: Empty| {
                let (tells, asked, refuses) = &its;
                asked.fetch_add(1, SeqCst);
                if refuses.load(SeqCst) {
                    return ready(Err(ConnectError::unavailable("It goes.")));
                }
                let told = stream::unfold(Some(tells.subscribe()), async |told| {
                    let mut told = told?;
                    Some(match told.recv().await.ok().flatten() {
                        Some(word) => (Ok(StringValue::from(word)), Some(told)),
                        None => (Err(ConnectError::unavailable("It goes.")), None),
                    })
                });
                ready(connectrpc::Response::ok(
                    Box::pin(told) as connectrpc::ServiceStream<_>
                ))
            };
            let routes = Router::new()
                .route_server_stream("test.v1.News", "Watch", streaming_handler_fn(watch))
                .with_spec(Watch::SPEC);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            let routes = axum::Router::new().fallback_service(routes.into_axum_service());
            tokio::spawn(connectrpc::axum::serve(listener, routes).into_future());
            Self {
                at,
                tells,
                asked,
                refuses,
            }
        }

        async fn is_heard(&self) {
            until(|| self.tells.receiver_count() == 1).await;
        }
    }

    /// Keeps what it gets.
    #[derive(Default)]
    struct Kept(Mutex<Vec<String>>);

    impl Subscriber<StringValue> for Kept {
        type Error = StartError;

        fn receive(
            &self,
            data: &StringValue,
        ) -> impl Future<Output = Result<(), StartError>> + Send {
            self.0.lock().unwrap().push(data.value.clone());
            ready(Ok(()))
        }
    }

    async fn until(is_so: impl Fn() -> bool) {
        let comes = async {
            while !is_so() {
                sleep(Duration::from_millis(2)).await;
            }
        };
        timeout(Duration::from_secs(10), comes)
            .await
            .expect("in time");
    }

    /// So much time passes that the name is looked up again.
    async fn looked_up_again(times: &AtomicUsize) {
        let before = times.load(SeqCst);
        time::pause();
        time::advance(LOOK_EVERY).await;
        time::resume();
        until(|| times.load(SeqCst) > before).await;
        // What comes of it.
        sleep(Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn every_copy_of_a_neighbour_is_heard() {
        each_copy_is_heard(Ok).await;
    }

    #[tokio::test]
    async fn every_copy_of_a_neighbour_is_heard_over_http2() {
        each_copy_is_heard(Neighbour::over_http2).await;
    }

    #[tokio::test]
    async fn every_copy_of_a_neighbour_is_heard_over_grpc() {
        each_copy_is_heard(Neighbour::over_grpc).await;
    }

    /// No name of a test has several addresses.
    async fn each_copy_is_heard(over: fn(Neighbour) -> Result<Neighbour, StartError>) {
        let copies = [One::start().await, One::start().await, One::start().await];
        let [first, second, third] = &copies;
        let program = Program::new("test", "0.0.0", &[], Vec::new()).unwrap();
        let kept = Arc::new(Kept::default());
        let its = Arc::new(Subscription::<Watch, _> {
            program: program.clone(),
            to: over(program.at(Uri::from_static("http://copies.test")).unwrap()).unwrap(),
            question: Empty::default(),
            known: Extensions::new(),
            subscriber: Arc::clone(&kept),
        });
        let known = Arc::new(Mutex::new(Some(vec![first.at, second.at])));
        let are = |addresses: Option<&[SocketAddr]>| {
            *known.lock().unwrap() = addresses.map(<[_]>::to_vec);
        };
        let times = Arc::<AtomicUsize>::default();
        let finds = {
            let (known, times) = (Arc::clone(&known), Arc::clone(&times));
            move || {
                times.fetch_add(1, SeqCst);
                let found = known.lock().unwrap().clone();
                ready(found.ok_or_else(|| io::Error::other("no such name")))
            }
        };
        let looks = tokio::spawn(its.looks("copies.test".to_owned(), finds));
        first.is_heard().await;
        second.is_heard().await;
        // One that comes later is heard too.
        are(Some(&[first.at, second.at, third.at]));
        looked_up_again(&times).await;
        third.is_heard().await;
        let has = async |expected: &[&str]| {
            until(|| kept.0.lock().unwrap().len() >= expected.len()).await;
            assert_eq!(*kept.0.lock().unwrap(), expected);
        };
        for (one, word) in copies.iter().zip(["a", "b", "c"]) {
            one.tells.send(Some(word.to_owned())).unwrap();
            sleep(Duration::from_millis(20)).await;
        }
        has(&["a", "b", "c"]).await;
        // One that has lost its name still has something to say, also when nobody knows any name.
        for known in [Some(&[first.at, third.at][..]), None] {
            are(known);
            looked_up_again(&times).await;
        }
        second.tells.send(Some("the last".to_owned())).unwrap();
        has(&["a", "b", "c", "the last"]).await;
        assert_eq!(copies.each_ref().map(|one| one.asked.load(SeqCst)), [1; 3]);
        // When its stream has ended, it is asked again only when its name is back.
        are(Some(&[first.at, third.at]));
        second.refuses.store(true, SeqCst);
        second.tells.send(None).unwrap();
        until(|| second.tells.receiver_count() == 0).await;
        looked_up_again(&times).await;
        second.refuses.store(false, SeqCst);
        let asked = second.asked.load(SeqCst);
        looked_up_again(&times).await;
        assert_eq!(second.asked.load(SeqCst), asked);
        are(Some(&[first.at, second.at, third.at]));
        looked_up_again(&times).await;
        second.is_heard().await;
        assert_eq!(second.asked.load(SeqCst), asked + 1);
        // All of it ends with the program.
        program.finish().await;
        looks.await.unwrap();
        for one in &copies {
            until(|| one.tells.receiver_count() == 0).await;
        }
        assert_eq!([first, third].map(|one| one.asked.load(SeqCst)), [1; 2]);
    }
}
