//! What a component publishes, for the methods of its contract that stream it.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Poll, ready},
};

use buffa::MessageName;
use connectrpc::ConnectError;
use futures_util::{Stream, stream};
use tokio::sync::mpsc;
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

use crate::{
    Program, current,
    stream::{Ending, Listens},
};

/// How many messages may wait for one who listens. They are counted and not weighed.
const AHEAD: usize = 10_000;

/// Gives data to everybody who listens to a method of the component, in this program and in others. The
/// program makes it with [`Program::publisher`], and the component gets it when it is made. The default
/// one reaches nobody: take it for a test of the component alone.
pub struct Publisher<Data>(Option<Arc<Publication<Data>>>);

struct Publication<Data> {
    /// Nobody is there any more when the program ends.
    listeners: Mutex<Option<Vec<Listener<Data>>>>,
    ends: CancellationToken,
}

struct Listener<Data> {
    to: mpsc::Sender<Published<Data>>,
    /// Counts what waits for a subscriber of this program, which does all of it before the program ends.
    at_work: Option<TaskTracker>,
}

struct Published<Data> {
    data: Arc<Data>,
    at_work: Option<TaskTrackerToken>,
}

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

impl Program {
    /// What a component of this program publishes such data with: `Shelf::new(program.publisher())`.
    #[must_use]
    pub fn publisher<Data: Send + Sync + 'static>(&self) -> Publisher<Data> {
        let publication = Arc::new(Publication {
            listeners: Mutex::new(Some(Vec::new())),
            ends: self.ends.publishing.clone(),
        });
        let its = Arc::clone(&publication);
        self.ends.tells(Box::new(move || *its.listeners() = None));
        Publisher(Some(publication))
    }
}

impl<Data: Clone + Send + Sync + 'static> Publisher<Data> {
    /// Gives these data to all who listen now, and waits for none of them:
    ///
    /// ```ignore
    /// transaction.commit().await?;
    /// self.returned.publish(returned);
    /// ```
    ///
    /// What one task publishes comes in its order. For each who listens 10 000 messages may wait, however
    /// large they are. Whoever is slower than that gets those that wait, and then the end of their stream
    /// with an error, `resource_exhausted`.
    ///
    /// Nothing is kept: what nobody listens to is gone. What must not be lost belongs into a database of
    /// the application.
    pub fn publish(&self, data: Data) {
        let Some(publication) = &self.0 else { return };
        let data = Arc::new(data);
        // Whoever has no room gets no more, and one who has gone is forgotten.
        publication.change(|all| {
            all.retain(|one| {
                let at_work = one.at_work.as_ref().map(TaskTracker::token);
                let data = Arc::clone(&data);
                one.to.try_send(Published { data, at_work }).is_ok()
            });
        });
    }

    /// Gives whatever is published from now on. It is what a method streams:
    ///
    /// ```ignore
    /// async fn watch_returns(
    ///     &self,
    ///     _: RequestContext,
    ///     _: ServiceRequest<'_, WatchReturnsRequest>,
    /// ) -> ServiceResult<ServiceStream<WatchReturnsResponse>> {
    ///     Response::stream_ok(self.returned.all().map(|one| {
    ///         Ok(WatchReturnsResponse { returned: one.into(), ..WatchReturnsResponse::default() })
    ///     }))
    /// }
    /// ```
    ///
    /// It listens from this call on, and not only when it is read: so whoever has called knows, when the
    /// answer begins, that they miss nothing. What they have to know first, such as how things stand, the
    /// method finds out after this and puts before it.
    ///
    /// It ends when the program stops, or when whoever listens is too slow for what is published. Then the
    /// stream of the method ends with an error whatever the method makes of it, so that it is asked for
    /// again. While it lasts, nothing is missing in it, but what the method still has in hand then is lost:
    /// what it has to look up for each comes by `then`, one after the other, and not by `buffered`.
    pub fn all(&self) -> impl Stream<Item = Data> + Send + use<Data> {
        let stream = current::current().known.get::<Arc<Ending>>().cloned();
        let stream = stream.unwrap_or_default();
        let (to, mut from) = mpsc::channel(AHEAD);
        if let Some(publication) = &self.0 {
            let at_work = stream.at_work.clone();
            publication.change(|all| {
                all.retain(|one| !one.to.is_closed());
                all.push(Listener { to, at_work });
            });
        }
        let ends = self.0.as_ref().map(|publication| publication.ends.clone());
        let mut listens = Some(Listens::of(stream));
        let mut before = None;
        stream::poll_fn(move |context| {
            // Whoever listens has done with it.
            drop(before.take());
            let Some(Published { data, at_work }) = ready!(from.poll_recv(context)) else {
                let is_too_slow = ends.as_ref().is_some_and(|ends| !ends.is_cancelled());
                if let Some(listens) = listens.take().filter(|_| is_too_slow) {
                    listens.misses(too_slow());
                }
                return Poll::Ready(None);
            };
            before = at_work;
            Poll::Ready(Some(Arc::unwrap_or_clone(data)))
        })
    }
}

impl<Data> Publication<Data> {
    fn change(&self, how: impl FnOnce(&mut Vec<Listener<Data>>)) {
        if let Some(all) = &mut *self.listeners() {
            how(all);
        }
    }

    fn listeners(&self) -> MutexGuard<'_, Option<Vec<Listener<Data>>>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn too_slow() -> ConnectError {
    ConnectError::resource_exhausted(format!(
        "More than {AHEAD} messages wait to be read, so the stream ends here. Ask again."
    ))
}
