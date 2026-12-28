// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! The API of the contract, over HTTP and as tools of MCP.
//!
//! Write the logic, a type with the interfaces of [`service`], and a [`Host`], which stands
//! around every call. [`Service`] makes of them the routes and the tools.

// A program need not use all of a contract, nor show it to others.
#![allow(dead_code)]
#![allow(unreachable_pub)]
#![allow(unused_imports)]

// Each part keeps its form, whatever settings the program has for rustfmt.
#[rustfmt::skip]
mod call;
#[rustfmt::skip]
mod calls;
#[rustfmt::skip]
mod contract;
#[rustfmt::skip]
mod defaults;
#[rustfmt::skip]
mod operation;
#[rustfmt::skip]
mod routes;
#[rustfmt::skip]
mod secrets;
#[allow(
    clippy::all,
    clippy::nursery,
    clippy::pedantic,
    clippy::restriction,
    missing_docs,
    rustdoc::all,
    reason = "openapi-to-rust wrote it"
)]
#[rustfmt::skip]
pub mod service;
#[rustfmt::skip]
mod tools;
#[rustfmt::skip]
mod whole;
#[rustfmt::skip]
mod wrong;

#[rustfmt::skip]
pub use call::{Host, Proceed, Refusal, from_request};
#[rustfmt::skip]
pub use contract::{MARKED, Marks, OPERATIONS};
#[rustfmt::skip]
pub use defaults::{Defaults, Logic};
#[rustfmt::skip]
pub use operation::{Marked, Operation, Requirement};
#[rustfmt::skip]
pub use tools::Tools;

/// The logic and the host, joined into what a program serves.
#[derive(Clone, Debug)]
#[rustfmt::skip]
pub struct Service<T, H> {
    logic: Defaults<T>,
    host: H,
}

#[rustfmt::skip]
impl<T: Logic, H: Host> Service<T, H> {
    /// Joins the two.
    pub const fn new(logic: T, host: H) -> Self {
        Self {
            logic: Defaults(logic),
            host,
        }
    }

    /// The operations that can be called over HTTP.
    pub fn routes(&self) -> axum::Router {
        routes::routes(&self.logic, &self.host)
    }

    /// The operations that can be called over MCP.
    pub fn tools(&self) -> Tools<T, H> {
        Tools::new(self.logic.clone(), self.host.clone())
    }

    /// The logic for the program itself, with the defaults of the contract. The host is
    /// not asked and the values are not checked.
    pub const fn inside(&self) -> &Defaults<T> {
        &self.logic
    }
}

#[rustfmt::skip]
mod neighbours;
