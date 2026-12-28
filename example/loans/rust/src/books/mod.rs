// Written by openapi-mcp-rust. Change the contract or the settings, not this file.
//! Calls another component by its contract, in this program or in another one.

// A program need not use all of a contract, nor show it to others.
#![allow(dead_code)]
#![allow(unreachable_pub)]
#![allow(unused_imports)]

// Each part keeps its form, whatever settings the program has for rustfmt.
#[allow(clippy::all, clippy::pedantic, reason = "its form follows the contract")]
#[rustfmt::skip]
mod client;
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
mod service;

#[rustfmt::skip]
pub use client::*;
