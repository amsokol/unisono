//! A line belongs to a step also when it is written in a span that is none.
//!
//! `tracing-opentelemetry` knows the current step only while the span of the step itself is entered.
//! A task that goes on in a span inside of it, as the work of a call does in the span of its line in
//! the log, would leave the chain.

use std::{cell::RefCell, sync::OnceLock};

use opentelemetry::ContextGuard;
use tracing::{Dispatch, Subscriber, dispatcher::WeakDispatch, span::Id};
use tracing_opentelemetry::get_otel_context;
use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

thread_local! {
    /// The steps that were made the current ones by spans that are entered in this thread.
    static ENTERED: RefCell<Vec<(Id, ContextGuard)>> = const { RefCell::new(Vec::new()) };
}

/// Makes the nearest step around a span the current one.
#[derive(Debug, Default)]
pub(crate) struct Within(OnceLock<WeakDispatch>);

impl<S> Layer<S> for Within
where
    S: Subscriber + for<'spans> LookupSpan<'spans>,
{
    fn on_register_dispatch(&self, all: &Dispatch) {
        let _ = self.0.set(all.downgrade());
    }

    fn on_enter(&self, id: &Id, spans: Context<'_, S>) {
        let Some(all) = self.0.get().and_then(WeakDispatch::upgrade) else {
            return;
        };
        let Some(entered) = spans.span(id).filter(|span| !is_step(span.metadata())) else {
            return;
        };
        let mut around = entered.scope().skip(1);
        let Some(step) = around.find(|span| is_step(span.metadata())) else {
            return;
        };
        if let Some(step) = get_otel_context(&step.id(), &all) {
            let current = step.attach();
            ENTERED.with_borrow_mut(|entered| entered.push((id.clone(), current)));
        }
    }

    fn on_exit(&self, id: &Id, _: Context<'_, S>) {
        let left = ENTERED.with_borrow_mut(|entered| {
            let last = entered.iter().rposition(|(one, _)| one == id)?;
            Some(entered.remove(last))
        });
        drop(left);
    }
}

/// The same that the layer for the steps takes.
fn is_step(of: &tracing::Metadata<'_>) -> bool {
    of.fields().field("otel.kind").is_some() && *of.level() <= tracing::Level::INFO
}
