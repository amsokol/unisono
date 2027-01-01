//! What carries out the options of the contracts.

use std::sync::Arc;

use connectrpc::{ConnectError, Interceptor, RequestHead, async_trait};
use http::{Extensions, HeaderMap};

use crate::{Follow, Method, Outgoing, Round};

/// An interceptor of Connect that carries out options of its own.
///
/// A read whose caller hangs up is dropped at an `await`, and what `intercept_unary` does after the
/// work does not happen then. What has to happen all the same is done by whoever
/// [follows](Extension::follow) the call.
///
/// What `intercept_head` waits for is a part of the time of the call. When that is over it is dropped
/// at an `await`, and whoever calls hears `deadline_exceeded`.
///
/// An error of a neighbour that one of these gives on goes out in other words, as one that the logic
/// gives on does. One of its own goes out as it is.
///
/// `intercept_head` runs also for the address of MCP, with its path. Among the extensions of the
/// call there is then no [`Method`] but [`Open`](crate::Open): a tool that is called comes after
/// it as a call of its method.
#[async_trait]
pub trait Extension: Interceptor {
    /// The full names of the options that it carries out.
    fn options(&self) -> &'static [&'static str] {
        &[]
    }

    /// Looks at each method when the program starts.
    ///
    /// # Errors
    ///
    /// What is wrong, when the contract does not say of the method what it has to.
    fn check(&self, method: &Method) -> Result<(), String> {
        let _ = method;
        Ok(())
    }

    /// Begins to follow a call that has come, before any `intercept_head`, and hears of its end
    /// whatever becomes of it: refused, broken off before its work, or carried to its end though
    /// nobody waits any more. The first of the extensions begins first and hears last. It is asked
    /// also for the address of MCP, as `intercept_head` is, and the extensions of the call hold
    /// there the verb of HTTP too.
    fn follow(&self, head: &mut RequestHead<'_>) -> Option<Box<dyn Follow>> {
        let _ = head;
        None
    }

    /// Begins to follow a call that goes out to a neighbour, before `send` of any extension.
    fn follow_out(&self, call: &mut Outgoing<'_>) -> Option<Box<dyn Follow>> {
        let _ = call;
        None
    }

    /// Begins to follow one round of a [listener](crate::Listener): it reads its mark, asks its
    /// neighbour and does the work that comes of it. Nobody has called, so there is nothing to refuse,
    /// and the other steps hear nothing of it but of the calls that it makes. There is a round also when
    /// nothing is new.
    fn follow_round(&self, round: &mut Round<'_>) -> Option<Box<dyn Follow>> {
        let _ = round;
        None
    }

    /// Adds headers to a call that goes out to a neighbour. The call that is answered with it is
    /// known by what the interceptors have put into its extensions, and by what
    /// [`knowing`](crate::knowing) adds. When something has to be fetched for it, the time for that is
    /// a part of the time of the call.
    ///
    /// # Errors
    ///
    /// When it cannot be added. The call does not go out, and whoever made it gets this error as one
    /// of the way to the neighbour.
    async fn send(
        &self,
        answered: &Extensions,
        headers: &mut HeaderMap,
    ) -> Result<(), ConnectError> {
        let _ = (answered, headers);
        Ok(())
    }

    /// Hears that a call which this one has let pass goes no further: an extension further inside has
    /// refused it in its `intercept_head` or took longer than whoever calls waits, there was no place
    /// for it, or its many small parts would take too much of the memory. Such a call comes to no
    /// `intercept_unary`.
    async fn refused(&self, head: &RequestHead<'_>, error: &ConnectError) {
        let _ = (head, error);
    }

    /// Gives of these methods those that whoever asks gets to see as tools and events of MCP. It is
    /// asked when an agent wants a list of them, or what the program is about: once, for the whole
    /// list, with what the interceptors know of the message at the address of MCP. The next extension
    /// gets what this one has left, so a method is shown that none of them leaves out. A neighbour that
    /// it calls is asked in the name of whoever asks.
    ///
    /// It protects nothing: whoever knows the name of a tool can call it, and is refused by
    /// `intercept_head` as ever.
    ///
    /// # Errors
    ///
    /// When nobody can say it. Whoever asks gets this error, and no list.
    async fn visible_in_mcp(
        &self,
        asking: &Extensions,
        methods: Vec<Arc<Method>>,
    ) -> Result<Vec<Arc<Method>>, ConnectError> {
        let _ = asking;
        Ok(methods)
    }
}
