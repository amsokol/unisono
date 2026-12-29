//! A method of a contract as a type.

use connectrpc::Spec;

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
