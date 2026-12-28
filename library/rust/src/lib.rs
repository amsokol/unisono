//! A framework for programs that are made of components.
//!
//! A [`Component`] is described by a contract and calls others by theirs, whether they live in
//! the same program or in another one. Neither its logic nor whoever calls it knows how a call
//! travels: HTTP, MCP and the way inside of the program belong to the framework. What stands
//! around every call, such as the check of who calls, is an [`Extension`].
//!
//! ```text
//! App::new("library")
//!     .extension(SignIn::new(&settings)?)
//!     .component(books::component())
//!     .component(loans::component())
//!     .start(&settings).await?
//!     .until(told_to_stop()).await?;
//! ```

mod app;
mod call;
mod component;
mod connection;
mod contract;
#[cfg(test)]
mod cost;
mod current;
mod extension;
mod failure;
mod input;
pub mod log;
mod mcp;
mod neighbour;
mod panic;
mod problem;
mod request;
#[cfg(test)]
mod tests;

/// What stands between the framework and the code that is written from a contract. Only the
/// macro [`service!`] uses it.
#[doc(hidden)]
pub mod generated {
    pub use crate::{
        call::Host,
        contract::{Contract, Listed},
        input::Fault,
    };
}

pub use app::{App, MCP, Open, Running, Settings, StartError, Unfinished, told_to_stop};
pub use component::{Component, Service};
pub use contract::{Misfit, Operation};
pub use current::{correlation_id, known};
pub use extension::{Extension, Next, NextSent, Received, Sent};
pub use failure::{Failure, answer};
pub use neighbour::{Answer, Client, Neighbour, Neighbours, Request, Unavailable, Why};
pub use problem::Problem;
