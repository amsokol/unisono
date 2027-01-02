//! Programs made of components that contracts in proto describe, on Connect RPC. A component calls
//! another by its contract and does not know whether it is in the same program or in another one.
//!
//! What a contract says beyond proto itself, extensions carry out: each is an interceptor of
//! Connect with options of its own.

mod agents;
mod bounds;
mod connections;
mod contract;
mod current;
mod extension;
mod follow;
mod grpc;
pub mod health;
mod input;
mod limits;
pub mod log;
mod neighbour;
mod panic;
mod places;
pub mod problem;
mod program;
mod publish;
mod rpc;
mod serve;
mod stream;
mod subscribe;
#[cfg(feature = "test_support")]
pub mod test_support;
mod visible;
mod waits;
mod weight;
mod work;

pub use contract::{Contract, Method, Open};
pub use current::{knowing, unhurried};
pub use extension::Extension;
pub use follow::{Delivery, End, Follow, Outgoing};
pub use input::InputField;
pub use limits::{InputCheck, Limits};
pub use neighbour::Neighbour;
pub use program::{Component, Program, StartError};
pub use publish::Publisher;
pub use rpc::Rpc;
pub use serve::told_to_stop;
pub use subscribe::Subscriber;
pub use tokio_util::sync::CancellationToken;
