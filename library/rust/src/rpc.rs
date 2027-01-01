//! A method of a contract as a type.

use buffa::{HasMessageView, Message};
use connectrpc::{JsonDeserialize, JsonSerialize, Spec};

use crate::problem::Problem;

/// A method, as `rpc` has it in the contract: what goes in, what comes out, and its errors. The type
/// for each is made from the contract, such as `copies_service::TakeCopy`.
pub trait Rpc: Problem {
    /// What whoever calls sends.
    type Input;
    /// What they get when nothing is wrong.
    type Answer;
    /// Its path, and whether it only reads.
    const SPEC: Spec;
}

/// A method that tells an event, `(unisono.event.v1.tells)`: a component can
/// [listen](crate::Listener) to it. It is made from the contract together with [`Rpc`], and no other
/// method has it.
pub trait Event:
    Rpc<
        Input: Message + JsonSerialize + Clone + Default + Send + Sync + 'static,
        Answer: HasMessageView + JsonDeserialize + Send + Sync + 'static,
    >
{
    /// What the contract calls it, such as `book.returned`.
    const NAME: &'static str;
    /// How many events an answer may have at most.
    const MOST: u32;

    /// Whether the question says neither where it goes on nor how many events it wants.
    fn is_new(question: &Self::Input) -> bool;

    /// Says both. Without `after` it asks for the mark of now.
    fn ask(question: &mut Self::Input, after: Option<&str>, limit: i32);

    /// How many events an answer has, and the mark behind them.
    fn told(news: &Self::Answer) -> (usize, &str);
}
